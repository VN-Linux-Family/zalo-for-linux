//! Runtime-discovered `GStreamer` video decoding with an `OpenH264` fallback.
//!
//! Compressed access units arrive from the engine on the UI session thread.
//! Each stream gets a worker that walks the hardware decoder order at runtime:
//! Vulkan Video, NVIDIA NVDEC, VA-API, and finally the BSD-licensed
//! `OpenH264` crate when the machine has no usable hardware decoder
//! (`gst-plugins-base` + `gst-plugins-good` only).
//!
//! Elements are never created up front. Every candidate is looked up with
//! `ElementFactory::find` when a stream starts, and the first decoded picture
//! is the commit point. A pipeline that cannot produce that picture is torn
//! down without disturbing the replay buffer, so the next candidate (or the
//! CPU fallback) starts at the same access unit.
//!
//! H.265 is hardware-only. Its candidate list never contains a CPU element:
//! when no clean hardware decoder exists, the stream stays on H.264 and the
//! signaling layer keeps H.265 disabled.

use std::collections::VecDeque;
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use gst::prelude::*;
use gst_app::{AppSink, AppSrc};
use gst_video::prelude::*;
use gstreamer as gst;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;
use openh264::formats::YUVSource;

use crate::ui::events::{Event, FrameData};
use crate::ui::logging;

const REPLAY_LIMIT: usize = 4 * 1024 * 1024;
const MAX_QUEUED_PACKETS: usize = 16;
const MAX_FRAME_PIXELS: usize = 3840 * 2160;
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_millis(2500);
const SAMPLE_WAIT: Duration = Duration::from_millis(5);
const MAX_LATENCY_SAMPLES: usize = 512;
const CODECS: usize = 2;
const MAX_DECODERS: usize = 4;

static GST: OnceLock<Result<(), String>> = OnceLock::new();
static HARDWARE_START: Mutex<()> = Mutex::new(());
static HW_STATE: Mutex<HwState> = Mutex::new(HwState::new());

const VULKAN_BRIDGES: &[&[&str]] = &[&["vulkandownload"], &[]];
const NVIDIA_BRIDGES: &[&[&str]] = &[
    &["cudadownload"],
    &["gldownload"],
    &["glupload", "gldownload"],
    &[],
];
const VA_BRIDGES: &[&[&str]] = &[&["vapostproc"], &["glupload", "gldownload"], &[]];
const VA_LEGACY_BRIDGES: &[&[&str]] = &[&["vaapipostproc"], &["glupload", "gldownload"], &[]];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DecoderKind {
    Vulkan,
    Nvidia,
    Vaapi,
}

impl DecoderKind {
    const fn label(self) -> &'static str {
        match self {
            Self::Vulkan => "Vulkan Video",
            Self::Nvidia => "NVIDIA NVDEC",
            Self::Vaapi => "VA-API",
        }
    }
}

