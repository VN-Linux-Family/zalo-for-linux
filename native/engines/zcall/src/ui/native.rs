//! In-process-managed UI transport.
//!
//! The UI is a module of the `zcall` executable. For the call window the engine
//! re-executes its own binary with `--ui`: the UI therefore has its own address
//! space (so closing it returns all of its RAM) without a separate binary or
//! crate. The two instances talk over a private Unix socket (mode 0600) in the
//! user's runtime directory; no environment variables are involved.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Seek, SeekFrom, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use openh264::decoder::Decoder;
use openh264::formats::YUVSource;
use serde_json::{json, Value};

use crate::ui::{UiAction, UiTransport};

const OUTBOUND_QUEUE: usize = 16;
const MAX_VIDEO_FRAME: usize = 8 * 1024 * 1024;
const UI_EXIT_GRACE: Duration = Duration::from_millis(2200);

enum Outbound {
    Json(Value),
    Video {
        local: bool,
        data: Vec<u8>,
        src: Option<u32>,
    },
    Stop,
}

pub struct SpawnedUiTransport {
    outbound: SyncSender<Outbound>,
    action_rx: Mutex<Receiver<UiAction>>,
    manager: Mutex<Option<thread::JoinHandle<()>>>,
}

impl SpawnedUiTransport {
    pub fn new() -> io::Result<Self> {
        let (outbound, receiver) = sync_channel(OUTBOUND_QUEUE);
        let (action_tx, action_rx) = sync_channel(OUTBOUND_QUEUE);
        let manager = thread::Builder::new()
            .name("zcall-ui-native".into())
            .spawn(move || manager_loop(&receiver, action_tx))?;
        Ok(Self {
            outbound,
            action_rx: Mutex::new(action_rx),
            manager: Mutex::new(Some(manager)),
        })
    }
}

impl Drop for SpawnedUiTransport {
    fn drop(&mut self) {
        let _ = self.outbound.send(Outbound::Stop);
        if let Ok(mut manager) = self.manager.lock() {
            if let Some(handle) = manager.take() {
                let _ = handle.join();
            }
        }
    }
}

impl UiTransport for SpawnedUiTransport {
    fn try_recv_action(&self) -> Option<UiAction> {
        self.action_rx.lock().ok()?.try_recv().ok()
    }

    fn send_message(&self, message: &Value) {
        match self.outbound.try_send(Outbound::Json(message.clone())) {
            Ok(()) | Err(TrySendError::Disconnected(_)) => {}
            Err(TrySendError::Full(_)) => {
                crate::zcall_debug!("[zcall-ui] native UI queue full; dropping control message");
            }
        }
    }

    fn send_video_frame(&self, _key: bool, _codec: &str, data: &[u8], src: Option<u32>) {
        self.queue_video(false, data, src);
    }

    fn send_local_video_frame(&self, _key: bool, _codec: &str, data: &[u8], src: Option<u32>) {
        self.queue_video(true, data, src);
    }
}

impl SpawnedUiTransport {
    fn queue_video(&self, local: bool, data: &[u8], src: Option<u32>) {
        if data.is_empty() || data.len() > MAX_VIDEO_FRAME {
            return;
        }
        match self.outbound.try_send(Outbound::Video {
            local,
            data: data.to_vec(),
            src,
        }) {
            Ok(()) | Err(TrySendError::Disconnected(_)) => {}
            Err(TrySendError::Full(_)) => {
                crate::zcall_trace!("[zcall-ui] native UI queue full; dropping preview frame");
            }
        }
    }
}

struct UiProcess {
    child: Child,
    socket: UnixStream,
    socket_path: PathBuf,
    close_at: Option<Instant>,
}

struct VideoStream {
    decoder: Decoder,
    path: PathBuf,
    file: Option<File>,
    pixels: Vec<u8>,
    width: usize,
    height: usize,
    failed: bool,
}

