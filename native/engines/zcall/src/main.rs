//! Standalone Native Call Engine for Zalo Linux (Rust implementation).

use signal_hook::consts::{SIGINT, SIGTERM};
use zcall::engine::EngineCore;
use zcall::protocol::callv2_frame::{format_outgoing_frames, FrameEvent, FrameParser};
use zcall::ui::{SpawnedUiTransport, TcpUiTransport};

use std::collections::VecDeque;
use std::env;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn zalo_main_js_path() -> PathBuf {
    if let Ok(path) = env::var("ZALO_MAIN_JS") {
        return PathBuf::from(path);
    }
    if let Ok(exe) = env::current_exe() {
        let packaged = exe
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .map(|app| app.join("main-dist/main.js"));
        if let Some(path) = packaged.filter(|path| path.is_file()) {
            return path;
        }
        if let Some(root) = exe.parent().and_then(Path::parent).and_then(Path::parent) {
            let dev = root.join("app/main-dist/main.js");
            if dev.is_file() {
                return dev;
            }
        }
    }
    let base = env::var("ZALO_LINUX_DIR")
        .unwrap_or_else(|_| format!("{}/Zalo-Linux", env::var("HOME").unwrap_or_default()));
    PathBuf::from(base).join("app/main-dist/main.js")
}

fn load_callv2_key(main_js: &Path) -> Result<[u8; 16], String> {
    let source = std::fs::read_to_string(main_js)
        .map_err(|error| format!("Failed to read {}: {}", main_js.display(), error))?;
    let marker = "callV2TransportAesKey:\"";
    let start = source
        .find(marker)
        .ok_or_else(|| "callV2TransportAesKey not found".to_string())?
        + marker.len();
    let end = source[start..]
        .find('\"')
        .ok_or_else(|| "Invalid callV2TransportAesKey format".to_string())?
        + start;
    zcall::crypto::decode_transport_key(&source[start..end])
        .map_err(|error| format!("{} in {}", error, main_js.display()))
}

struct RuntimeOptions {
    recv_path: String,
    send_path: String,
    send_udp: bool,
    is_group: bool,
    verbose: bool,
    legacy_ui: Option<(u16, String)>,
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.iter().any(|arg| arg == "--ui") {
        if let Err(error) = zcall::gui::run_from_args(&args) {
            eprintln!("zcall UI failed: {error}");
            std::process::exit(2);
        }
        return;
    }
    if handle_early_args(&args) {
        return;
    }

    let options = parse_runtime_options(&args);
    if options.verbose {
        env::set_var("ZCALL_LOG_LEVEL", "debug");
    }
    let log_file = setup_log_file();
    zcall::logging::init(log_file.as_ref().and_then(|file| file.try_clone().ok()));
    log_startup(log_file.as_ref(), &options);
    log_process_environment(log_file.as_ref(), &args);
    log_runtime_environment(log_file.as_ref());

    let main_js = zalo_main_js_path();
    let key = load_transport_key(&main_js, log_file.as_ref());
    let recv_stream = connect_socket(&options.recv_path, "recv", log_file.as_ref());
    let send_stream = connect_socket(&options.send_path, "send", log_file.as_ref());

    run_engine(&options, key, recv_stream, send_stream, log_file.as_ref());
}

fn handle_early_args(args: &[String]) -> bool {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("zcall - native Zalo call signaling/media engine");
        println!("Usage: zcall [--recv PATH] [--send PATH] [--send-udp] [--group] [--verbose]");
        println!("       zcall --check");
        println!("Logging: ZCALL_LOG_DIR=<dir> writes zcall-YYYYMMDD.log;");
        println!("         ZCALL_LOG_LEVEL=off|info|debug|trace (default debug).");
        println!("         Tokens, keys, session/account IDs and raw payloads are redacted.");
        return true;
    }
    if args.iter().any(|arg| arg == "--version" || arg == "-V") {
        println!("zcall {}", env!("CARGO_PKG_VERSION"));
        return true;
    }
    if args.iter().any(|arg| arg == "--check") {
        let main_js = zalo_main_js_path();
        match load_callv2_key(&main_js) {
            Ok(_) => {
                println!(
                    "zcall preflight OK; call-v2 transport key loaded from {}",
                    main_js.display()
                );
                return true;
            }
            Err(error) => {
                eprintln!("zcall preflight failed: {error}");
                std::process::exit(2);
            }
        }
    }
    false
}