#[derive(Clone, Copy)]
struct DecoderCandidate {
    kind: DecoderKind,
    element: &'static str,
    bridges: &'static [&'static [&'static str]],
}

const H264_DECODERS: [DecoderCandidate; 4] = [
    DecoderCandidate {
        kind: DecoderKind::Vulkan,
        element: "vulkanh264dec",
        bridges: VULKAN_BRIDGES,
    },
    DecoderCandidate {
        kind: DecoderKind::Nvidia,
        element: "nvh264dec",
        bridges: NVIDIA_BRIDGES,
    },
    DecoderCandidate {
        kind: DecoderKind::Vaapi,
        element: "vah264dec",
        bridges: VA_BRIDGES,
    },
    DecoderCandidate {
        kind: DecoderKind::Vaapi,
        element: "vaapih264dec",
        bridges: VA_LEGACY_BRIDGES,
    },
];

const H265_DECODERS: [DecoderCandidate; 4] = [
    DecoderCandidate {
        kind: DecoderKind::Vulkan,
        element: "vulkanh265dec",
        bridges: VULKAN_BRIDGES,
    },
    DecoderCandidate {
        kind: DecoderKind::Nvidia,
        element: "nvh265dec",
        bridges: NVIDIA_BRIDGES,
    },
    DecoderCandidate {
        kind: DecoderKind::Vaapi,
        element: "vah265dec",
        bridges: VA_BRIDGES,
    },
    DecoderCandidate {
        kind: DecoderKind::Vaapi,
        element: "vaapih265dec",
        bridges: VA_LEGACY_BRIDGES,
    },
];

struct HwState {
    failed: [[bool; MAX_DECODERS]; CODECS],
    chosen: [Option<usize>; CODECS],
}

impl HwState {
    const fn new() -> Self {
        Self {
            failed: [[false; MAX_DECODERS]; CODECS],
            chosen: [None; CODECS],
        }
    }
}

#[derive(Clone, Debug)]
struct EncodedPacket {
    key: bool,
    captured_at: Instant,
    data: Vec<u8>,
}

enum NextPacket {
    Packet(EncodedPacket),
    Timeout,
    Closed,
}

struct SourceState {
    replay: VecDeque<EncodedPacket>,
    replay_bytes: usize,
    queue: VecDeque<EncodedPacket>,
    latencies: VecDeque<Instant>,
    received: u64,
    closed: bool,
    committed: bool,
}

struct StreamSource {
    state: Mutex<SourceState>,
    cond: Condvar,
    epoch: Instant,
}

impl StreamSource {
    fn new() -> Self {
        Self {
            state: Mutex::new(SourceState {
                replay: VecDeque::new(),
                replay_bytes: 0,
                queue: VecDeque::new(),
                latencies: VecDeque::new(),
                received: 0,
                closed: false,
                committed: false,
            }),
            cond: Condvar::new(),
            epoch: Instant::now(),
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
        state.received = state.received.saturating_add(1);
        state.latencies.push_back(captured_at);
        while state.latencies.len() > MAX_LATENCY_SAMPLES {
            state.latencies.pop_front();
        }
        if !state.committed {
            if key {
                // Fallback must start at the newest decodable GOP instead of
                // replaying the whole call history.
                state.replay.clear();
                state.replay_bytes = 0;
            }
            if state.replay_bytes.saturating_add(packet.data.len()) <= REPLAY_LIMIT {
                state.replay_bytes = state.replay_bytes.saturating_add(packet.data.len());
                state.replay.push_back(packet.clone());
            }
        }
        state.queue.push_back(packet);
        while state.queue.len() > MAX_QUEUED_PACKETS {
            state.queue.pop_front();
        }
        self.cond.notify_all();
    }

    fn reset_hardware(&self) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if !state.committed {
            let SourceState { queue, replay, .. } = &mut *state;
            queue.clone_from(replay);
        }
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
            .latencies
            .pop_front()
            .map(|captured_at| (captured_at, captured_at.elapsed()))
    }

    fn pts(&self, packet: &EncodedPacket) -> gst::ClockTime {
        let elapsed = packet.captured_at.saturating_duration_since(self.epoch);
        gst::ClockTime::from_nseconds(u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX))
    }