impl VideoStream {
    fn new(path: PathBuf) -> Option<Self> {
        match Decoder::new() {
            Ok(decoder) => Some(Self {
                decoder,
                path,
                file: None,
                pixels: Vec::new(),
                width: 0,
                height: 0,
                failed: false,
            }),
            Err(error) => {
                crate::zcall_log!("[zcall-ui] cannot create H.264 decoder: {error}");
                None
            }
        }
    }

    fn decode(&mut self, data: &[u8]) -> bool {
        if self.failed {
            return false;
        }
        let mut produced = false;
        for unit in openh264::nal_units(data) {
            match self.decoder.decode(unit) {
                Ok(Some(yuv)) => {
                    let (width, height) = yuv.dimensions();
                    let needed = yuv.rgba8_len();
                    if width == 0 || height == 0 || needed > 3840 * 2160 * 4 {
                        continue;
                    }
                    if self.pixels.len() != needed {
                        self.pixels.resize(needed, 0);
                    }
                    yuv.write_rgba8(&mut self.pixels);
                    self.width = width;
                    self.height = height;
                    produced = true;
                }
                Ok(None) => {}
                Err(error) => {
                    crate::zcall_debug!("[zcall-ui] H.264 decode skipped a corrupt unit: {error}");
                }
            }
        }
        if !produced {
            return false;
        }
        if self.file.is_none() {
            match OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .read(true)
                .mode(0o600)
                .open(&self.path)
            {
                Ok(file) => self.file = Some(file),
                Err(error) => {
                    crate::zcall_log!("[zcall-ui] cannot open shared frame file: {error}");
                    self.failed = true;
                    return false;
                }
            }
        }
        let Some(file) = self.file.as_mut() else {
            self.failed = true;
            return false;
        };
        if file.set_len(self.pixels.len() as u64).is_err()
            || file.seek(SeekFrom::Start(0)).is_err()
            || file.write_all(&self.pixels).is_err()
        {
            self.failed = true;
            return false;
        }
        true
    }
}

impl Drop for VideoStream {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

struct Manager {
    ui: Option<UiProcess>,
    last_state: Option<Value>,
    locale: String,
    action_tx: SyncSender<UiAction>,
    streams: BTreeMap<(bool, u32), VideoStream>,
    sequence: u64,
    spawn_failure_logged: bool,
}

fn manager_loop(receiver: &Receiver<Outbound>, action_tx: SyncSender<UiAction>) {
    let mut manager = Manager {
        ui: None,
        last_state: None,
        locale: "vi".to_owned(),
        action_tx,
        streams: BTreeMap::new(),
        sequence: 0,
        spawn_failure_logged: false,
    };
    loop {
        match receiver.recv_timeout(Duration::from_millis(20)) {
            Ok(Outbound::Stop) | Err(RecvTimeoutError::Disconnected) => {
                manager.stop();
                return;
            }
            Ok(message) => manager.handle(message),
            Err(RecvTimeoutError::Timeout) => {}
        }
        manager.tick();
    }
}

impl Manager {
    fn handle(&mut self, message: Outbound) {
        match message {
            Outbound::Json(value) => self.handle_json(&value),
            Outbound::Video { local, data, src } => self.handle_video(local, &data, src),
            Outbound::Stop => {}
        }
    }

    fn handle_json(&mut self, value: &Value) {
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if kind == "language" {
            if let Some(locale) = value.get("locale").and_then(Value::as_str) {
                if locale == "vi" || locale == "en" {
                    locale.clone_into(&mut self.locale);
                }
            }
            self.write_json(value);
            return;
        }
        if kind == "state" {
            self.apply_state_memory(value);
            self.last_state = Some(value.clone());
            self.ensure_ui();
        } else if kind == "close" {
            self.last_state = None;
            self.streams.clear();
            if self.ui.is_some() {
                self.write_json(value);
                if let Some(ui) = self.ui.as_mut() {
                    ui.close_at = Some(Instant::now() + UI_EXIT_GRACE);
                }
                return;
            }
        }
        self.write_json(value);
    }

