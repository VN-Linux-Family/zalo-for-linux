//! Low-latency H.264/H.265 encoding for webcam and screen-share frames.
//!
//! Hardware elements are discovered at runtime in a fixed clean order:
//! Vulkan Video, NVIDIA NVENC, then VA-API. H.265 is opt-in and only offered
//! when both a hardware encoder and a hardware decoder are present. Its
//! pipeline never falls back to a CPU H.265 encoder; a failed first frame
//! downgrades the stream to the default H.264 path.
//!
//! H.264 falls back to the BSD-licensed `OpenH264` crate. The output caps are
//! always Annex-B (`stream-format=byte-stream`) and constrained baseline for
//! H.264, with B-frames and latency-reducing properties disabled when the
//! selected element exposes them.

use std::collections::VecDeque;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app as gst_app;
use openh264::encoder::{
    BitRate, Encoder, EncoderConfig as OpenH264Config, FrameRate, FrameType, IntraFramePeriod,
    Profile, UsageType,
};
use openh264::formats::{BgraSliceU8, RgbaSliceU8, YUVBuffer, YUVSource};

use crate::ui::decoder;

const FIRST_FRAME_TIMEOUT: Duration = Duration::from_millis(2500);
const MAX_FRAME_PIXELS: usize = 3840 * 2160;

static GST: OnceLock<Result<(), String>> = OnceLock::new();

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VideoCodec {
    H264,
    H265,
}

