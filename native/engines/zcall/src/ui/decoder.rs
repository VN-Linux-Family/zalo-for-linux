//! Hardware-first video decoding for the call UI.
//!
//! Compressed access units arrive from the engine on the UI session thread.
//! Each stream gets a worker that tries `Vulkan Video` first, retries with
//! `VA-API` when the Vulkan device lacks the codec extension (or rejects the
//! first frame), and only falls back to `FFmpeg`'s CPU decoder when neither
//! device can decode the stream.
//!
//! The hardware paths use the safe `ez-ffmpeg` wrapper around `FFmpeg`'s C
//! libraries (the same `ffmpeg-next`/`ffmpeg-sys-next` stack). The CPU path
//! uses `ffmpeg-next` directly. No subprocess is involved and both crates link
//! the system libavcodec through `pkg-config`.

use std::collections::VecDeque;
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use ffmpeg_next as ffmpeg;

use crate::ui::events::{Event, FrameData};
use crate::ui::logging::{self, ProbeBackend};

const REPLAY_LIMIT: usize = 16 * 1024 * 1024;
const MAX_SOFTWARE_PACKETS: usize = 256;
const MAX_FRAME_PIXELS: usize = 3840 * 2160;
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_millis(2500);
static HARDWARE_START: Mutex<()> = Mutex::new(());
static HW_STATE: Mutex<HwState> = Mutex::new(HwState::new());

static FFMPEG: OnceLock<Result<(), String>> = OnceLock::new();

const CODEC_KEYS: [&str; 4] = ["h264", "vp8", "vp9", "av1"];

#[derive(Clone, Copy)]
struct HwState {
    failed: [u8; 4],
    chosen: [Option<Backend>; 4],
}

impl HwState {
    const fn new() -> Self {
        Self {
            failed: [0; 4],
            chosen: [None; 4],
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Backend {
    Vulkan,
    Vaapi,
    Software,
}

impl Backend {
    const ORDER: [Self; 3] = [Self::Vulkan, Self::Vaapi, Self::Software];

    const fn name(self) -> &'static str {
        match self {
            Self::Vulkan => "Vulkan Video",
            Self::Vaapi => "VA-API",
            Self::Software => "software H.264",
        }
    }

    const fn hwaccel(self) -> Option<&'static str> {
        match self {
            Self::Vulkan => Some("vulkan"),
            Self::Vaapi => Some("vaapi"),
            Self::Software => None,
        }
    }

    const fn probe(self) -> Option<ProbeBackend> {
        match self {
            Self::Vulkan => Some(ProbeBackend::Vulkan),
            Self::Vaapi => Some(ProbeBackend::Vaapi),
            Self::Software => None,
        }
    }
}

#[derive(Clone, Debug)]
struct EncodedPacket {
    key: bool,
    captured_at: Instant,
    data: Vec<u8>,
}

struct SourceState {
    replay: Vec<EncodedPacket>,
    replay_bytes: usize,
    hw_bytes: Vec<u8>,
    hw_pos: usize,
    software: VecDeque<EncodedPacket>,
    received: u64,
    hw_times: VecDeque<Instant>,
    closed: bool,
    committed: bool,
    deadline: Option<Instant>,
}

struct StreamSource {
    state: Mutex<SourceState>,
    cond: Condvar,
}

impl StreamSource {
    fn new() -> Self {
        Self {
            state: Mutex::new(SourceState {
                replay: Vec::new(),
                replay_bytes: 0,
                hw_bytes: Vec::new(),
                hw_pos: 0,
                software: VecDeque::new(),
                received: 0,
                hw_times: VecDeque::new(),
                closed: false,
                committed: false,
                deadline: None,
            }),
            cond: Condvar::new(),
        }
    }

    fn push(&self, key: bool, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let captured_at = Instant::now();
        let packet = EncodedPacket {
            key,
            captured_at,
            data: data.to_vec(),
        };
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        state.received += 1;
        state.hw_times.push_back(captured_at);
        if !state.committed && state.replay_bytes.saturating_add(packet.data.len()) <= REPLAY_LIMIT
        {
            state.replay_bytes += packet.data.len();
            state.replay.push(packet.clone());
        }
        state.hw_bytes.extend_from_slice(&packet.data);
        state.software.push_back(packet);
        while state.software.len() > MAX_SOFTWARE_PACKETS {
            state.software.pop_front();
        }
        self.cond.notify_all();
    }

    fn reset_hardware(&self) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.committed {
            let consumed = state.hw_pos.min(state.hw_bytes.len());
            state.hw_bytes.drain(..consumed);
        } else {
            let replay = std::mem::take(&mut state.replay);
            state.hw_bytes.clear();
            for packet in &replay {
                state.hw_bytes.extend_from_slice(&packet.data);
            }
            state.replay = replay;
        }
        state.hw_pos = 0;
        state.deadline = Some(Instant::now() + FIRST_FRAME_TIMEOUT);
        self.cond.notify_all();
    }