    fn next(&self, wait: Duration) -> NextPacket {
        let Ok(mut state) = self.state.lock() else {
            return NextPacket::Closed;
        };
        loop {
            if let Some(packet) = state.queue.pop_front() {
                return NextPacket::Packet(packet);
            }
            if state.closed {
                return NextPacket::Closed;
            }
            let Ok((guard, timeout)) = self.cond.wait_timeout(state, wait) else {
                return NextPacket::Closed;
            };
            state = guard;
            if timeout.timed_out() && state.queue.is_empty() {
                return NextPacket::Timeout;
            }
        }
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
    let usage = stream_usage(local, src);
    if let Err(error) = ensure_gstreamer() {
        crate::zcall_log!("[zcall-video] stream local={local} src={src}: {error}; using OpenH264");
        if codec == "h264" {
            logging::set_decoder_backend(&usage, "h264", "OpenH264", None, false);
            run_software(source, stream);
        }
        return;
    }
    let Some(codec_index) = codec_index(codec) else {
        crate::zcall_log!(
            "[zcall-video] stream local={local} src={src}: unsupported codec {codec}"
        );
        return;
    };
    for (index, candidate) in decoder_candidates(codec).iter().enumerate() {
        if source.is_closed() {
            return;
        }
        if !should_try(codec_index, index) {
            continue;
        }
        if gst::ElementFactory::find(candidate.element).is_none() {
            crate::zcall_debug!(
                "[zcall-video] stream local={local} src={src}: {} element {} is not installed",
                candidate.kind.label(),
                candidate.element
            );
            continue;
        }
        match run_hardware(*candidate, source, codec, stream) {
            HardwareOutcome::Decoded => {
                mark_chosen(codec_index, index);
                return;
            }
            HardwareOutcome::Closed => return,
            HardwareOutcome::Failed => {
                mark_failed(codec_index, index);
                crate::zcall_log!(
                    "[zcall-video] stream local={local} src={src}: {} ({}) unavailable, retrying with the next decoder",
                    candidate.kind.label(),
                    candidate.element
                );
            }
        }
    }
    if codec == "h264" {
        crate::zcall_log!(
            "[zcall-video] stream local={local} src={src}: using OpenH264 software decoder"
        );
        logging::set_decoder_backend(&usage, "h264", "OpenH264", None, false);
        mark_software_chosen(codec_index);
        run_software(source, stream);
    } else {
        crate::zcall_log!(
            "[zcall-video] stream local={local} src={src}: no clean H.265 hardware decoder; keeping the stream on the H.264 default"
        );
        logging::set_decoder_backend(&usage, "h265", "unavailable", None, false);
    }
}

enum HardwareOutcome {
    Decoded,
    Failed,
    Closed,
}

fn run_hardware(
    candidate: DecoderCandidate,
    source: &Arc<StreamSource>,
    codec: &str,
    stream: StreamContext<'_>,
) -> HardwareOutcome {
    let local = stream.local;
    let src = stream.src;
    let usage = stream_usage(local, src);
    let start_guard = HARDWARE_START
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    source.reset_hardware();
    let Some(pipeline) = open_decoder_pipeline(candidate, codec, local, src) else {
        return HardwareOutcome::Failed;
    };
    let mut target = EmitTarget::new(stream);
    let mut stats = EmitStats::new();
    let deadline = Instant::now() + FIRST_FRAME_TIMEOUT;
    let mut first = true;
    let mut start_guard = Some(start_guard);
    loop {
        let report = drain_hardware(
            &pipeline,
            source,
            &mut target,
            &mut stats,
            candidate,
            stream,
            &mut first,
        );
        if let Some(error) = report.error {
            crate::zcall_log!(
                "[zcall-video] stream local={local} src={src}: {} produced an unusable sample: {error}",
                candidate.kind.label()
            );
            return HardwareOutcome::Failed;
        }
        if let Some(latency) = report.first_latency {
            source.commit();
            drop(start_guard.take());
            crate::zcall_log!(
                "[zcall-video] stream local={local} src={src}: {} ({}) decoding {codec}, first frame end-to-end {latency:?}",
                candidate.kind.label(),
                candidate.element
            );
            logging::set_decoder_backend(
                &usage,
                codec,
                candidate.kind.label(),
                Some(candidate.element),
                true,
            );
        }
        if let Some(error) = pipeline.error() {
            crate::zcall_log!(
                "[zcall-video] stream local={local} src={src}: {} stopped: {error}",
                candidate.kind.label()
            );
            return if first {
                HardwareOutcome::Failed
            } else {
                HardwareOutcome::Decoded
            };
        }
        if source.is_closed() {
            return HardwareOutcome::Closed;
        }
        if first && Instant::now() >= deadline {
            crate::zcall_log!(
                "[zcall-video] stream local={local} src={src}: {} produced no frame within {FIRST_FRAME_TIMEOUT:?}",
                candidate.kind.label()
            );
            return HardwareOutcome::Failed;
        }
        let wait = if first {
            deadline
                .saturating_duration_since(Instant::now())
                .min(SAMPLE_WAIT)
        } else {
            SAMPLE_WAIT
        };
        match source.next(wait) {
            NextPacket::Packet(packet) => {
                let pts = source.pts(&packet);
                if let Err(error) = pipeline.push(&packet, pts) {
                    crate::zcall_log!(
                        "[zcall-video] stream local={local} src={src}: {} rejected input: {error}",
                        candidate.kind.label()
                    );
                    return if first {
                        HardwareOutcome::Failed
                    } else {
                        HardwareOutcome::Decoded
                    };
                }
            }
            NextPacket::Timeout => {}
            NextPacket::Closed => {
                if !first {
                    let _ = pipeline.eos();
                }
                return HardwareOutcome::Closed;
            }
        }
    }
}

fn open_decoder_pipeline(
    candidate: DecoderCandidate,
    codec: &str,
    local: bool,
    src: u32,
) -> Option<DecoderPipeline> {
    let bridge = available_bridge(candidate)?;
    match DecoderPipeline::new(codec, candidate.element, &bridge) {
        Ok(pipeline) => Some(pipeline),
        Err(error) => {
            crate::zcall_log!(
                "[zcall-video] stream local={local} src={src}: {} pipeline failed: {error}",
                candidate.kind.label()
            );
            None
        }
    }
}

struct DrainReport {
    first_latency: Option<Duration>,
    error: Option<String>,
}

fn drain_hardware(
    pipeline: &DecoderPipeline,
    source: &StreamSource,
    target: &mut EmitTarget<'_>,
    stats: &mut EmitStats,
    candidate: DecoderCandidate,
    stream: StreamContext<'_>,
    first: &mut bool,
) -> DrainReport {
    let mut first_latency = None;
    while let Some(sample) = pipeline.try_pull(Duration::ZERO) {
        let (width, height, pixels) = match sample_pixels(&sample) {
            Ok(frame) => frame,
            Err(error) => {
                return DrainReport {
                    first_latency,
                    error: Some(error),
                };
            }
        };
        let (captured_at, latency) = source
            .take_latency()
            .unwrap_or_else(|| (Instant::now(), Duration::ZERO));
        if target.send(width, height, pixels, captured_at) {
            stats.record(latency);
            stats.maybe_log(candidate, source, stream);
        }
        if *first {
            *first = false;
            first_latency = Some(latency);
        }
    }
    DrainReport {
        first_latency,
        error: None,
    }
}

fn available_bridge(candidate: DecoderCandidate) -> Option<Vec<&'static str>> {
    candidate
        .bridges
        .iter()
        .find(|chain| {
            chain
                .iter()
                .all(|name| gst::ElementFactory::find(name).is_some())
        })
        .map(|chain| chain.to_vec())
}