    fn apply_state_memory(&mut self, value: &Value) {
        let phase = value
            .get("phase")
            .and_then(Value::as_str)
            .unwrap_or("ended");
        if phase == "ended" {
            self.streams.clear();
            return;
        }
        let video = value.get("video").and_then(Value::as_bool).unwrap_or(false);
        let group = value.get("group").and_then(Value::as_bool).unwrap_or(false);
        let camera = value
            .get("cameraOn")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let sharing = value
            .get("sharing")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let peer_cam_off = value
            .get("peerCamOff")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !video && !group {
            self.streams.clear();
            return;
        }
        if !camera && !sharing {
            self.streams.retain(|(local, _), _| !*local);
        }
        if peer_cam_off {
            self.streams.retain(|(local, src), _| *local || *src != 0);
        }
        if let Some(members) = value.get("members").and_then(Value::as_array) {
            for member in members {
                let cam_off = member
                    .get("camOff")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let src = member
                    .get("src")
                    .and_then(Value::as_str)
                    .and_then(|src| src.parse::<u32>().ok());
                if cam_off {
                    if let Some(src) = src {
                        self.streams.remove(&(false, src));
                    }
                }
            }
        }
    }

    fn handle_video(&mut self, local: bool, data: &[u8], src: Option<u32>) {
        if self.ui.is_none() {
            return;
        }
        let group_tile = src.is_some();
        let key = (local && !group_tile, src.unwrap_or(0));
        if !self.streams.contains_key(&key) {
            let path = shared_frame_path(self.streams.len());
            let Some(stream) = VideoStream::new(path) else {
                return;
            };
            self.streams.insert(key, stream);
        }
        let Some(stream) = self.streams.get_mut(&key) else {
            return;
        };
        if !stream.decode(data) {
            return;
        }
        self.sequence = self.sequence.wrapping_add(1);
        let header = json!({
            "type":"frame",
            "local":key.0,
            "src":key.1,
            "width":stream.width,
            "height":stream.height,
            "path":stream.path,
            "seq":self.sequence,
        });
        self.write_json(&header);
    }

    fn ensure_ui(&mut self) {
        if self.ui.is_some() {
            return;
        }
        match spawn_ui(&self.locale, self.action_tx.clone()) {
            Ok(ui) => {
                self.spawn_failure_logged = false;
                self.ui = Some(ui);
                // Keep the last state warm for a renderer that reconnects.
                if let Some(state) = self.last_state.clone() {
                    self.write_json(&state);
                }
            }
            Err(error) => {
                if !self.spawn_failure_logged {
                    self.spawn_failure_logged = true;
                    crate::zcall_log!("[zcall-ui] cannot start native call UI: {error}");
                }
            }
        }
    }

    fn write_json(&mut self, value: &Value) {
        let Some(ui) = self.ui.as_mut() else {
            return;
        };
        let result = serde_json::to_writer(&mut ui.socket, value)
            .map_err(io::Error::other)
            .and_then(|()| ui.socket.write_all(b"\n"));
        if let Err(error) = result {
            crate::zcall_log!("[zcall-ui] native UI write failed: {error}");
            self.stop();
        }
    }

    fn tick(&mut self) {
        if let Some(ui) = self.ui.as_mut() {
            if ui
                .close_at
                .is_some_and(|deadline| Instant::now() >= deadline)
            {
                self.stop();
                return;
            }
            if ui.child.try_wait().ok().flatten().is_some() {
                crate::zcall_debug!("[zcall-ui] native UI exited");
                self.stop();
            }
        }
    }