    fn commit(&self) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        state.committed = true;
        state.replay.clear();
        state.replay.shrink_to_fit();
        state.replay_bytes = 0;
        let consumed = state.hw_pos.min(state.hw_bytes.len());
        state.hw_bytes.drain(..consumed);
        state.hw_pos = 0;
        state.deadline = None;
        self.cond.notify_all();
    }

    fn close(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.closed = true;
            self.cond.notify_all();
        }
    }

    fn is_closed(&self) -> bool {
        self.state.lock().is_ok_and(|state| state.closed)
    }

    fn received_count(&self) -> u64 {
        self.state.lock().map_or(0, |state| state.received)
    }

    fn take_latency(&self) -> Option<(Instant, Duration)> {
        self.state
            .lock()
            .ok()?
            .hw_times
            .pop_front()
            .map(|captured_at| (captured_at, captured_at.elapsed()))
    }

    fn next_software(&self) -> Option<EncodedPacket> {
        let mut state = self.state.lock().ok()?;
        loop {
            if let Some(packet) = state.software.pop_front() {
                return Some(packet);
            }
            if state.closed {
                return None;
            }
            state = self.cond.wait(state).ok()?;
        }
    }

    fn read(&self, buf: &mut [u8]) -> i32 {
        let Ok(mut state) = self.state.lock() else {
            return ffmpeg::ffi::AVERROR(ffmpeg::ffi::EIO);
        };
        loop {
            if state.hw_pos < state.hw_bytes.len() {
                if buf.is_empty() {
                    return 0;
                }
                let count = (state.hw_bytes.len() - state.hw_pos).min(buf.len());
                buf[..count].copy_from_slice(&state.hw_bytes[state.hw_pos..state.hw_pos + count]);
                state.hw_pos += count;
                if state.committed && state.hw_pos > 1_048_576 {
                    let consumed = state.hw_pos;
                    state.hw_bytes.drain(..consumed);
                    state.hw_pos = 0;
                }
                return i32::try_from(count).unwrap_or(i32::MAX);
            }
            if state.closed {
                return ffmpeg::ffi::AVERROR_EOF;
            }
            if state
                .deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
            {
                return ffmpeg::ffi::AVERROR(ffmpeg::ffi::ETIMEDOUT);
            }
            let wait = state
                .deadline
                .map_or(Duration::from_millis(50), |deadline| {
                    deadline
                        .saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(50))
                });
            let Ok((guard, _)) = self.cond.wait_timeout(state, wait) else {
                return ffmpeg::ffi::AVERROR(ffmpeg::ffi::EIO);
            };
            state = guard;
        }
    }

    fn seek(&self, offset: i64, whence: i32) -> i64 {
        let Ok(mut state) = self.state.lock() else {
            return i64::from(ffmpeg::ffi::AVERROR(ffmpeg::ffi::EIO));
        };
        if whence & ffmpeg::ffi::AVSEEK_SIZE != 0 {
            return i64::try_from(state.hw_bytes.len()).unwrap_or(i64::MAX);
        }
        let base = match whence & 0xffff {
            0 => 0,
            1 => i64::try_from(state.hw_pos).unwrap_or(i64::MAX),
            2 => i64::try_from(state.hw_bytes.len()).unwrap_or(i64::MAX),
            _ => return i64::from(ffmpeg::ffi::AVERROR(ffmpeg::ffi::ENOSYS)),
        };
        let target = base.saturating_add(offset);
        if target < 0
            || usize::try_from(target).map_or(true, |target| target > state.hw_bytes.len())
        {
            return i64::from(ffmpeg::ffi::AVERROR(ffmpeg::ffi::ENOSYS));
        }
        state.hw_pos = usize::try_from(target).unwrap_or(0);
        target
    }
}

struct StreamHandle {
    source: Arc<StreamSource>,
    _worker: std::thread::JoinHandle<()>,
}

#[derive(Clone, Copy)]
struct StreamContext<'a> {
    events: &'a SyncSender<Event>,
    ctx: &'a egui::Context,
    local: bool,
    src: u32,
}

/// Owns one decoder worker per `(local, src)` stream.
pub(super) struct DecoderHub {
    streams: std::collections::BTreeMap<(bool, u32), StreamHandle>,
    events: SyncSender<Event>,
    ctx: egui::Context,
}

impl DecoderHub {
    pub(super) fn new(events: SyncSender<Event>, ctx: egui::Context) -> Self {
        Self {
            streams: std::collections::BTreeMap::new(),
            events,
            ctx,
        }
    }

    pub(super) fn push(&mut self, local: bool, src: u32, key: bool, codec: &str, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let stream_key = (local, src);
        if let Some(stream) = self.streams.get(&stream_key) {
            stream.source.push(key, data);
            return;
        }
        let source = Arc::new(StreamSource::new());
        source.push(key, data);
        let worker_source = Arc::clone(&source);
        let events = self.events.clone();
        let ctx = self.ctx.clone();
        let codec = codec_name(codec);
        let name = if local {
            format!("zcall-camera-{src}")
        } else {
            format!("zcall-video-{src}")
        };
        let worker = std::thread::Builder::new()
            .name(name)
            .spawn(move || {
                decode_stream(
                    &worker_source,
                    codec,
                    StreamContext {
                        events: &events,
                        ctx: &ctx,
                        local,
                        src,
                    },
                );
            })
            .ok();
        let Some(worker) = worker else {
            crate::zcall_log!(
                "[zcall-video] cannot start decoder worker for local={local} src={src}"
            );
            return;
        };
        self.streams.insert(
            stream_key,
            StreamHandle {
                source,
                _worker: worker,
            },
        );
    }