struct DecoderPipeline {
    pipeline: gst::Pipeline,
    src: AppSrc,
    sink: AppSink,
    bus: gst::Bus,
}

impl DecoderPipeline {
    fn new(codec: &str, decoder: &str, bridge: &[&str]) -> Result<Self, String> {
        ensure_gstreamer()?;
        let (parser_name, media_type) = if codec == "h265" {
            ("h265parse", "video/x-h265")
        } else {
            ("h264parse", "video/x-h264")
        };
        let pipeline = gst::Pipeline::new();
        let src = AppSrc::builder()
            .is_live(true)
            .format(gst::Format::Time)
            .stream_type(gst_app::AppStreamType::Stream)
            .max_bytes(2 * 1024 * 1024)
            .block(false)
            .do_timestamp(false)
            .build();
        let parser = make_element(parser_name)?;
        let decoder_element = make_element(decoder)?;
        let convert = make_element("videoconvert")?;
        let capsfilter = make_element("capsfilter")?;
        let sink = AppSink::builder()
            .max_buffers(1)
            .drop(true)
            .sync(false)
            .async_(false)
            .build();
        let output_caps = gst::Caps::builder("video/x-raw")
            .field("format", "RGBA")
            .build();
        capsfilter.set_property("caps", &output_caps);
        let mut elements = Vec::with_capacity(bridge.len() + 6);
        elements.push(src.clone().upcast::<gst::Element>());
        elements.push(parser);
        elements.push(decoder_element);
        for name in bridge {
            elements.push(make_element(name)?);
        }
        elements.push(convert);
        elements.push(capsfilter);
        elements.push(sink.clone().upcast::<gst::Element>());
        pipeline
            .add_many(elements.iter())
            .map_err(|error| format!("cannot assemble decoder pipeline: {error}"))?;
        gst::Element::link_many(elements.iter())
            .map_err(|error| format!("cannot link decoder pipeline: {error}"))?;
        let input_caps = gst::Caps::builder(media_type)
            .field("stream-format", "byte-stream")
            .field("alignment", "au")
            .build();
        src.set_caps(Some(&input_caps));
        src.set_format(gst::Format::Time);
        let bus = pipeline
            .bus()
            .ok_or_else(|| "decoder pipeline has no bus".to_string())?;
        pipeline
            .set_state(gst::State::Playing)
            .map_err(|error| format!("cannot start decoder pipeline: {error}"))?;
        Ok(Self {
            pipeline,
            src,
            sink,
            bus,
        })
    }