fn parse_runtime_options(args: &[String]) -> RuntimeOptions {
    let mut recv_target = None;
    let mut send_target = None;
    let mut send_udp = env::var("ZCALL_SEND_UDP").map_or(true, |value| value == "1");
    let mut is_group = env::var("ZCALL_GROUP").map_or(true, |value| value != "0");
    let mut verbose = env::var("ZCALL_VERBOSE").is_ok_and(|value| !value.is_empty());
    let mut ui_port = None;
    let mut ui_token = None;

    let default_dir = env::var("TMPDIR").unwrap_or_else(|_| "/tmp".to_string());
    let default_recv = format!("{}/socketzalorecv2021", default_dir.trim_end_matches('/'));
    let default_send = format!("{}/socketzalosend2021", default_dir.trim_end_matches('/'));

    let mut index = 1;
    let mut positionals = Vec::new();
    while index < args.len() {
        let arg = &args[index];
        if arg == "--recv" && index + 1 < args.len() {
            recv_target = Some(args[index + 1].clone());
            index += 2;
        } else if arg == "--send" && index + 1 < args.len() {
            send_target = Some(args[index + 1].clone());
            index += 2;
        } else if arg == "--send-udp" {
            send_udp = true;
            index += 1;
        } else if arg == "--group" {
            is_group = true;
            index += 1;
        } else if arg == "--verbose" {
            verbose = true;
            index += 1;
        } else if arg == "--legacy-ui-port" && index + 1 < args.len() {
            ui_port = args[index + 1].parse::<u16>().ok();
            index += 2;
        } else if arg == "--legacy-ui-token" && index + 1 < args.len() {
            ui_token = Some(args[index + 1].clone());
            index += 2;
        } else if !arg.starts_with("--") {
            positionals.push(arg.clone());
            index += 1;
        } else {
            index += 1;
        }
    }

    let recv_path = recv_target
        .or_else(|| positionals.first().cloned())
        .unwrap_or(default_recv);
    let send_path = send_target
        .or_else(|| positionals.get(1).cloned())
        .unwrap_or(default_send);

    RuntimeOptions {
        recv_path,
        send_path,
        send_udp,
        is_group,
        verbose,
        legacy_ui: ui_port.zip(ui_token),
    }
}

fn setup_log_file() -> Option<File> {
    let log_dir = env::var("ZCALL_LOG_DIR").ok().or_else(|| {
        zcall::config::default_user_data_dir().map(|dir| dir.to_string_lossy().into_owned())
    })?;
    let filename = format!("zcall-{}.log", chrono_timestamp_date());
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(PathBuf::from(log_dir).join(filename))
        .ok()
}

fn log_startup(log_file: Option<&File>, options: &RuntimeOptions) {
    let log_path = log_file_path();
    log(
        log_file,
        &format!(
            "Starting native zcall Rust engine v{} (pid={}, exe={}, cwd={})",
            env!("CARGO_PKG_VERSION"),
            std::process::id(),
            env::current_exe().map_or_else(
                |_| "unknown".into(),
                |path| zcall::logging::redact_path(&path.display().to_string()),
            ),
            env::current_dir().map_or_else(
                |_| "unknown".into(),
                |path| zcall::logging::redact_path(&path.display().to_string()),
            )
        ),
    );
    log(
        log_file,
        &format!(
            "engine options: send_udp={}, group={}, verbose={}, log_level={}, log_file={}",
            options.send_udp,
            options.is_group,
            options.verbose,
            zcall::logging::level_name(),
            if log_path.is_some() {
                "enabled"
            } else {
                "stderr-only"
            }
        ),
    );
    log(
        log_file,
        &format!(
            "signal sockets: recv={}, send={}",
            options.recv_path, options.send_path
        ),
    );
}

fn log_process_environment(log_file: Option<&File>, args: &[String]) {
    let redacted_args = args
        .iter()
        .map(|arg| zcall::logging::redact_path(arg))
        .collect::<Vec<_>>();
    log(log_file, &format!("argv: {redacted_args:?}"));
    log(
        log_file,
        &format!(
            "log mode: level={}, env={:?}",
            zcall::logging::level_name(),
            env::var("ZCALL_LOG_LEVEL").ok()
        ),
    );
}