    pub(super) fn clear(&mut self) {
        for (_, stream) in std::mem::take(&mut self.streams) {
            stream.source.close();
        }
    }
}

impl Drop for DecoderHub {
    fn drop(&mut self) {
        self.clear();
    }
}

fn decode_stream(source: &Arc<StreamSource>, codec: &'static str, stream: StreamContext<'_>) {
    let local = stream.local;
    let src = stream.src;
    for backend in Backend::ORDER {
        if source.is_closed() {
            return;
        }
        if !should_try(codec, backend) {
            continue;
        }
        match backend {
            Backend::Software => {
                crate::zcall_log!(
                    "[zcall-video] stream local={local} src={src}: using {codec} software decoder"
                );
                mark_chosen(codec, Backend::Software);
                run_software(source, codec, stream);
                return;
            }
            Backend::Vulkan | Backend::Vaapi => {
                match run_hardware(backend, source, codec, stream) {
                    HardwareOutcome::Decoded => {
                        mark_chosen(codec, backend);
                        return;
                    }
                    HardwareOutcome::Closed => return,
                    HardwareOutcome::Failed => {
                        mark_failed(codec, backend);
                        crate::zcall_log!(
                            "[zcall-video] stream local={local} src={src}: {} unavailable, retrying with the next decoder",
                            backend.name()
                        );
                    }
                }
            }
        }
    }
}

enum HardwareOutcome {
    Decoded,
    Failed,
    Closed,
}

fn run_hardware(
    backend: Backend,
    source: &Arc<StreamSource>,
    codec: &str,
    stream: StreamContext<'_>,
) -> HardwareOutcome {
    let local = stream.local;
    let src = stream.src;
    let Some(hwaccel) = backend.hwaccel() else {
        return HardwareOutcome::Failed;
    };
    let hardware_start: &'static Mutex<()> = &HARDWARE_START;
    let start_guard = hardware_start
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(probe) = backend.probe() {
        logging::begin_probe(probe);
    }
    source.reset_hardware();
    let read_source = Arc::clone(source);
    let seek_source = Arc::clone(source);
    let input = ez_ffmpeg::Input::new_by_read_callback(move |buf| read_source.read(buf))
        .set_seek_callback(move |offset, whence| seek_source.seek(offset, whence))
        .set_format(codec)
        .set_video_codec(codec)
        .set_find_stream_info(false)
        .set_io_buffer_size(32 * 1024)
        // Frame threading delays output by one picture per thread; a live
        // call preview needs low delay, not maximum throughput.
        .set_video_codec_opt("threads", "1")
        .set_video_codec_opt("flags", "low_delay")
        .set_hwaccel(hwaccel);
    let frames = ez_ffmpeg::frame_export::FrameExtractor::new(input)
        .sampling(ez_ffmpeg::frame_export::Sampling::All)
        .pixel(ez_ffmpeg::frame_export::PixelLayout::Rgba32)
        .channel_capacity(1)
        .frames();
    let mut frames = match frames {
        Ok(frames) => frames,
        Err(error) => {
            logging::end_probe();
            crate::zcall_log!(
                "[zcall-video] stream local={local} src={src}: {} open failed: {error}",
                backend.name()
            );
            return HardwareOutcome::Failed;
        }
    };
    let first = frames.next();
    let failed = logging::probe_failed();
    logging::end_probe();
    drop(start_guard);
    if failed {
        crate::zcall_log!(
            "[zcall-video] stream local={local} src={src}: {} rejected by the driver",
            backend.name()
        );
        return HardwareOutcome::Failed;
    }
    match first {
        Some(Ok(frame)) => {
            source.commit();
            crate::zcall_log!(
                "[zcall-video] stream local={local} src={src}: {} decoding {codec}",
                backend.name()
            );
            consume_hardware_frames(backend, frames, source, stream, frame)
        }
        Some(Err(error)) => {
            crate::zcall_log!(
                "[zcall-video] stream local={local} src={src}: {} first frame failed: {error}",
                backend.name()
            );
            HardwareOutcome::Failed
        }
        None => {
            if source.is_closed() {
                HardwareOutcome::Closed
            } else {
                HardwareOutcome::Failed
            }
        }
    }
}

fn consume_hardware_frames(
    backend: Backend,
    frames: ez_ffmpeg::frame_export::FrameIter,
    source: &Arc<StreamSource>,
    stream: StreamContext<'_>,
    first: ez_ffmpeg::frame_export::VideoFrame,
) -> HardwareOutcome {
    let local = stream.local;
    let src = stream.src;
    let mut target = EmitTarget::new(stream);
    let mut stats = EmitStats::new();
    let (captured_at, latency) = source
        .take_latency()
        .unwrap_or_else(|| (Instant::now(), Duration::ZERO));
    if target.send(first, captured_at) {
        stats.record(latency);
        crate::zcall_log!(
            "[zcall-video] stream local={local} src={src}: {} first frame end-to-end {latency:?}",
            backend.name()
        );
    }
    for frame in frames {
        match frame {
            Ok(frame) => {
                let (captured_at, latency) = source
                    .take_latency()
                    .unwrap_or_else(|| (Instant::now(), Duration::ZERO));
                if target.send(frame, captured_at) {
                    stats.record(latency);
                    stats.maybe_log(backend, source, stream);
                }
            }
            Err(error) => {
                crate::zcall_log!(
                    "[zcall-video] stream local={local} src={src}: {} stopped: {error}",
                    backend.name()
                );
                return HardwareOutcome::Decoded;
            }
        }
    }
    HardwareOutcome::Decoded
}