    fn push(&self, packet: &EncodedPacket, pts: gst::ClockTime) -> Result<(), String> {
        let mut buffer = gst::Buffer::with_size(packet.data.len())
            .map_err(|error| format!("cannot allocate input buffer: {error}"))?;
        {
            let Some(buffer) = buffer.get_mut() else {
                return Err("input buffer is not writable".to_string());
            };
            buffer.set_pts(pts);
            buffer
                .copy_from_slice(0, &packet.data)
                .map_err(|unused| format!("cannot fill input buffer ({unused} bytes unused)"))?;
        }
        self.src
            .push_buffer(buffer)
            .map_err(|error| format!("appsrc rejected the packet: {error}"))?;
        Ok(())
    }

    fn try_pull(&self, wait: Duration) -> Option<gst::Sample> {
        let wait = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX);
        self.sink
            .try_pull_sample(gst::ClockTime::from_mseconds(wait))
    }

    fn error(&self) -> Option<String> {
        while let Some(message) = self
            .bus
            .pop_filtered(&[gst::MessageType::Error, gst::MessageType::Eos])
        {
            match message.view() {
                gst::MessageView::Error(error) => {
                    let debug = error.debug().unwrap_or_default();
                    return Some(format!("{} ({debug})", error.error()));
                }
                gst::MessageView::Eos(_) => return Some("end of stream".to_string()),
                _ => {}
            }
        }
        None
    }

    fn eos(&self) -> Result<(), String> {
        self.src
            .end_of_stream()
            .map(|_| ())
            .map_err(|error| format!("appsrc rejected EOS: {error}"))
    }
}

impl Drop for DecoderPipeline {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

fn make_element(name: &str) -> Result<gst::Element, String> {
    let factory = gst::ElementFactory::find(name)
        .ok_or_else(|| format!("GStreamer element '{name}' is not installed"))?;
    factory
        .create()
        .build()
        .map_err(|error| format!("cannot create GStreamer element '{name}': {error}"))
}

fn ensure_gstreamer() -> Result<(), String> {
    GST.get_or_init(|| gst::init().map_err(|error| format!("cannot initialize GStreamer: {error}")))
        .clone()
}

/// Runtime check used by H.265 signaling and the encoder: at least one clean
/// hardware HEVC decoder must be present. There is no CPU fallback.
pub(crate) fn hevc_decode_hardware_available() -> bool {
    ensure_gstreamer().is_ok()
        && H265_DECODERS
            .iter()
            .any(|candidate| gst::ElementFactory::find(candidate.element).is_some())
}

fn stream_usage(local: bool, src: u32) -> String {
    if local {
        "local".to_string()
    } else {
        format!("peer-{src}")
    }
}

fn decoder_candidates(codec: &str) -> &'static [DecoderCandidate] {
    if codec == "h265" {
        &H265_DECODERS
    } else {
        &H264_DECODERS
    }
}

fn codec_name(codec: &str) -> &'static str {
    let codec = codec.trim().to_ascii_lowercase();
    if codec == "h265" || codec == "hevc" || codec.starts_with("hvc1") || codec.starts_with("hev1")
    {
        "h265"
    } else {
        "h264"
    }
}

fn codec_index(codec: &str) -> Option<usize> {
    match codec {
        "h264" => Some(0),
        "h265" => Some(1),
        _ => None,
    }
}

fn should_try_state(state: &HwState, codec: usize, index: usize) -> bool {
    if state.failed[codec][index] {
        return false;
    }
    state.chosen[codec].is_none_or(|chosen| index >= chosen)
}