fn log_runtime_environment(log_file: Option<&File>) {
    let present = |name: &str| env::var_os(name).is_some();
    let value = |name: &str| env::var(name).ok();
    log(
        log_file,
        &format!(
            "runtime env: session_type={:?}, wayland_display={:?}, display={:?}, tmpdir_present={}, home_present={}",
            value("XDG_SESSION_TYPE"),
            value("WAYLAND_DISPLAY"),
            value("DISPLAY"),
            present("TMPDIR"),
            present("HOME")
        ),
    );
    log(
        log_file,
        &format!(
            "runtime env: zalo_main_js_present={}, zalo_linux_dir_present={}, user_data_dir_present={}",
            present("ZALO_MAIN_JS"),
            present("ZALO_LINUX_DIR"),
            present("ZALO_USER_DATA_DIR")
        ),
    );
    log(
        log_file,
        &format!(
            "runtime switches: media={:?}, send_udp={:?}, group={:?}, verbose={:?}, log_dir_present={}",
            value("ZCALL_MEDIA"),
            value("ZCALL_SEND_UDP"),
            value("ZCALL_GROUP"),
            value("ZCALL_VERBOSE"),
            present("ZCALL_LOG_DIR")
        ),
    );
    log(
        log_file,
        "ui transport: native re-exec (legacy TCP only by CLI flag)",
    );
}

fn log_file_path() -> Option<PathBuf> {
    env::var("ZCALL_LOG_DIR")
        .ok()
        .or_else(|| {
            zcall::config::default_user_data_dir().map(|dir| dir.to_string_lossy().into_owned())
        })
        .map(|dir| PathBuf::from(dir).join(format!("zcall-{}.log", chrono_timestamp_date())))
}

fn load_transport_key(main_js: &Path, log_file: Option<&File>) -> [u8; 16] {
    match load_callv2_key(main_js) {
        Ok(key) => {
            log(
                log_file,
                &format!("call-v2 transport key loaded ({} bytes)", key.len()),
            );
            key
        }
        Err(error) => {
            log(
                log_file,
                &format!("Failed to load callV2TransportAesKey: {error}"),
            );
            log(log_file, &format!("FATAL: {error}"));
            std::process::exit(1);
        }
    }
}

fn connect_socket(path: &str, socket_name: &str, log_file: Option<&File>) -> UnixStream {
    match UnixStream::connect(path) {
        Ok(stream) => {
            log(
                log_file,
                &format!("connected {socket_name} signaling socket {path}"),
            );
            stream
        }
        Err(error) => {
            log(
                log_file,
                &format!("Failed to connect to {socket_name} socket {path}: {error}"),
            );
            log(log_file, &format!("FATAL: {error}"));
            std::process::exit(1);
        }
    }
}

fn register_shutdown_signals(log_file: Option<&File>) -> Arc<AtomicBool> {
    let shutdown = Arc::new(AtomicBool::new(false));
    for (signal, name) in [(SIGINT, "SIGINT"), (SIGTERM, "SIGTERM")] {
        if let Err(error) = signal_hook::flag::register(signal, Arc::clone(&shutdown)) {
            log(
                log_file,
                &format!("Failed to register {name} handler: {error}"),
            );
            std::process::exit(1);
        }
    }
    shutdown
}

#[derive(Default, Clone, Copy)]
struct LoopStats {
    read_bytes: u64,
    json_frames: u64,
    raw_frames: u64,
    token_frames: u64,
    parse_errors: u64,
    acks: u64,
    queued_frames: u64,
    written_frames: u64,
    written_bytes: u64,
}

impl LoopStats {
    fn delta(self, previous: Self) -> Self {
        Self {
            read_bytes: self.read_bytes - previous.read_bytes,
            json_frames: self.json_frames - previous.json_frames,
            raw_frames: self.raw_frames - previous.raw_frames,
            token_frames: self.token_frames - previous.token_frames,
            parse_errors: self.parse_errors - previous.parse_errors,
            acks: self.acks - previous.acks,
            queued_frames: self.queued_frames - previous.queued_frames,
            written_frames: self.written_frames - previous.written_frames,
            written_bytes: self.written_bytes - previous.written_bytes,
        }
    }

    fn active(self) -> bool {
        self.read_bytes > 0
            || self.json_frames > 0
            || self.raw_frames > 0
            || self.token_frames > 0
            || self.parse_errors > 0
            || self.acks > 0
            || self.queued_frames > 0
            || self.written_frames > 0
            || self.written_bytes > 0
    }
}