struct EmitTarget<'a> {
    stream: StreamContext<'a>,
    sequence: u64,
    first_frame: bool,
}

impl<'a> EmitTarget<'a> {
    fn new(stream: StreamContext<'a>) -> Self {
        Self {
            stream,
            sequence: 0,
            first_frame: true,
        }
    }

    fn send(&mut self, frame: ez_ffmpeg::frame_export::VideoFrame, captured_at: Instant) -> bool {
        let width = frame.width() as usize;
        let height = frame.height() as usize;
        if width == 0 || height == 0 || width.saturating_mul(height) > MAX_FRAME_PIXELS {
            return false;
        }
        let pixels = frame.into_vec();
        if pixels.len() != width.saturating_mul(height).saturating_mul(4) {
            return false;
        }
        if self.first_frame {
            self.first_frame = false;
            crate::zcall_log!(
                "[zcall-video] stream local={} src={}: first decoded frame {width}x{height}",
                self.stream.local,
                self.stream.src
            );
        }
        self.sequence = self.sequence.wrapping_add(1);
        send_frame(
            self.stream.events,
            self.stream.ctx,
            FrameData {
                local: self.stream.local,
                src: self.stream.src,
                width,
                height,
                sequence: self.sequence,
                captured_at,
                pixels,
            },
        );
        true
    }
}

struct EmitStats {
    emitted: u64,
    progress: Instant,
    latency_total: Duration,
    latency_max: Duration,
    latency_count: u64,
}

impl EmitStats {
    fn new() -> Self {
        Self {
            emitted: 0,
            progress: Instant::now(),
            latency_total: Duration::ZERO,
            latency_max: Duration::ZERO,
            latency_count: 0,
        }
    }

    fn record(&mut self, latency: Duration) {
        self.emitted += 1;
        self.latency_total += latency;
        self.latency_max = self.latency_max.max(latency);
        self.latency_count += 1;
    }

    fn maybe_log(&mut self, backend: Backend, source: &StreamSource, stream: StreamContext<'_>) {
        if !self.emitted.is_multiple_of(120) {
            return;
        }
        let divisor = u32::try_from(self.latency_count.max(1)).unwrap_or(1);
        let average = self.latency_total.checked_div(divisor).unwrap_or_default();
        crate::zcall_debug!(
            "[zcall-video] stream local={} src={}: {} decoded {} frames in {:?} (received {}, latency avg={average:?} max={:?})",
            stream.local,
            stream.src,
            backend.name(),
            self.emitted,
            self.progress.elapsed(),
            source.received_count(),
            self.latency_max
        );
        self.progress = Instant::now();
        self.latency_total = Duration::ZERO;
        self.latency_max = Duration::ZERO;
        self.latency_count = 0;
    }
}

fn run_software(source: &Arc<StreamSource>, codec: &str, stream: StreamContext<'_>) {
    let local = stream.local;
    let src = stream.src;
    let mut decoder = match SoftwareDecoder::new(codec) {
        Ok(decoder) => decoder,
        Err(error) => {
            crate::zcall_log!(
                "[zcall-video] stream local={local} src={src}: software {codec} decoder failed: {error}"
            );
            return;
        }
    };
    let mut sequence = 0u64;
    let mut emitted = 0u64;
    let mut progress = Instant::now();
    let mut latency_total = Duration::ZERO;
    let mut latency_max = Duration::ZERO;
    let mut latency_count = 0u64;
    while let Some(packet) = source.next_software() {
        if decoder.needs_keyframe() && !packet.key {
            continue;
        }
        match decoder.decode(&packet.data, packet.key) {
            Ok(frames) => {
                for (width, height, pixels) in frames {
                    sequence = sequence.wrapping_add(1);
                    let captured_at = packet.captured_at;
                    let latency = captured_at.elapsed();
                    send_frame(
                        stream.events,
                        stream.ctx,
                        FrameData {
                            local,
                            src,
                            width,
                            height,
                            sequence,
                            captured_at,
                            pixels,
                        },
                    );
                    emitted += 1;
                    latency_total += latency;
                    latency_max = latency_max.max(latency);
                    latency_count += 1;
                    if emitted == 1 {
                        crate::zcall_log!(
                            "[zcall-video] stream local={local} src={src}: first software frame {width}x{height} end-to-end {latency:?}"
                        );
                    }
                    if emitted.is_multiple_of(120) {
                        let average = latency_total
                            .checked_div(u32::try_from(latency_count.max(1)).unwrap_or(1))
                            .unwrap_or_default();
                        crate::zcall_debug!(
                            "[zcall-video] stream local={local} src={src}: software decoded {emitted} frames in {:?} (received {}, latency avg={average:?} max={latency_max:?})",
                            progress.elapsed(),
                            source.received_count()
                        );
                        progress = Instant::now();
                        latency_total = Duration::ZERO;
                        latency_max = Duration::ZERO;
                        latency_count = 0;
                    }
                }
            }
            Err(error) => {
                crate::zcall_debug!(
                    "[zcall-video] stream local={local} src={src}: software decode error: {error}"
                );
                decoder.mark_needs_keyframe();
            }
        }
    }
    decoder.flush(stream, &mut sequence);
}