fn should_try(codec: usize, index: usize) -> bool {
    HW_STATE
        .lock()
        .is_ok_and(|state| should_try_state(&state, codec, index))
}

fn mark_failed(codec: usize, index: usize) {
    if let Ok(mut state) = HW_STATE.lock() {
        state.failed[codec][index] = true;
    }
}

fn mark_chosen(codec: usize, index: usize) {
    if let Ok(mut state) = HW_STATE.lock() {
        state.chosen[codec] = Some(index);
    }
}

fn mark_software_chosen(codec: usize) {
    if let Ok(mut state) = HW_STATE.lock() {
        state.chosen[codec] = Some(MAX_DECODERS);
    }
}

fn sample_pixels(sample: &gst::Sample) -> Result<(usize, usize, Vec<u8>), String> {
    let caps = sample
        .caps()
        .ok_or_else(|| "decoded sample has no caps".to_string())?;
    let info = gst_video::VideoInfo::from_caps(caps)
        .map_err(|error| format!("cannot parse decoded caps: {error}"))?;
    if info.format() != gst_video::VideoFormat::Rgba {
        return Err(format!(
            "decoder produced {:?}, expected RGBA",
            info.format()
        ));
    }
    let width = usize::try_from(info.width()).unwrap_or(0);
    let height = usize::try_from(info.height()).unwrap_or(0);
    if width == 0 || height == 0 || width.saturating_mul(height) > MAX_FRAME_PIXELS {
        return Err(format!("decoder produced an invalid size {width}x{height}"));
    }
    let buffer = sample
        .buffer_owned()
        .ok_or_else(|| "decoded sample has no buffer".to_string())?;
    let frame = gst_video::VideoFrame::from_buffer_readable(buffer, &info)
        .map_err(|_| "cannot map decoded RGBA frame".to_string())?;
    let stride = usize::try_from(frame.plane_stride()[0]).unwrap_or(0);
    let row = width.saturating_mul(4);
    if stride < row {
        return Err(format!("decoded stride {stride} is smaller than row {row}"));
    }
    let plane = frame
        .plane_data(0)
        .map_err(|error| format!("cannot read decoded pixels: {error}"))?;
    let mut pixels = vec![0u8; row.saturating_mul(height)];
    for y in 0..height {
        let source_start = y.saturating_mul(stride);
        let target_start = y.saturating_mul(row);
        let Some(source) = plane.get(source_start..source_start.saturating_add(row)) else {
            return Err("decoded plane ended before the last row".to_string());
        };
        let Some(target) = pixels.get_mut(target_start..target_start.saturating_add(row)) else {
            return Err("decoded target buffer is too small".to_string());
        };
        target.copy_from_slice(source);
    }
    Ok((width, height, pixels))
}