    fn stop(&mut self) {
        if let Some(mut ui) = self.ui.take() {
            let _ = ui.socket.shutdown(std::net::Shutdown::Both);
            if !matches!(ui.child.try_wait(), Ok(Some(_))) {
                let _ = ui.child.kill();
                let _ = ui.child.wait();
            }
            let _ = std::fs::remove_file(&ui.socket_path);
        }
        self.streams.clear();
    }
}

fn spawn_ui(locale: &str, action_tx: SyncSender<UiAction>) -> Result<UiProcess, String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let socket_path = unique_socket_path();
    let _ = std::fs::remove_file(&socket_path);
    let listener = UnixListener::bind(&socket_path).map_err(|error| error.to_string())?;
    let _ = std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600));
    listener
        .set_nonblocking(true)
        .map_err(|error| error.to_string())?;
    let assets = assets_dir().ok_or_else(|| "call UI assets directory not found".to_string())?;
    let mut child = Command::new(&exe)
        .arg("--ui")
        .arg("--socket")
        .arg(&socket_path)
        .arg("--assets")
        .arg(&assets)
        .arg("--locale")
        .arg(locale)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|error| format!("cannot re-exec zcall UI mode: {error}"))?;

    let deadline = Instant::now() + Duration::from_secs(3);
    let socket = loop {
        match listener.accept() {
            Ok((socket, _)) => break socket,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(&socket_path);
                return Err(format!("cannot accept UI socket: {error}"));
            }
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(&socket_path);
            return Err("timed out waiting for the call UI".to_string());
        }
        if child.try_wait().ok().flatten().is_some() {
            let _ = std::fs::remove_file(&socket_path);
            return Err("call UI exited during startup".to_string());
        }
        thread::sleep(Duration::from_millis(5));
    };
    let reader = socket.try_clone().map_err(|error| error.to_string())?;
    let _ = thread::Builder::new()
        .name("zcall-ui-action-reader".into())
        .spawn(move || read_actions(&reader, &action_tx));
    Ok(UiProcess {
        child,
        socket,
        socket_path,
        close_at: None,
    })
}

fn read_actions(stream: &UnixStream, actions: &SyncSender<UiAction>) {
    let reader = BufReader::new(stream);
    for line in reader.lines() {
        let Ok(line) = line else {
            break;
        };
        if line.is_empty() {
            continue;
        }
        match serde_json::from_str::<UiAction>(&line) {
            Ok(action) => {
                if actions.send(action).is_err() {
                    break;
                }
            }
            Err(error) => {
                crate::zcall_debug!("[zcall-ui] malformed native UI action: {error}");
            }
        }
    }
}

fn unique_socket_path() -> PathBuf {
    let directory = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .unwrap_or_else(std::env::temp_dir);
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.subsec_nanos());
    directory.join(format!("zcall-ui-{}-{nonce}.sock", std::process::id()))
}

fn assets_dir() -> Option<PathBuf> {
    let mut candidates = Vec::with_capacity(4);
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("assets"));
            candidates.push(dir.join("../../app/native/zcall/assets"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("app/native/zcall/assets"));
        candidates.push(cwd.join("assets"));
    }
    candidates.into_iter().find(|path| {
        path.join("fonts/ZaloSegoeUI-Regular.ttf").is_file()
            && path.join("fonts/ZaloSegoeUI-Semibold.ttf").is_file()
    })
}

fn shared_frame_path(index: usize) -> PathBuf {
    let directory = if Path::new("/dev/shm").is_dir() {
        PathBuf::from("/dev/shm")
    } else {
        std::env::temp_dir()
    };
    directory.join(format!(
        "zcall-ui-frame-{}-{index}.rgba",
        std::process::id()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_path_stays_inside_the_unix_socket_limit() {
        let path = unique_socket_path();
        assert!(path.as_os_str().len() < 100);
        assert!(path
            .to_string_lossy()
            .contains(&std::process::id().to_string()));
    }

    #[test]
    fn shared_frame_path_uses_a_shared_memory_filesystem_when_available() {
        let path = shared_frame_path(3);
        if Path::new("/dev/shm").is_dir() {
            assert!(path.starts_with("/dev/shm"));
        }
        assert!(path.to_string_lossy().ends_with("-3.rgba"));
    }
}