fn send_frame(events: &SyncSender<Event>, ctx: &egui::Context, frame: FrameData) {
    match events.try_send(Event::Frame(frame)) {
        Ok(()) => ctx.request_repaint(),
        Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {}
    }
}

fn codec_name(codec: &str) -> &'static str {
    let codec = codec.trim().to_ascii_lowercase();
    if codec == "h264" || codec.starts_with("avc1") || codec.starts_with("avc3") {
        "h264"
    } else if codec == "vp8" || codec.starts_with("vp08") {
        "vp8"
    } else if codec == "vp9" || codec.starts_with("vp09") {
        "vp9"
    } else if codec == "av1" || codec.starts_with("av01") {
        "av1"
    } else {
        "h264"
    }
}

fn codec_index(codec: &str) -> Option<usize> {
    CODEC_KEYS.iter().position(|key| *key == codec)
}

const fn backend_bit(backend: Backend) -> u8 {
    match backend {
        Backend::Vulkan => 1,
        Backend::Vaapi => 2,
        Backend::Software => 4,
    }
}

const fn backend_rank(backend: Backend) -> u8 {
    match backend {
        Backend::Vulkan => 0,
        Backend::Vaapi => 1,
        Backend::Software => 2,
    }
}

fn should_try_state(state: HwState, index: usize, backend: Backend) -> bool {
    if state.failed[index] & backend_bit(backend) != 0 {
        return false;
    }
    state.chosen[index].is_none_or(|chosen| backend_rank(backend) >= backend_rank(chosen))
}

fn should_try(codec: &str, backend: Backend) -> bool {
    let Some(index) = codec_index(codec) else {
        return true;
    };
    let Ok(state) = HW_STATE.lock() else {
        return true;
    };
    should_try_state(*state, index, backend)
}

fn mark_failed(codec: &str, backend: Backend) {
    let Some(index) = codec_index(codec) else {
        return;
    };
    if let Ok(mut state) = HW_STATE.lock() {
        state.failed[index] |= backend_bit(backend);
    }
}

fn mark_chosen(codec: &str, backend: Backend) {
    let Some(index) = codec_index(codec) else {
        return;
    };
    if let Ok(mut state) = HW_STATE.lock() {
        state.chosen[index] = Some(backend);
    }
}

fn ensure_ffmpeg() -> Result<(), String> {
    FFMPEG
        .get_or_init(|| {
            ffmpeg::init().map_err(|error| format!("cannot initialize FFmpeg: {error}"))
        })
        .clone()
}

struct SoftwareDecoder {
    decoder: ffmpeg::decoder::Video,
    scaler: Option<(
        ffmpeg::format::Pixel,
        usize,
        usize,
        ffmpeg::software::scaling::Context,
    )>,
    rgba: ffmpeg::util::frame::Video,
    pixels: Vec<u8>,
    needs_keyframe: bool,
}

impl SoftwareDecoder {
    fn new(codec: &str) -> Result<Self, String> {
        ensure_ffmpeg()?;
        let descriptor = ffmpeg::decoder::find_by_name(codec)
            .ok_or_else(|| format!("FFmpeg has no {codec} decoder"))?;
        let mut context = ffmpeg::codec::context::Context::new_with_codec(descriptor);
        context.set_threading(ffmpeg::codec::threading::Config::count(1));
        context.set_flags(ffmpeg::codec::Flags::LOW_DELAY);
        let decoder = context
            .decoder()
            .open_as(descriptor)
            .map_err(|error| format!("cannot open {codec} decoder: {error}"))?
            .video()
            .map_err(|error| format!("{codec} is not a video decoder: {error}"))?;
        Ok(Self {
            decoder,
            scaler: None,
            rgba: ffmpeg::util::frame::Video::empty(),
            pixels: Vec::new(),
            needs_keyframe: true,
        })
    }

    const fn needs_keyframe(&self) -> bool {
        self.needs_keyframe
    }

    fn mark_needs_keyframe(&mut self) {
        self.needs_keyframe = true;
    }

    fn decode(&mut self, data: &[u8], key: bool) -> Result<Vec<(usize, usize, Vec<u8>)>, String> {
        let packet = ffmpeg::Packet::copy(data);
        if let Err(error) = self.decoder.send_packet(&packet) {
            self.needs_keyframe = true;
            return Err(format!("send packet: {error}"));
        }
        if key {
            self.needs_keyframe = false;
        }
        let mut output = Vec::new();
        loop {
            let mut frame = ffmpeg::util::frame::Video::empty();
            match self.decoder.receive_frame(&mut frame) {
                Ok(()) => {
                    if let Some(rgba) = self.convert(&frame)? {
                        output.push(rgba);
                    }
                }
                Err(ffmpeg::Error::Eof) => break,
                Err(ffmpeg::Error::Other { errno }) if errno == ffmpeg::error::EAGAIN => break,
                Err(error) => return Err(format!("receive frame: {error}")),
            }
        }
        Ok(output)
    }