fn set_nonblocking(stream: &UnixStream, log_file: Option<&File>, label: &str) {
    if let Err(error) = stream.set_nonblocking(true) {
        log(
            log_file,
            &format!("could not set {label} socket nonblocking: {error}"),
        );
    }
}

fn report_loop_stats(
    log_file: Option<&File>,
    stats: &LoopStats,
    last_reported: &mut LoopStats,
    last_report: &mut Instant,
    pending: usize,
) {
    if last_report.elapsed() < Duration::from_secs(5) {
        return;
    }
    let delta = stats.delta(*last_reported);
    if delta.active() || pending != 0 {
        log(
            log_file,
            &format!(
                "loop stats (last {}s): read={} bytes (json={}, raw={}, token={}, errors={}), acks={}, queued={}, written={} frames/{} bytes, pending={}",
                last_report.elapsed().as_secs(),
                delta.read_bytes,
                delta.json_frames,
                delta.raw_frames,
                delta.token_frames,
                delta.parse_errors,
                delta.acks,
                delta.queued_frames,
                delta.written_frames,
                delta.written_bytes,
                pending
            ),
        );
        *last_reported = *stats;
    }
    *last_report = Instant::now();
}

fn drain_outgoing(
    engine: &mut EngineCore,
    pending_frames: &mut VecDeque<PendingFrame>,
    key: &[u8; 16],
    verbose: bool,
    log_file: Option<&File>,
    recv_stream: &mut UnixStream,
    stats: &mut LoopStats,
) {
    stats.queued_frames +=
        enqueue_outgoing_frames(engine, pending_frames, key, verbose, log_file) as u64;
    write_pending_frames(pending_frames, recv_stream, log_file, stats);
}

fn engine_exit_reason(
    running: &AtomicBool,
    shutdown: &AtomicBool,
    engine: &EngineCore,
) -> &'static str {
    if shutdown.load(Ordering::Relaxed) {
        "shutdown signal"
    } else if engine.exit_requested() {
        "Zalo requested exit"
    } else if running.load(Ordering::Relaxed) {
        "send socket closed or failed"
    } else {
        "running flag cleared"
    }
}

fn create_ui_transport(
    log_file: Option<&File>,
    legacy: Option<&(u16, String)>,
) -> Option<Box<dyn zcall::ui::UiTransport>> {
    if let Some((port, token)) = legacy {
        return TcpUiTransport::connect_with(*port, token)
            .ok()
            .map(|transport| Box::new(transport) as Box<dyn zcall::ui::UiTransport>);
    }
    match SpawnedUiTransport::new() {
        Ok(transport) => Some(Box::new(transport) as Box<dyn zcall::ui::UiTransport>),
        Err(error) => {
            log(
                log_file,
                &format!("cannot create in-process UI transport: {error}"),
            );
            None
        }
    }
}