impl VideoCodec {
    #[must_use]
    pub const fn mime(self) -> &'static str {
        match self {
            Self::H264 => "video/x-h264",
            Self::H265 => "video/x-h265",
        }
    }

    #[must_use]
    pub const fn signaling_name(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::H265 => "h265",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PixelFormat {
    Rgba,
    Bgra,
    I420,
}

impl PixelFormat {
    const fn caps_name(self) -> &'static str {
        match self {
            Self::Rgba => "RGBA",
            Self::Bgra => "BGRA",
            Self::I420 => "I420",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct EncoderConfig {
    pub width: usize,
    pub height: usize,
    pub fps: u32,
    pub bitrate: u32,
    pub high_quality: bool,
    pub screen: bool,
    pub format: PixelFormat,
}

impl Default for EncoderConfig {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
            fps: 30,
            bitrate: 1_500_000,
            high_quality: false,
            screen: false,
            format: PixelFormat::Rgba,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EncodedVideoFrame {
    pub key: bool,
    pub codec: VideoCodec,
    pub data: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EncoderKind {
    Vulkan,
    Nvidia,
    Vaapi,
}

impl EncoderKind {
    const fn label(self) -> &'static str {
        match self {
            Self::Vulkan => "Vulkan Video",
            Self::Nvidia => "NVIDIA NVENC",
            Self::Vaapi => "VA-API",
        }
    }
}

#[derive(Clone, Copy)]
struct EncoderCandidate {
    kind: EncoderKind,
    element: &'static str,
    format: &'static str,
    bridges: &'static [&'static [&'static str]],
}

const VULKAN_BRIDGES: &[&[&str]] = &[&["vulkanupload"], &[]];

const H264_ENCODERS: [EncoderCandidate; 4] = [
    EncoderCandidate {
        kind: EncoderKind::Vulkan,
        element: "vulkanh264enc",
        format: "NV12",
        bridges: VULKAN_BRIDGES,
    },
    EncoderCandidate {
        kind: EncoderKind::Nvidia,
        element: "nvh264enc",
        format: "NV12",
        bridges: &[&[]],
    },
    EncoderCandidate {
        kind: EncoderKind::Vaapi,
        element: "vah264enc",
        format: "NV12",
        bridges: &[&[]],
    },
    EncoderCandidate {
        kind: EncoderKind::Vaapi,
        element: "vaapih264enc",
        format: "NV12",
        bridges: &[&[]],
    },
];

const H265_ENCODERS: [EncoderCandidate; 4] = [
    EncoderCandidate {
        kind: EncoderKind::Vulkan,
        element: "vulkanh265enc",
        format: "NV12",
        bridges: VULKAN_BRIDGES,
    },
    EncoderCandidate {
        kind: EncoderKind::Nvidia,
        element: "nvh265enc",
        format: "NV12",
        bridges: &[&[]],
    },
    EncoderCandidate {
        kind: EncoderKind::Vaapi,
        element: "vah265enc",
        format: "NV12",
        bridges: &[&[]],
    },
    EncoderCandidate {
        kind: EncoderKind::Vaapi,
        element: "vaapih265enc",
        format: "NV12",
        bridges: &[&[]],
    },
];

enum EncoderState {
    GStreamer(GstEncoder),
    OpenH264(Box<OpenH264Encoder>),
}

pub struct VideoEncoder {
    config: EncoderConfig,
    codec: VideoCodec,
    hardware: VecDeque<EncoderCandidate>,
    state: EncoderState,
    keyframe_requested: bool,
    i420: Vec<u8>,
}

impl VideoEncoder {
    pub fn new(config: EncoderConfig) -> Result<Self, String> {
        validate_config(&config)?;
        ensure_gstreamer()?;
        let mut encoder = Self {
            config,
            codec: VideoCodec::H264,
            hardware: VecDeque::new(),
            state: EncoderState::OpenH264(Box::new(OpenH264Encoder::new(config)?)),
            keyframe_requested: false,
            i420: Vec::new(),
        };
        if config.high_quality && hevc_hardware_available() {
            encoder.codec = VideoCodec::H265;
            encoder.hardware = hevc_encoder_candidates();
            crate::zcall_log!("[zcall-video] H.265 hardware encoding selected");
        } else {
            encoder.hardware = h264_encoder_candidates();
        }
        encoder.advance_hardware()?;
        Ok(encoder)
    }

    /// Encode one planar I420 frame, the native camera/screen capture format.
    pub fn encode_i420(&mut self, yuv: &YUVBuffer) -> Result<Option<EncodedVideoFrame>, String> {
        if self.config.format != PixelFormat::I420 {
            return Err("encoder input format is not I420".to_string());
        }
        let (width, height) = yuv.dimensions();
        if width != self.config.width || height != self.config.height {
            return Err(format!(
                "I420 frame is {width}x{height}, encoder expects {}x{}",
                self.config.width, self.config.height
            ));
        }
        pack_i420(yuv, &mut self.i420)?;
        let keyframe = std::mem::take(&mut self.keyframe_requested);
        loop {
            let outcome = match &mut self.state {
                EncoderState::GStreamer(pipeline) => pipeline.encode(&self.i420, keyframe),
                EncoderState::OpenH264(encoder) => {
                    return encoder.encode_yuv(yuv, keyframe, &self.config);
                }
            };
            match outcome {
                GstOutcome::Frame(frame) => return Ok(Some(frame)),
                GstOutcome::Pending => return Ok(None),
                GstOutcome::Failed(error) => {
                    crate::zcall_log!("[zcall-video] video encoder dropped: {error}");
                    self.advance_hardware()?;
                }
            }
        }
    }

    /// Encode one tightly packed RGBA or BGRA frame.
    pub fn encode(&mut self, pixels: &[u8]) -> Result<Option<EncodedVideoFrame>, String> {
        if self.config.format == PixelFormat::I420 {
            return Err("I420 frames must use encode_i420".to_string());
        }
        let expected = self
            .config
            .width
            .saturating_mul(self.config.height)
            .saturating_mul(4);
        if pixels.len() != expected {
            return Err(format!(
                "input frame has {} bytes, expected {expected}",
                pixels.len()
            ));
        }
        let keyframe = std::mem::take(&mut self.keyframe_requested);
        loop {
            let outcome = match &mut self.state {
                EncoderState::GStreamer(pipeline) => pipeline.encode(pixels, keyframe),
                EncoderState::OpenH264(encoder) => {
                    return encoder.encode(pixels, keyframe, &self.config);
                }
            };
            match outcome {
                GstOutcome::Frame(frame) => return Ok(Some(frame)),
                GstOutcome::Pending => return Ok(None),
                GstOutcome::Failed(error) => {
                    crate::zcall_log!("[zcall-video] video encoder dropped: {error}");
                    self.advance_hardware()?;
                }
            }
        }
    }

    #[must_use]
    pub const fn codec(&self) -> VideoCodec {
        self.codec
    }

    #[must_use]
    pub const fn is_hardware(&self) -> bool {
        matches!(self.state, EncoderState::GStreamer(_))
    }

    pub fn request_keyframe(&mut self) {
        self.keyframe_requested = true;
    }

    fn advance_hardware(&mut self) -> Result<(), String> {
        let usage = if self.config.screen {
            "screen"
        } else {
            "camera"
        };
        if self.codec == VideoCodec::H265 {
            self.codec = VideoCodec::H264;
            self.hardware = h264_encoder_candidates();
            crate::zcall_log!("[zcall-video] H.265 unavailable, using the H.264 default");
        }
        while let Some(candidate) = self.hardware.pop_front() {
            match GstEncoder::new(candidate, self.codec, &self.config) {
                Ok(pipeline) => {
                    crate::zcall_log!(
                        "[zcall-video] {} ({}) encoding {}",
                        candidate.kind.label(),
                        candidate.element,
                        self.codec.signaling_name()
                    );
                    super::logging::set_encoder_backend(
                        usage,
                        self.codec.signaling_name(),
                        candidate.kind.label(),
                        Some(candidate.element),
                        true,
                    );
                    self.state = EncoderState::GStreamer(pipeline);
                    return Ok(());
                }
                Err(error) => {
                    crate::zcall_debug!(
                        "[zcall-video] {} ({}) encoder unavailable: {error}",
                        candidate.kind.label(),
                        candidate.element
                    );
                }
            }
        }
        let encoder = OpenH264Encoder::new(self.config)
            .map_err(|error| format!("OpenH264 encoder failed: {error}"))?;
        self.codec = VideoCodec::H264;
        crate::zcall_log!("[zcall-video] using the OpenH264 software encoder");
        super::logging::set_encoder_backend(usage, "h264", "OpenH264", None, false);
        self.state = EncoderState::OpenH264(Box::new(encoder));
        Ok(())
    }
}

fn validate_config(config: &EncoderConfig) -> Result<(), String> {
    if config.width < 2 || config.height < 2 {
        return Err(format!(
            "video size {}x{} is too small",
            config.width, config.height
        ));
    }
    if config.width.saturating_mul(config.height) > MAX_FRAME_PIXELS {
        return Err(format!(
            "video size {}x{} exceeds the 4K limit",
            config.width, config.height
        ));
    }
    if !config.width.is_multiple_of(2) || !config.height.is_multiple_of(2) {
        return Err(format!(
            "video size {}x{} must have even dimensions",
            config.width, config.height
        ));
    }
    if config.fps == 0 {
        return Err("video frame rate must be greater than zero".to_string());
    }
    Ok(())
}

/// True when the user opted in and both a clean hardware encoder and decoder
/// exist. Signaling must gate H.265 advertising on this check.
#[must_use]
pub fn hevc_signaling_enabled(high_quality: bool) -> bool {
    high_quality && hevc_hardware_available()
}

#[must_use]
pub fn hevc_hardware_available() -> bool {
    ensure_gstreamer().is_ok()
        && !hevc_encoder_candidates().is_empty()
        && decoder::hevc_decode_hardware_available()
}

fn h264_encoder_candidates() -> VecDeque<EncoderCandidate> {
    available_candidates(&H264_ENCODERS)
}

fn hevc_encoder_candidates() -> VecDeque<EncoderCandidate> {
    available_candidates(&H265_ENCODERS)
        .into_iter()
        .take(1)
        .collect::<VecDeque<_>>()
}

fn available_candidates(candidates: &[EncoderCandidate]) -> VecDeque<EncoderCandidate> {
    candidates
        .iter()
        .copied()
        .filter(|candidate| {
            gst::ElementFactory::find(candidate.element).is_some()
                && candidate.bridges.iter().any(|chain| {
                    chain
                        .iter()
                        .all(|name| gst::ElementFactory::find(name).is_some())
                })
        })
        .collect()
}

fn encoder_bridge(candidate: EncoderCandidate) -> Option<Vec<&'static str>> {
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

fn ensure_gstreamer() -> Result<(), String> {
    GST.get_or_init(|| gst::init().map_err(|error| format!("cannot initialize GStreamer: {error}")))
        .clone()
}

enum GstOutcome {
    Frame(EncodedVideoFrame),
    Pending,
    Failed(String),
}

struct GstEncoder {
    pipeline: gst::Pipeline,
    src: gst_app::AppSrc,
    sink: gst_app::AppSink,
    bus: gst::Bus,
    codec: VideoCodec,
    fps: u32,
    frame_index: u64,
    first_frame: bool,
    deadline: Instant,
    started: Instant,
    frames: u64,
}

impl GstEncoder {
    fn new(
        candidate: EncoderCandidate,
        codec: VideoCodec,
        config: &EncoderConfig,
    ) -> Result<Self, String> {
        let (pipeline, src, sink, bus) = build_gst_pipeline(candidate, codec, config)?;
        Ok(Self {
            pipeline,
            src,
            sink,
            bus,
            codec,
            fps: config.fps.max(1),
            frame_index: 0,
            first_frame: true,
            deadline: Instant::now() + FIRST_FRAME_TIMEOUT,
            started: Instant::now(),
            frames: 0,
        })
    }

    fn encode(&mut self, pixels: &[u8], _keyframe: bool) -> GstOutcome {
        let Some(buffer) = self.buffer(pixels) else {
            return GstOutcome::Failed("cannot allocate an input buffer".to_string());
        };
        if let Err(error) = self.src.push_buffer(buffer) {
            return GstOutcome::Failed(format!("appsrc rejected the frame: {error}"));
        }
        self.frame_index = self.frame_index.saturating_add(1);
        if let Some(sample) = self.sink.try_pull_sample(gst::ClockTime::ZERO) {
            match encoded_pixels(&sample) {
                Ok((key, data)) => {
                    if data.is_empty() {
                        return GstOutcome::Failed("encoder produced an empty frame".to_string());
                    }
                    if self.first_frame {
                        self.first_frame = false;
                        crate::zcall_log!(
                            "[zcall-video] {} first frame encoded after {:?}",
                            self.codec.signaling_name(),
                            self.started.elapsed()
                        );
                    }
                    self.frames = self.frames.saturating_add(1);
                    return GstOutcome::Frame(EncodedVideoFrame {
                        key,
                        codec: self.codec,
                        data,
                    });
                }
                Err(error) => {
                    return GstOutcome::Failed(format!("unusable encoded sample: {error}"));
                }
            }
        }
        if let Some(error) = self.error() {
            return GstOutcome::Failed(error);
        }
        if self.first_frame && Instant::now() >= self.deadline {
            return GstOutcome::Failed(format!("no encoded frame within {FIRST_FRAME_TIMEOUT:?}"));
        }
        GstOutcome::Pending
    }

    fn buffer(&self, pixels: &[u8]) -> Option<gst::Buffer> {
        let mut buffer = gst::Buffer::with_size(pixels.len()).ok()?;
        let interval = 1_000_000_000u64
            .checked_div(u64::from(self.fps))
            .unwrap_or(0);
        let pts = self.frame_index.saturating_mul(interval);
        {
            let buffer = buffer.get_mut()?;
            buffer.set_pts(gst::ClockTime::from_nseconds(pts));
            buffer.set_duration(gst::ClockTime::from_nseconds(interval));
            buffer.copy_from_slice(0, pixels).ok()?;
        }
        Some(buffer)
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
}

fn build_gst_pipeline(
    candidate: EncoderCandidate,
    codec: VideoCodec,
    config: &EncoderConfig,
) -> Result<(gst::Pipeline, gst_app::AppSrc, gst_app::AppSink, gst::Bus), String> {
    let bridge = encoder_bridge(candidate)
        .ok_or_else(|| format!("no usable bridge for {}", candidate.element))?;
    let (parser_name, output_caps) = encoder_caps(codec);
    let pipeline = gst::Pipeline::new();
    let src = gst_app::AppSrc::builder()
        .is_live(true)
        .format(gst::Format::Time)
        .stream_type(gst_app::AppStreamType::Stream)
        .max_bytes(encoder_queue_bytes(config))
        .block(false)
        .do_timestamp(false)
        .build();
    // The builder gate for max-buffers needs GStreamer 1.20; setting the
    // property keeps the crate baseline at 1.20 while bounding the queue.
    src.set_property("max-buffers", 2u64);
    src.set_caps(Some(&encoder_input_caps(config)));
    let convert = make_element("videoconvert")?;
    let raw_filter = make_element("capsfilter")?;
    let raw_caps = gst::Caps::builder("video/x-raw")
        .field("format", candidate.format)
        .build();
    raw_filter.set_property("caps", &raw_caps);
    let encoder = make_element(candidate.element)?;
    set_bool_if_present(&encoder, "zerolatency", true);
    set_u32_if_present(&encoder, "b-frames", 0);
    set_u32_if_present(&encoder, "bframes", 0);
    set_i32_if_present(&encoder, "bframes", 0);
    set_u32_if_present(&encoder, "ref-frames", 1);
    set_u32_if_present(&encoder, "target-usage", 7);
    set_u32_if_present(&encoder, "key-int-max", config.fps.saturating_mul(2));
    set_u32_if_present(&encoder, "gop-size", config.fps.saturating_mul(2));
    let parser = make_element(parser_name)?;
    if parser.find_property("config-interval").is_some() {
        parser.set_property("config-interval", -1i32);
    }
    let output_filter = make_element("capsfilter")?;
    output_filter.set_property("caps", &output_caps);
    let sink = gst_app::AppSink::builder()
        .max_buffers(1)
        .drop(true)
        .sync(false)
        .async_(false)
        .build();
    let mut elements = Vec::with_capacity(bridge.len() + 7);
    elements.push(src.clone().upcast::<gst::Element>());
    elements.push(convert);
    elements.push(raw_filter);
    for name in &bridge {
        elements.push(make_element(name)?);
    }
    elements.push(encoder);
    elements.push(parser);
    elements.push(output_filter);
    elements.push(sink.clone().upcast::<gst::Element>());
    pipeline
        .add_many(elements.iter())
        .map_err(|error| format!("cannot assemble encoder pipeline: {error}"))?;
    gst::Element::link_many(elements.iter())
        .map_err(|error| format!("cannot link encoder pipeline: {error}"))?;
    let bus = pipeline
        .bus()
        .ok_or_else(|| "encoder pipeline has no bus".to_string())?;
    pipeline
        .set_state(gst::State::Playing)
        .map_err(|error| format!("cannot start encoder pipeline: {error}"))?;
    crate::zcall_debug!(
        "[zcall-video] {} bridge {bridge:?} candidate caps {}",
        candidate.element,
        candidate.format
    );
    Ok((pipeline, src, sink, bus))
}

fn encoder_caps(codec: VideoCodec) -> (&'static str, gst::Caps) {
    match codec {
        VideoCodec::H264 => (
            "h264parse",
            gst::Caps::builder("video/x-h264")
                .field("profile", "constrained-baseline")
                .field("stream-format", "byte-stream")
                .build(),
        ),
        VideoCodec::H265 => (
            "h265parse",
            gst::Caps::builder("video/x-h265")
                .field("stream-format", "byte-stream")
                .build(),
        ),
    }
}

fn encoder_input_caps(config: &EncoderConfig) -> gst::Caps {
    gst::Caps::builder("video/x-raw")
        .field("format", config.format.caps_name())
        .field("width", i32::try_from(config.width).unwrap_or(i32::MAX))
        .field("height", i32::try_from(config.height).unwrap_or(i32::MAX))
        .field(
            "framerate",
            gst::Fraction::new(i32::try_from(config.fps).unwrap_or(1), 1),
        )
        .build()
}

impl Drop for GstEncoder {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

fn encoded_pixels(sample: &gst::Sample) -> Result<(bool, Vec<u8>), String> {
    let buffer = sample
        .buffer()
        .ok_or_else(|| "encoded sample has no buffer".to_string())?;
    let map = buffer
        .map_readable()
        .map_err(|error| format!("cannot read encoded sample: {error}"))?;
    let key = !buffer.flags().contains(gst::BufferFlags::DELTA_UNIT);
    Ok((key, map.as_slice().to_vec()))
}

fn make_element(name: &str) -> Result<gst::Element, String> {
    let factory = gst::ElementFactory::find(name)
        .ok_or_else(|| format!("GStreamer element '{name}' is not installed"))?;
    factory
        .create()
        .build()
        .map_err(|error| format!("cannot create GStreamer element '{name}': {error}"))
}

fn encoder_queue_bytes(config: &EncoderConfig) -> u64 {
    let pixels = u64::try_from(config.width.saturating_mul(config.height)).unwrap_or(u64::MAX / 4);
    let frame_bytes = if config.format == PixelFormat::I420 {
        pixels.saturating_mul(3) / 2
    } else {
        pixels.saturating_mul(4)
    };
    frame_bytes.saturating_mul(2).max(512 * 1024)
}

fn set_u32_if_present(element: &gst::Element, name: &str, value: u32) {
    if element
        .find_property(name)
        .is_some_and(|property| property.value_type() == gst::glib::Type::U32)
    {
        element.set_property(name, value);
    }
}

fn set_bool_if_present(element: &gst::Element, name: &str, value: bool) {
    if element
        .find_property(name)
        .is_some_and(|property| property.value_type() == gst::glib::Type::BOOL)
    {
        element.set_property(name, value);
    }
}

fn set_i32_if_present(element: &gst::Element, name: &str, value: i32) {
    if element
        .find_property(name)
        .is_some_and(|property| property.value_type() == gst::glib::Type::I32)
    {
        element.set_property(name, value);
    }
}

struct OpenH264Encoder {
    encoder: Encoder,
    yuv: YUVBuffer,
    pixels: Vec<u8>,
    config: OpenH264Config,
}

impl OpenH264Encoder {
    fn new(config: EncoderConfig) -> Result<Self, String> {
        let settings = openh264_config(&config);
        let encoder = Encoder::with_api_config(openh264::OpenH264API::from_source(), settings)
            .map_err(|error| format!("cannot open OpenH264 encoder: {error}"))?;
        Ok(Self {
            encoder,
            yuv: YUVBuffer::new(config.width, config.height),
            pixels: Vec::with_capacity(
                config.width.saturating_mul(config.height).saturating_mul(4),
            ),
            config: settings,
        })
    }

    fn encode(
        &mut self,
        pixels: &[u8],
        keyframe: bool,
        config: &EncoderConfig,
    ) -> Result<Option<EncodedVideoFrame>, String> {
        self.reset_if_keyframe(keyframe)?;
        match config.format {
            PixelFormat::Rgba => self
                .yuv
                .read_rgba8(RgbaSliceU8::new(pixels, (config.width, config.height))),
            PixelFormat::Bgra => self
                .yuv
                .read_bgra8(BgraSliceU8::new(pixels, (config.width, config.height))),
            PixelFormat::I420 => return Err("I420 frames must use encode_yuv".to_string()),
        }
        let bitstream = self
            .encoder
            .encode(&self.yuv)
            .map_err(|error| format!("OpenH264 encode failed: {error}"))?;
        Ok(finish_bitstream(&bitstream, &mut self.pixels))
    }

    fn encode_yuv(
        &mut self,
        yuv: &YUVBuffer,
        keyframe: bool,
        _config: &EncoderConfig,
    ) -> Result<Option<EncodedVideoFrame>, String> {
        self.reset_if_keyframe(keyframe)?;
        let bitstream = self
            .encoder
            .encode(yuv)
            .map_err(|error| format!("OpenH264 encode failed: {error}"))?;
        Ok(finish_bitstream(&bitstream, &mut self.pixels))
    }

    fn reset_if_keyframe(&mut self, keyframe: bool) -> Result<(), String> {
        if keyframe {
            self.encoder =
                Encoder::with_api_config(openh264::OpenH264API::from_source(), self.config)
                    .map_err(|error| format!("cannot reset OpenH264 encoder: {error}"))?;
        }
        Ok(())
    }
}

fn finish_bitstream(
    bitstream: &openh264::encoder::EncodedBitStream<'_>,
    pixels: &mut Vec<u8>,
) -> Option<EncodedVideoFrame> {
    let key = matches!(
        bitstream.frame_type(),
        FrameType::IDR | FrameType::I | FrameType::IPMixed
    );
    pixels.clear();
    bitstream.write_vec(pixels);
    if pixels.is_empty() {
        return None;
    }
    Some(EncodedVideoFrame {
        key,
        codec: VideoCodec::H264,
        data: std::mem::take(pixels),
    })
}

fn pack_i420(yuv: &YUVBuffer, output: &mut Vec<u8>) -> Result<(), String> {
    let (width, height) = yuv.dimensions();
    if width == 0
        || height == 0
        || !width.is_multiple_of(2)
        || !height.is_multiple_of(2)
        || width.saturating_mul(height) > MAX_FRAME_PIXELS
    {
        return Err(format!("invalid I420 size {width}x{height}"));
    }
    let luma = width.saturating_mul(height);
    let chroma = luma / 4;
    output.resize(luma.saturating_add(chroma.saturating_mul(2)), 0);
    let (sy, su, sv) = yuv.strides();
    let (y, u, v) = (yuv.y(), yuv.u(), yuv.v());
    for row in 0..height {
        let source = row
            .saturating_mul(sy)
            .checked_add(width)
            .ok_or_else(|| "I420 luma overflow".to_string())?;
        let target = row
            .checked_mul(width)
            .ok_or_else(|| "I420 luma overflow".to_string())?;
        let Some(source_row) = y.get(row.saturating_mul(sy)..source) else {
            return Err("I420 luma plane ended early".to_string());
        };
        let Some(target_row) = output.get_mut(target..target.saturating_add(width)) else {
            return Err("I420 luma target overflow".to_string());
        };
        target_row.copy_from_slice(source_row);
    }
    let half_width = width / 2;
    let half_height = height / 2;
    let u_offset = luma;
    let v_offset = luma.saturating_add(chroma);
    for row in 0..half_height {
        let target = row
            .checked_mul(half_width)
            .ok_or_else(|| "I420 chroma overflow".to_string())?;
        let source_u = row
            .saturating_mul(su)
            .checked_add(half_width)
            .ok_or_else(|| "I420 chroma overflow".to_string())?;
        let source_v = row
            .saturating_mul(sv)
            .checked_add(half_width)
            .ok_or_else(|| "I420 chroma overflow".to_string())?;
        let Some(u_row) = u.get(row.saturating_mul(su)..source_u) else {
            return Err("I420 U plane ended early".to_string());
        };
        let Some(v_row) = v.get(row.saturating_mul(sv)..source_v) else {
            return Err("I420 V plane ended early".to_string());
        };
        let u_start = u_offset.saturating_add(target);
        let v_start = v_offset.saturating_add(target);
        {
            let Some(target_u) = output.get_mut(u_start..u_start.saturating_add(half_width)) else {
                return Err("I420 U target overflow".to_string());
            };
            target_u.copy_from_slice(u_row);
        }
        {
            let Some(target_v) = output.get_mut(v_start..v_start.saturating_add(half_width)) else {
                return Err("I420 V target overflow".to_string());
            };
            target_v.copy_from_slice(v_row);
        }
    }
    Ok(())
}

fn openh264_config(config: &EncoderConfig) -> OpenH264Config {
    let fps = config.fps.max(1);
    let base = OpenH264Config::new()
        .bitrate(BitRate::from_bps(config.bitrate.max(1)))
        .max_frame_rate(FrameRate::from_hz(f32_of(fps)))
        .profile(Profile::Baseline)
        .usage_type(if config.screen {
            UsageType::ScreenContentRealTime
        } else {
            UsageType::CameraVideoRealTime
        })
        .intra_frame_period(IntraFramePeriod::from_num_frames(fps.saturating_mul(2)))
        .skip_frames(config.screen)
        .scene_change_detect(true);
    if config.screen {
        base.adaptive_quantization(false)
            .background_detection(false)
    } else {
        base
    }
}

fn f32_of(value: u32) -> f32 {
    f32::from(u16::try_from(value).unwrap_or(u16::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoder_order_is_vulkan_nvidia_vaapi_then_openh264() {
        assert_eq!(H264_ENCODERS[0].element, "vulkanh264enc");
        assert_eq!(H264_ENCODERS[1].element, "nvh264enc");
        assert_eq!(H264_ENCODERS[2].element, "vah264enc");
        assert_eq!(H264_ENCODERS[3].element, "vaapih264enc");
    }

    #[test]
    fn h265_is_opt_in_and_hardware_only() {
        assert!(!hevc_signaling_enabled(false));
        assert_eq!(H265_ENCODERS[0].element, "vulkanh265enc");
        assert_eq!(H265_ENCODERS[1].element, "nvh265enc");
        assert_eq!(H265_ENCODERS[2].element, "vah265enc");
        assert_eq!(H265_ENCODERS[3].element, "vaapih265enc");
    }

    #[test]
    fn openh264_fallback_produces_annex_b() {
        let config = EncoderConfig {
            width: 32,
            height: 32,
            fps: 30,
            bitrate: 200_000,
            high_quality: false,
            screen: false,
            format: PixelFormat::Rgba,
        };
        let mut encoder = OpenH264Encoder::new(config).expect("open OpenH264 encoder");
        let frame = vec![32u8; 32 * 32 * 4];
        let encoded = encoder
            .encode(&frame, true, &config)
            .expect("encode one frame")
            .expect("one encoded frame");
        assert_eq!(encoded.codec, VideoCodec::H264);
        assert!(encoded.key, "the first frame must be a keyframe");
        assert!(
            encoded.data.starts_with(&[0, 0, 0, 1]),
            "OpenH264 output must be Annex-B"
        );
    }

    #[test]
    fn invalid_dimensions_are_rejected() {
        let config = EncoderConfig {
            width: 15,
            height: 32,
            ..EncoderConfig::default()
        };
        assert!(validate_config(&config).is_err());
    }
}