    fn convert(
        &mut self,
        frame: &ffmpeg::util::frame::Video,
    ) -> Result<Option<(usize, usize, Vec<u8>)>, String> {
        let width = frame.width() as usize;
        let height = frame.height() as usize;
        if width == 0 || height == 0 || width.saturating_mul(height) > MAX_FRAME_PIXELS {
            return Ok(None);
        }
        let format = frame.format();
        let needs_scaler = self
            .scaler
            .as_ref()
            .is_none_or(|(known, w, h, _)| *known != format || *w != width || *h != height);
        if needs_scaler {
            let context = ffmpeg::software::scaling::Context::get(
                format,
                width as u32,
                height as u32,
                ffmpeg::format::Pixel::RGBA,
                width as u32,
                height as u32,
                ffmpeg::software::scaling::flag::Flags::BILINEAR,
            )
            .map_err(|error| format!("cannot create RGBA scaler: {error}"))?;
            self.scaler = Some((format, width, height, context));
            self.rgba = ffmpeg::util::frame::Video::empty();
        }
        let Some((_, _, _, scaler)) = self.scaler.as_mut() else {
            return Ok(None);
        };
        scaler
            .run(frame, &mut self.rgba)
            .map_err(|error| format!("cannot convert frame to RGBA: {error}"))?;
        let row = width.saturating_mul(4);
        self.pixels.resize(row.saturating_mul(height), 0);
        let stride = self.rgba.stride(0);
        let data = self.rgba.data(0);
        for y in 0..height {
            let source_start = y.saturating_mul(stride);
            let target_start = y.saturating_mul(row);
            let Some(source) = data.get(source_start..source_start.saturating_add(row)) else {
                return Ok(None);
            };
            let Some(target) = self.pixels.get_mut(target_start..target_start + row) else {
                return Ok(None);
            };
            target.copy_from_slice(source);
        }
        Ok(Some((width, height, std::mem::take(&mut self.pixels))))
    }