fn run_engine(
    options: &RuntimeOptions,
    key: [u8; 16],
    recv_stream: UnixStream,
    send_stream: UnixStream,
    log_file: Option<&File>,
) {
    set_nonblocking(&recv_stream, log_file, "recv");
    set_nonblocking(&send_stream, log_file, "send");

    let running = Arc::new(AtomicBool::new(true));
    let shutdown = register_shutdown_signals(log_file);
    let ui = create_ui_transport(log_file, options.legacy_ui.as_ref());
    if ui.is_some() {
        log(
            log_file,
            "UI transport attached; call window actions are live",
        );
    } else {
        log(
            log_file,
            "UI transport unavailable; call actions stay headless",
        );
    }
    let mut engine = EngineCore::new(options.send_udp, options.is_group, ui);
    engine.start();

    let mut parser = FrameParser::new(key, false);
    let mut send_stream = send_stream;
    let mut recv_stream = recv_stream;
    let mut read_buf = [0u8; 8192];
    let mut pending_frames = VecDeque::new();
    let loop_started = Instant::now();
    let mut stats = LoopStats::default();
    let mut last_reported = LoopStats::default();
    let mut last_report = Instant::now();

    while running.load(Ordering::Relaxed)
        && !shutdown.load(Ordering::Relaxed)
        && !engine.exit_requested()
    {
        if !read_zalo_frames(
            &mut send_stream,
            &mut read_buf,
            &mut parser,
            &mut engine,
            options.verbose,
            log_file,
            &mut stats,
        ) {
            break;
        }

        engine.poll_ui_actions();
        drain_outgoing(
            &mut engine,
            &mut pending_frames,
            &key,
            options.verbose,
            log_file,
            &mut recv_stream,
            &mut stats,
        );
        report_loop_stats(
            log_file,
            &stats,
            &mut last_reported,
            &mut last_report,
            pending_frames.len(),
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    let exit_reason = engine_exit_reason(&running, &shutdown, &engine);
    log(
        log_file,
        &format!("engine loop ending: reason={exit_reason}"),
    );
    engine.hangup("engine_exit");
    drain_outgoing(
        &mut engine,
        &mut pending_frames,
        &key,
        options.verbose,
        log_file,
        &mut recv_stream,
        &mut stats,
    );
    log(
        log_file,
        &format!(
            "zcall engine shutdown complete: uptime={}s, read={} bytes, frames_in={}/{}/{}, parse_errors={}, acks={}, frames_out={}/{} bytes, pending={}",
            loop_started.elapsed().as_secs(),
            stats.read_bytes,
            stats.json_frames,
            stats.raw_frames,
            stats.token_frames,
            stats.parse_errors,
            stats.acks,
            stats.written_frames,
            stats.written_bytes,
            pending_frames.len()
        ),
    );
}

fn read_zalo_frames(
    stream: &mut UnixStream,
    read_buf: &mut [u8; 8192],
    parser: &mut FrameParser,
    engine: &mut EngineCore,
    verbose: bool,
    log_file: Option<&File>,
    stats: &mut LoopStats,
) -> bool {
    match stream.read(read_buf) {
        Ok(0) => {
            log(log_file, "send socket EOF from Zalo, shutting down.");
            false
        }
        Ok(bytes_read) => {
            stats.read_bytes += bytes_read as u64;
            zcall::zcall_trace!("signaling read {bytes_read} bytes");
            for event in parser.push(&read_buf[..bytes_read]) {
                match event {
                    FrameEvent::Json(value) => {
                        stats.json_frames += 1;
                        if verbose {
                            let kind = value.get("type").and_then(|v| v.as_str()).unwrap_or("?");
                            let command = value
                                .get("command")
                                .map_or_else(|| "?".into(), std::string::ToString::to_string);
                            log(
                                log_file,
                                &format!("<- Zalo JSON: type={kind}, command={command}"),
                            );
                        }
                        engine.on_zalo_frame(&value);
                        // Zalo's unix-socket send queue releases one message
                        // per acknowledgement; acknowledge each parsed frame,
                        // not once per read that may contain several.
                        if !write_zalo_ack(stream, log_file) {
                            return false;
                        }
                        stats.acks += 1;
                    }
                    FrameEvent::Raw(raw) => {
                        stats.raw_frames += 1;
                        if verbose {
                            log(log_file, &format!("<- Zalo RAW: {raw}"));
                        }
                    }
                    FrameEvent::Error(error) => {
                        stats.parse_errors += 1;
                        log(log_file, &format!("Frame parse error: {error}"));
                    }
                    FrameEvent::Token(token) => {
                        stats.token_frames += 1;
                        zcall::zcall_debug!(
                            "<- Zalo token frame: {}",
                            zcall::logging::redact(&token)
                        );
                    }
                }
            }
            true
        }
        Err(ref error) if error.kind() == std::io::ErrorKind::WouldBlock => true,
        Err(ref error) if error.kind() == std::io::ErrorKind::Interrupted => true,
        Err(error) => {
            log(
                log_file,
                &format!("Error reading from send socket: {error}"),
            );
            false
        }
    }
}

fn write_zalo_ack(stream: &mut UnixStream, log_file: Option<&File>) -> bool {
    let mut remaining = b"ack\n".as_slice();
    let mut attempts = 0u16;
    while !remaining.is_empty() {
        match stream.write(remaining) {
            Ok(0) => return false,
            Ok(written) => remaining = &remaining[written..],
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                attempts = attempts.saturating_add(1);
                if attempts > 1_000 {
                    log(log_file, "send-channel ack timed out after 1s");
                    return false;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(error) => {
                log(
                    log_file,
                    &format!("Error writing send-channel ack: {error}"),
                );
                return false;
            }
        }
    }
    zcall::zcall_trace!("sent send-channel ack");
    true
}

/// One encrypted call-v2 frame, with its write progress. The Zalo channel is
/// non-blocking; keeping the exact encoded bytes lets a stalled peer drain and
/// the write resume without dropping or splitting a signaling frame.
struct PendingFrame {
    bytes: Vec<u8>,
    written: usize,
}

enum WriteOutcome {
    Complete,
    Blocked,
    Fatal,
}

fn enqueue_outgoing_frames(
    engine: &mut EngineCore,
    pending: &mut VecDeque<PendingFrame>,
    key: &[u8; 16],
    verbose: bool,
    log_file: Option<&File>,
) -> usize {
    let mut queued = 0usize;
    for frame in engine.poll_outgoing_frames() {
        let frame_type = frame
            .get("type")
            .and_then(|value| value.as_str())
            .unwrap_or("?");
        let command = frame
            .get("command")
            .map_or_else(|| "?".into(), std::string::ToString::to_string);
        if frame_type == "sendSignal"
            || frame_type == "request"
            || frame_type == "response"
            || frame_type == "update"
        {
            log(
                log_file,
                &format!("outgoing Zalo event: type={frame_type}, command={command}"),
            );
        }
        if verbose {
            log(
                log_file,
                &format!("-> Zalo JSON: type={frame_type}, command={command}"),
            );
        }
        let bytes = format_outgoing_frames(&frame, key);
        zcall::zcall_debug!(
            "queued call-v2 frame: type={}, command={}, encoded={} bytes",
            frame_type,
            command,
            bytes.len()
        );
        pending.push_back(PendingFrame { bytes, written: 0 });
        queued += 1;
    }
    // A peer that has not drained for minutes must not grow the queue forever.
    // Keep the partially written head intact; drop only unsent frames.
    if pending.len() > 256 {
        let dropped = pending.len() - 256;
        pending.truncate(256);
        log(
            log_file,
            &format!("dropped {dropped} stale call-v2 frame(s) under write backpressure"),
        );
    }
    queued
}

fn write_pending_frames(
    pending: &mut VecDeque<PendingFrame>,
    stream: &mut UnixStream,
    log_file: Option<&File>,
    stats: &mut LoopStats,
) {
    while let Some(frame) = pending.front_mut() {
        let frame_len = frame.bytes.len();
        match write_pending_frame(stream, frame, log_file) {
            WriteOutcome::Complete => {
                stats.written_frames += 1;
                stats.written_bytes += frame_len as u64;
                zcall::zcall_trace!("wrote call-v2 frame ({frame_len} bytes)");
                pending.pop_front();
            }
            WriteOutcome::Blocked => return,
            WriteOutcome::Fatal => {
                pending.clear();
                return;
            }
        }
    }
    let _ = stream.flush();
}

fn write_pending_frame(
    stream: &mut UnixStream,
    frame: &mut PendingFrame,
    log_file: Option<&File>,
) -> WriteOutcome {
    while frame.written < frame.bytes.len() {
        match stream.write(&frame.bytes[frame.written..]) {
            Ok(0) => return WriteOutcome::Fatal,
            Ok(written) => frame.written += written,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            // The engine loop must keep ticking media and camera work, so a
            // full socket yields until the next 5 ms iteration.
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                return WriteOutcome::Blocked;
            }
            Err(error) => {
                log(log_file, &format!("Error writing to recv socket: {error}"));
                return WriteOutcome::Fatal;
            }
        }
    }
    WriteOutcome::Complete
}

fn log(_file_opt: Option<&File>, msg: &str) {
    // All subsystems share one writer and one line format. `init` runs before
    // the first call, so startup diagnostics land in the same native log.
    zcall::logging::log(format_args!("[zcall-main] {msg}"));
}

fn chrono_timestamp_date() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = now / 86400;
    // Approximated ISO date format YYYYMMDD
    let mut year = 1970;
    let mut d = days;
    loop {
        let leap = if (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0) {
            366
        } else {
            365
        };
        if d < leap {
            break;
        }
        d -= leap;
        year += 1;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
    let m_days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut month = 1;
    for &md in &m_days {
        if d < md {
            break;
        }
        d -= md;
        month += 1;
    }
    let day = d + 1;
    format!("{year:04}{month:02}{day:02}")
}

#[cfg(test)]
#[path = "tests/main.rs"]
mod tests;