fn send_frame(events: &SyncSender<Event>, ctx: &egui::Context, frame: FrameData) {
    match events.try_send(Event::Frame(frame)) {
        Ok(()) | Err(TrySendError::Full(_)) => ctx.request_repaint(),
        Err(TrySendError::Disconnected(_)) => {}
    }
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

    fn send(&mut self, width: usize, height: usize, pixels: Vec<u8>, captured_at: Instant) -> bool {
        if width == 0 || height == 0 || width.saturating_mul(height) > MAX_FRAME_PIXELS {
            return false;
        }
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
        self.emitted = self.emitted.saturating_add(1);
        self.latency_total += latency;
        self.latency_max = self.latency_max.max(latency);
        self.latency_count = self.latency_count.saturating_add(1);
    }

    fn maybe_log(
        &mut self,
        candidate: DecoderCandidate,
        source: &StreamSource,
        stream: StreamContext<'_>,
    ) {
        if !self.emitted.is_multiple_of(120) {
            return;
        }
        let divisor = u32::try_from(self.latency_count.max(1)).unwrap_or(1);
        let average = self.latency_total.checked_div(divisor).unwrap_or_default();
        crate::zcall_debug!(
            "[zcall-video] stream local={} src={}: {} decoded {} frames in {:?} (received {}, latency avg={average:?} max={:?})",
            stream.local,
            stream.src,
            candidate.kind.label(),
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

struct SoftwareDecoder {
    decoder: openh264::decoder::Decoder,
    pixels: Vec<u8>,
    needs_keyframe: bool,
}

impl SoftwareDecoder {
    fn new() -> Result<Self, String> {
        let decoder = openh264::decoder::Decoder::new()
            .map_err(|error| format!("cannot open OpenH264 decoder: {error}"))?;
        Ok(Self {
            decoder,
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

    fn decode(
        &mut self,
        data: &[u8],
        key: bool,
    ) -> Result<Option<(usize, usize, Vec<u8>)>, String> {
        let yuv = self
            .decoder
            .decode(data)
            .map_err(|error| format!("OpenH264 decode failed: {error}"))?;
        if key {
            self.needs_keyframe = false;
        }
        let Some(yuv) = yuv else {
            return Ok(None);
        };
        convert_yuv(&yuv, &mut self.pixels).map(Some)
    }

    fn flush(&mut self) -> Result<Vec<(usize, usize, Vec<u8>)>, String> {
        let Self {
            decoder, pixels, ..
        } = self;
        let frames = decoder
            .flush_remaining()
            .map_err(|error| format!("OpenH264 flush failed: {error}"))?;
        let mut output = Vec::with_capacity(frames.len());
        for frame in &frames {
            output.push(convert_yuv(frame, pixels)?);
        }
        Ok(output)
    }
}

fn convert_yuv(
    yuv: &openh264::decoder::DecodedYUV<'_>,
    pixels: &mut Vec<u8>,
) -> Result<(usize, usize, Vec<u8>), String> {
    let (width, height) = yuv.dimensions();
    if width == 0 || height == 0 || width.saturating_mul(height) > MAX_FRAME_PIXELS {
        return Err(format!(
            "OpenH264 produced an invalid size {width}x{height}"
        ));
    }
    pixels.resize(width.saturating_mul(height).saturating_mul(4), 0);
    yuv.write_rgba8(pixels);
    Ok((width, height, std::mem::take(pixels)))
}

fn run_software(source: &Arc<StreamSource>, stream: StreamContext<'_>) {
    let local = stream.local;
    let src = stream.src;
    let mut decoder = match SoftwareDecoder::new() {
        Ok(decoder) => decoder,
        Err(error) => {
            crate::zcall_log!(
                "[zcall-video] stream local={local} src={src}: software decoder failed: {error}"
            );
            return;
        }
    };
    let mut target = EmitTarget::new(stream);
    let mut stats = EmitStats::new();
    while let NextPacket::Packet(packet) = source.next(SAMPLE_WAIT) {
        if decoder.needs_keyframe() && !packet.key {
            continue;
        }
        match decoder.decode(&packet.data, packet.key) {
            Ok(Some((width, height, pixels))) => {
                let captured_at = packet.captured_at;
                let latency = captured_at.elapsed();
                if target.send(width, height, pixels, captured_at) {
                    stats.record(latency);
                    if stats.emitted == 1 {
                        crate::zcall_log!(
                            "[zcall-video] stream local={local} src={src}: first software frame {width}x{height} end-to-end {latency:?}"
                        );
                    }
                    if stats.emitted.is_multiple_of(120) {
                        log_software_stats(&mut stats, source, local, src);
                    }
                }
            }
            Ok(None) => {}
            Err(error) => {
                crate::zcall_debug!(
                    "[zcall-video] stream local={local} src={src}: software decode error: {error}"
                );
                decoder.mark_needs_keyframe();
            }
        }
    }
    if let Ok(frames) = decoder.flush() {
        for (width, height, pixels) in frames {
            target.send(width, height, pixels, Instant::now());
        }
    }
}

fn log_software_stats(stats: &mut EmitStats, source: &StreamSource, local: bool, src: u32) {
    let divisor = u32::try_from(stats.latency_count.max(1)).unwrap_or(1);
    let average = stats.latency_total.checked_div(divisor).unwrap_or_default();
    crate::zcall_debug!(
        "[zcall-video] stream local={local} src={src}: software decoded {} frames in {:?} (received {}, latency avg={average:?} max={:?})",
        stats.emitted,
        stats.progress.elapsed(),
        source.received_count(),
        stats.latency_max
    );
    stats.progress = Instant::now();
    stats.latency_total = Duration::ZERO;
    stats.latency_max = Duration::ZERO;
    stats.latency_count = 0;
}

#[cfg(test)]
mod tests {
    use super::*;
    use openh264::encoder::{Encoder, EncoderConfig};
    use openh264::formats::YUVBuffer;

    #[test]
    fn codec_strings_map_to_h264_and_h265() {
        assert_eq!(codec_name("avc1.42c01e"), "h264");
        assert_eq!(codec_name("h264"), "h264");
        assert_eq!(codec_name("hevc"), "h265");
        assert_eq!(codec_name("hvc1.1.6.L93.B0"), "h265");
        assert_eq!(codec_name("unknown"), "h264");
    }

    #[test]
    fn decoder_order_is_vulkan_nvidia_vaapi_then_openh264() {
        assert_eq!(H264_DECODERS[0].element, "vulkanh264dec");
        assert_eq!(H264_DECODERS[1].element, "nvh264dec");
        assert_eq!(H264_DECODERS[2].element, "vah264dec");
        assert_eq!(H264_DECODERS[3].element, "vaapih264dec");
    }

    #[test]
    fn h265_order_is_hardware_only() {
        assert_eq!(H265_DECODERS[0].element, "vulkanh265dec");
        assert_eq!(H265_DECODERS[1].element, "nvh265dec");
        assert_eq!(H265_DECODERS[2].element, "vah265dec");
        assert_eq!(H265_DECODERS[3].element, "vaapih265dec");
    }

    #[test]
    fn failed_decoders_are_skipped_after_the_probe() {
        let mut state = HwState::new();
        assert!(should_try_state(&state, 0, 0));
        state.failed[0][0] = true;
        assert!(!should_try_state(&state, 0, 0));
        assert!(should_try_state(&state, 0, 1));
        state.chosen[0] = Some(2);
        assert!(!should_try_state(&state, 0, 0));
        assert!(!should_try_state(&state, 0, 1));
        assert!(should_try_state(&state, 0, 2));
        state.chosen[0] = Some(MAX_DECODERS);
        assert!(!should_try_state(&state, 0, 3));
    }

    #[test]
    fn source_replays_from_the_first_access_unit() {
        let source = StreamSource::new();
        source.push(true, &[1, 2, 3]);
        source.push(false, &[4, 5]);
        let NextPacket::Packet(first) = source.next(Duration::ZERO) else {
            panic!("first packet must be queued");
        };
        assert_eq!(first.data, [1, 2, 3]);
        let NextPacket::Packet(second) = source.next(Duration::ZERO) else {
            panic!("second packet must be queued");
        };
        assert_eq!(second.data, [4, 5]);
        source.reset_hardware();
        let NextPacket::Packet(replayed) = source.next(Duration::ZERO) else {
            panic!("replayed packet must be queued");
        };
        assert_eq!(replayed.data, [1, 2, 3]);
        source.commit();
        source.close();
        assert!(matches!(
            source.next(Duration::ZERO),
            NextPacket::Packet(_) | NextPacket::Closed
        ));
    }

    #[test]
    fn software_decoder_turns_annex_b_into_rgba() {
        let mut encoder = Encoder::with_api_config(
            openh264::OpenH264API::from_source(),
            EncoderConfig::new().profile(openh264::encoder::Profile::Baseline),
        )
        .expect("open OpenH264 encoder");
        let yuv = YUVBuffer::new(16, 16);
        let bitstream = encoder.encode(&yuv).expect("encode sample");
        let mut data = Vec::new();
        bitstream.write_vec(&mut data);
        assert!(!data.is_empty(), "the encoder must produce Annex-B data");
        let mut decoder = SoftwareDecoder::new().expect("open OpenH264 decoder");
        let frame = decoder
            .decode(&data, true)
            .expect("decode sample")
            .expect("the sample must yield a picture");
        assert_eq!((frame.0, frame.1), (16, 16));
        assert_eq!(frame.2.len(), 16 * 16 * 4);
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