    fn flush(&mut self, stream: StreamContext<'_>, sequence: &mut u64) {
        if self.decoder.send_eof().is_err() {
            return;
        }
        loop {
            let mut frame = ffmpeg::util::frame::Video::empty();
            match self.decoder.receive_frame(&mut frame) {
                Ok(()) => match self.convert(&frame) {
                    Ok(Some((width, height, pixels))) => {
                        *sequence = sequence.wrapping_add(1);
                        send_frame(
                            stream.events,
                            stream.ctx,
                            FrameData {
                                local: stream.local,
                                src: stream.src,
                                width,
                                height,
                                sequence: *sequence,
                                captured_at: Instant::now(),
                                pixels,
                            },
                        );
                    }
                    Ok(None) => {}
                    Err(error) => {
                        crate::zcall_debug!("[zcall-video] flush convert failed: {error}");
                    }
                },
                Err(ffmpeg::Error::Eof) => break,
                Err(ffmpeg::Error::Other { errno }) if errno == ffmpeg::error::EAGAIN => break,
                Err(error) => {
                    crate::zcall_debug!("[zcall-video] flush receive failed: {error}");
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H264_SAMPLE: &[u8] = &[
        0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xc0, 0x0a, 0xdd, 0xec, 0x04, 0x40, 0x00, 0x00, 0x03,
        0x00, 0x40, 0x00, 0x00, 0x0c, 0x83, 0xc4, 0x89, 0xe0, 0x00, 0x00, 0x00, 0x01, 0x68, 0xce,
        0x0f, 0xc8, 0x00, 0x00, 0x01, 0x06, 0x05, 0xff, 0xff, 0x4d, 0xdc, 0x45, 0xe9, 0xbd, 0xe6,
        0xd9, 0x48, 0xb7, 0x96, 0x2c, 0xd8, 0x20, 0xd9, 0x23, 0xee, 0xef, 0x78, 0x32, 0x36, 0x34,
        0x20, 0x2d, 0x20, 0x63, 0x6f, 0x72, 0x65, 0x20, 0x31, 0x36, 0x35, 0x20, 0x72, 0x33, 0x32,
        0x32, 0x32, 0x20, 0x62, 0x33, 0x35, 0x36, 0x30, 0x35, 0x61, 0x20, 0x2d, 0x20, 0x48, 0x2e,
        0x32, 0x36, 0x34, 0x2f, 0x4d, 0x50, 0x45, 0x47, 0x2d, 0x34, 0x20, 0x41, 0x56, 0x43, 0x20,
        0x63, 0x6f, 0x64, 0x65, 0x63, 0x20, 0x2d, 0x20, 0x43, 0x6f, 0x70, 0x79, 0x6c, 0x65, 0x66,
        0x74, 0x20, 0x32, 0x30, 0x30, 0x33, 0x2d, 0x32, 0x30, 0x32, 0x35, 0x20, 0x2d, 0x20, 0x68,
        0x74, 0x74, 0x70, 0x3a, 0x2f, 0x2f, 0x77, 0x77, 0x77, 0x2e, 0x76, 0x69, 0x64, 0x65, 0x6f,
        0x6c, 0x61, 0x6e, 0x2e, 0x6f, 0x72, 0x67, 0x2f, 0x78, 0x32, 0x36, 0x34, 0x2e, 0x68, 0x74,
        0x6d, 0x6c, 0x20, 0x2d, 0x20, 0x6f, 0x70, 0x74, 0x69, 0x6f, 0x6e, 0x73, 0x3a, 0x20, 0x63,
        0x61, 0x62, 0x61, 0x63, 0x3d, 0x30, 0x20, 0x72, 0x65, 0x66, 0x3d, 0x31, 0x20, 0x64, 0x65,
        0x62, 0x6c, 0x6f, 0x63, 0x6b, 0x3d, 0x30, 0x3a, 0x30, 0x3a, 0x30, 0x20, 0x61, 0x6e, 0x61,
        0x6c, 0x79, 0x73, 0x65, 0x3d, 0x30, 0x3a, 0x30, 0x20, 0x6d, 0x65, 0x3d, 0x64, 0x69, 0x61,
        0x20, 0x73, 0x75, 0x62, 0x6d, 0x65, 0x3d, 0x30, 0x20, 0x70, 0x73, 0x79, 0x3d, 0x31, 0x20,
        0x70, 0x73, 0x79, 0x5f, 0x72, 0x64, 0x3d, 0x31, 0x2e, 0x30, 0x30, 0x3a, 0x30, 0x2e, 0x30,
        0x30, 0x20, 0x6d, 0x69, 0x78, 0x65, 0x64, 0x5f, 0x72, 0x65, 0x66, 0x3d, 0x30, 0x20, 0x6d,
        0x65, 0x5f, 0x72, 0x61, 0x6e, 0x67, 0x65, 0x3d, 0x31, 0x36, 0x20, 0x63, 0x68, 0x72, 0x6f,
        0x6d, 0x61, 0x5f, 0x6d, 0x65, 0x3d, 0x31, 0x20, 0x74, 0x72, 0x65, 0x6c, 0x6c, 0x69, 0x73,
        0x3d, 0x30, 0x20, 0x38, 0x78, 0x38, 0x64, 0x63, 0x74, 0x3d, 0x30, 0x20, 0x63, 0x71, 0x6d,
        0x3d, 0x30, 0x20, 0x64, 0x65, 0x61, 0x64, 0x7a, 0x6f, 0x6e, 0x65, 0x3d, 0x32, 0x31, 0x2c,
        0x31, 0x31, 0x20, 0x66, 0x61, 0x73, 0x74, 0x5f, 0x70, 0x73, 0x6b, 0x69, 0x70, 0x3d, 0x31,
        0x20, 0x63, 0x68, 0x72, 0x6f, 0x6d, 0x61, 0x5f, 0x71, 0x70, 0x5f, 0x6f, 0x66, 0x66, 0x73,
        0x65, 0x74, 0x3d, 0x30, 0x20, 0x74, 0x68, 0x72, 0x65, 0x61, 0x64, 0x73, 0x3d, 0x31, 0x20,
        0x6c, 0x6f, 0x6f, 0x6b, 0x61, 0x68, 0x65, 0x61, 0x64, 0x5f, 0x74, 0x68, 0x72, 0x65, 0x61,
        0x64, 0x73, 0x3d, 0x31, 0x20, 0x73, 0x6c, 0x69, 0x63, 0x65, 0x64, 0x5f, 0x74, 0x68, 0x72,
        0x65, 0x61, 0x64, 0x73, 0x3d, 0x30, 0x20, 0x6e, 0x72, 0x3d, 0x30, 0x20, 0x64, 0x65, 0x63,
        0x69, 0x6d, 0x61, 0x74, 0x65, 0x3d, 0x31, 0x20, 0x69, 0x6e, 0x74, 0x65, 0x72, 0x6c, 0x61,
        0x63, 0x65, 0x64, 0x3d, 0x30, 0x20, 0x62, 0x6c, 0x75, 0x72, 0x61, 0x79, 0x5f, 0x63, 0x6f,
        0x6d, 0x70, 0x61, 0x74, 0x3d, 0x30, 0x20, 0x63, 0x6f, 0x6e, 0x73, 0x74, 0x72, 0x61, 0x69,
        0x6e, 0x65, 0x64, 0x5f, 0x69, 0x6e, 0x74, 0x72, 0x61, 0x3d, 0x30, 0x20, 0x62, 0x66, 0x72,
        0x61, 0x6d, 0x65, 0x73, 0x3d, 0x30, 0x20, 0x77, 0x65, 0x69, 0x67, 0x68, 0x74, 0x70, 0x3d,
        0x30, 0x20, 0x6b, 0x65, 0x79, 0x69, 0x6e, 0x74, 0x3d, 0x31, 0x20, 0x6b, 0x65, 0x79, 0x69,
        0x6e, 0x74, 0x5f, 0x6d, 0x69, 0x6e, 0x3d, 0x31, 0x20, 0x73, 0x63, 0x65, 0x6e, 0x65, 0x63,
        0x75, 0x74, 0x3d, 0x30, 0x20, 0x69, 0x6e, 0x74, 0x72, 0x61, 0x5f, 0x72, 0x65, 0x66, 0x72,
        0x65, 0x73, 0x68, 0x3d, 0x30, 0x20, 0x72, 0x63, 0x3d, 0x63, 0x72, 0x66, 0x20, 0x6d, 0x62,
        0x74, 0x72, 0x65, 0x65, 0x3d, 0x30, 0x20, 0x63, 0x72, 0x66, 0x3d, 0x32, 0x33, 0x2e, 0x30,
        0x20, 0x71, 0x63, 0x6f, 0x6d, 0x70, 0x3d, 0x30, 0x2e, 0x36, 0x30, 0x20, 0x71, 0x70, 0x6d,
        0x69, 0x6e, 0x3d, 0x30, 0x20, 0x71, 0x70, 0x6d, 0x61, 0x78, 0x3d, 0x36, 0x39, 0x20, 0x71,
        0x70, 0x73, 0x74, 0x65, 0x70, 0x3d, 0x34, 0x20, 0x69, 0x70, 0x5f, 0x72, 0x61, 0x74, 0x69,
        0x6f, 0x3d, 0x31, 0x2e, 0x34, 0x30, 0x20, 0x61, 0x71, 0x3d, 0x30, 0x00, 0x80, 0x00, 0x00,
        0x01, 0x65, 0x88, 0x84, 0x3a, 0x11, 0x8a, 0x00, 0x02, 0x31, 0x71, 0xc0, 0x00, 0x43, 0xca,
        0x38, 0x00, 0x08, 0x05, 0xe0, 0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xc0, 0x0a, 0xdd, 0xec,
        0x04, 0x40, 0x00, 0x00, 0x03, 0x00, 0x40, 0x00, 0x00, 0x0c, 0x83, 0xc4, 0x89, 0xe0, 0x00,
        0x00, 0x00, 0x01, 0x68, 0xce, 0x0f, 0xc8, 0x00, 0x00, 0x01, 0x65, 0x88, 0x82, 0x02, 0x28,
        0x46, 0x28, 0x00, 0x09, 0x7c, 0xc7, 0x00, 0x01, 0x1d, 0xc8, 0xe0, 0x00, 0x20, 0x63, 0x80,
        0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xc0, 0x0a, 0xdd, 0xec, 0x04, 0x40, 0x00, 0x00, 0x03,
        0x00, 0x40, 0x00, 0x00, 0x0c, 0x83, 0xc4, 0x89, 0xe0, 0x00, 0x00, 0x00, 0x01, 0x68, 0xce,
        0x0f, 0xc8, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x08, 0xa1, 0x18, 0xa0, 0x00, 0x25, 0xf3,
        0x1c, 0x00, 0x04, 0x77, 0x23, 0x80, 0x00, 0x81, 0x8e,
    ];

    #[test]
    fn codec_strings_map_to_ffmpeg_demuxers() {
        assert_eq!(codec_name("avc1.42c01e"), "h264");
        assert_eq!(codec_name("h264"), "h264");
        assert_eq!(codec_name("vp09.00.10.08"), "vp9");
        assert_eq!(codec_name("av01.0.04M.08"), "av1");
        assert_eq!(codec_name("unknown"), "h264");
    }

    #[test]
    fn fallback_order_is_vulkan_then_vaapi_then_software() {
        assert_eq!(
            Backend::ORDER,
            [Backend::Vulkan, Backend::Vaapi, Backend::Software]
        );
    }

    #[test]
    fn failed_backends_are_skipped_after_the_probe() {
        let mut state = HwState::new();
        assert!(should_try_state(state, 0, Backend::Vulkan));
        state.failed[0] |= backend_bit(Backend::Vulkan);
        assert!(!should_try_state(state, 0, Backend::Vulkan));
        assert!(should_try_state(state, 0, Backend::Vaapi));
        state.chosen[0] = Some(Backend::Vaapi);
        assert!(!should_try_state(state, 0, Backend::Vulkan));
        assert!(should_try_state(state, 0, Backend::Vaapi));
        state.chosen[0] = Some(Backend::Software);
        assert!(!should_try_state(state, 0, Backend::Vaapi));
        assert!(should_try_state(state, 0, Backend::Software));
    }

    #[test]
    fn source_replays_from_the_first_keyframe_and_seeks() {
        let source = StreamSource::new();
        source.push(true, &[1, 2, 3]);
        source.push(false, &[4, 5]);
        source.reset_hardware();
        let mut buf = [0u8; 8];
        assert_eq!(source.read(&mut buf), 5);
        assert_eq!(&buf[..5], &[1, 2, 3, 4, 5]);
        assert_eq!(source.seek(0, 0), 0);
        assert_eq!(source.read(&mut buf), 5);
        source.commit();
        source.close();
        assert_eq!(source.read(&mut buf), ffmpeg::ffi::AVERROR_EOF);
    }

    #[test]
    fn software_decoder_turns_annex_b_into_rgba() {
        let mut decoder = SoftwareDecoder::new("h264").expect("open h264 decoder");
        let frames = decoder.decode(H264_SAMPLE, true).expect("decode sample");
        assert!(!frames.is_empty(), "the sample must yield a picture");
        let (width, height, pixels) = &frames[0];
        assert_eq!((*width, *height), (16, 16));
        assert_eq!(pixels.len(), 16 * 16 * 4);
    }

    #[test]
    fn egui_accepts_rgba_video_textures() {
        let ctx = egui::Context::default();
        let image = egui::ColorImage::from_rgba_unmultiplied([2, 2], &[0u8; 16]);
        let mut texture = ctx.load_texture("video", image, egui::TextureOptions::LINEAR);
        assert_eq!(texture.resolution(), [2, 2]);
        let partial = egui::ColorImage::from_rgba_unmultiplied([1, 1], &[1, 2, 3, 255]);
        texture.set_partial([0, 0], partial, egui::TextureOptions::LINEAR);
    }
}
