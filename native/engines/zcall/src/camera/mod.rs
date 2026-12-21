//! Camera capture backend selection, shared frame conversion, and video encoding.
//!
//! Frames enter as YUYV, are converted to I420 and encoded before crossing the
//! Rust media/UI boundary. Encoding prefers clean `GStreamer` hardware elements
//! and falls back to the BSD `OpenH264` crate. JavaScript receives encoded
//! H.264 only for the local preview; network transmission stays entirely
//! inside the Rust engine.

mod pipewire;
mod portal;
pub(crate) mod v4l2;
#[cfg(test)]
use openh264::encoder::{
    BitRate, Encoder, EncoderConfig, FrameRate, FrameType, Profile, UsageType,
};
use openh264::formats::YUVBuffer;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use crate::ui::encoder::{EncoderConfig as VideoEncoderConfig, VideoEncoder};

pub struct EncodedCameraFrame {
    pub data: Vec<u8>,
    pub key: bool,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Default)]
pub struct CameraStats {
    pub captured_frames: u64,
    pub encoded_frames: u64,
    pub dropped_frames: u64,
    pub last_error: Option<String>,
}

#[derive(Clone, Default)]
pub(crate) struct CameraDiagnostics {
    captured: Arc<AtomicU64>,
    encoded: Arc<AtomicU64>,
    dropped: Arc<AtomicU64>,
    first_keyframe: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
}

impl CameraDiagnostics {
    pub(crate) fn note_captured(&self) {
        self.captured.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn note_encoded(&self) {
        self.encoded.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn note_dropped(&self) {
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn note_keyframe(&self) -> bool {
        !self.first_keyframe.swap(true, Ordering::Relaxed)
    }

    pub(crate) fn note_error(&self, error: &str) {
        if let Ok(mut slot) = self.last_error.lock() {
            *slot = Some(error.to_owned());
        }
    }

    pub(crate) fn snapshot(&self) -> CameraStats {
        CameraStats {
            captured_frames: self.captured.load(Ordering::Relaxed),
            encoded_frames: self.encoded.load(Ordering::Relaxed),
            dropped_frames: self.dropped.load(Ordering::Relaxed),
            last_error: self.last_error.lock().ok().and_then(|error| error.clone()),
        }
    }
}

pub struct CameraCapture {
    backend: &'static str,
    stop: Arc<AtomicBool>,
    force_keyframe: Arc<AtomicBool>,
    frames: Receiver<EncodedCameraFrame>,
    finished: Arc<AtomicBool>,
    diagnostics: CameraDiagnostics,
    worker: Mutex<Option<JoinHandle<()>>>,
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy)]
pub(super) struct CameraFrameContext {
    config: VideoEncoderConfig,
    actual_width: usize,
    actual_height: usize,
    stride: usize,
    frame_width: u32,
    frame_height: u32,
}

#[cfg(target_os = "linux")]
pub(super) fn encode_camera_frame(
    data: &[u8],
    encoder: &mut Option<VideoEncoder>,
    force_keyframe: &AtomicBool,
    context: &CameraFrameContext,
    diagnostics: &CameraDiagnostics,
    tx: &std::sync::mpsc::SyncSender<EncodedCameraFrame>,
) -> bool {
    if take_keyframe_request(force_keyframe) {
        *encoder = None;
    }
    if !ensure_camera_encoder(encoder, context, diagnostics, data.len()) {
        return true;
    }
    let Some(yuv) = yuyv_to_i420(
        data,
        context.actual_width,
        context.actual_height,
        context.stride,
    ) else {
        crate::zcall_log!(
            "[zcall-camera] Dropped malformed YUYV frame: {} bytes, stride={}, {}x{}",
            data.len(),
            context.stride,
            context.actual_width,
            context.actual_height
        );
        diagnostics.note_dropped();
        return true;
    };
    let encoded = encoder.as_mut().map(|encoder| encoder.encode_i420(&yuv));
    match encoded {
        Some(Ok(Some(frame))) => {
            diagnostics.note_encoded();
            if frame.key {
                log_camera_keyframe(
                    diagnostics,
                    &frame.data,
                    context.frame_width,
                    context.frame_height,
                );
            }
            let output = EncodedCameraFrame {
                data: frame.data,
                key: frame.key,
                width: context.frame_width,
                height: context.frame_height,
            };
            match tx.try_send(output) {
                Ok(()) => true,
                Err(TrySendError::Full(_)) => {
                    diagnostics.note_dropped();
                    crate::zcall_debug!(
                        "[zcall-camera] preview frame dropped: camera-to-engine queue is full"
                    );
                    true
                }
                Err(TrySendError::Disconnected(_)) => {
                    diagnostics.note_dropped();
                    crate::zcall_debug!(
                        "[zcall-camera] preview frame dropped: engine receiver is closed"
                    );
                    false
                }
            }
        }
        Some(Ok(None)) | None => {
            crate::zcall_trace!("[zcall-camera] encoder skipped a frame");
            true
        }
        Some(Err(error)) => {
            crate::zcall_log!("[zcall-camera] video encode: {error}");
            diagnostics.note_error(&format!("encode: {error}"));
            diagnostics.note_dropped();
            *encoder = None;
            true
        }
    }
}

fn ensure_camera_encoder(
    encoder: &mut Option<VideoEncoder>,
    context: &CameraFrameContext,
    diagnostics: &CameraDiagnostics,
    input_bytes: usize,
) -> bool {
    let first_input = encoder.is_none();
    if encoder.is_none() {
        *encoder = match VideoEncoder::new(context.config) {
            Ok(encoder) => {
                crate::zcall_log!(
                    "[zcall-camera] encoder ready: active_encoder={} codec={} input={}x{}@{}fps output={}x{} bitrate={}bps",
                    if encoder.is_hardware() {
                        "GStreamer hardware"
                    } else {
                        "OpenH264"
                    },
                    match encoder.codec() {
                        crate::ui::encoder::VideoCodec::H264 => "H.264",
                        crate::ui::encoder::VideoCodec::H265 => "H.265",
                    },
                    context.actual_width,
                    context.actual_height,
                    context.config.fps,
                    context.frame_width,
                    context.frame_height,
                    context.config.bitrate
                );
                Some(encoder)
            }
            Err(error) => {
                crate::zcall_log!("[zcall-camera] video encoder init failed: {error}");
                diagnostics.note_error(&format!("encoder init: {error}"));
                return false;
            }
        };
    }
    if first_input {
        crate::zcall_debug!(
            "[zcall-camera] first frame to encoder: input={input_bytes} bytes, stride={}, {}x{}",
            context.stride,
            context.actual_width,
            context.actual_height
        );
    }
    true
}

fn log_camera_keyframe(diagnostics: &CameraDiagnostics, data: &[u8], width: u32, height: u32) {
    let (sps, pps, idr) = annex_b_nal_bytes(data);
    let message = format_args!(
        "[zcall-camera] keyframe IDR: total={} bytes, sps={sps} bytes, pps={pps} bytes, idr={idr} bytes, {width}x{height}",
        data.len()
    );
    if diagnostics.note_keyframe() {
        crate::zcall_log!("{message}");
    } else {
        crate::zcall_debug!("{message}");
    }
}

fn annex_b_nal_bytes(data: &[u8]) -> (usize, usize, usize) {
    let mut sps = 0usize;
    let mut pps = 0usize;
    let mut idr = 0usize;
    let mut offset = 0usize;
    let mut nal_start = None;
    while offset + 2 < data.len() {
        let prefix = if data[offset..].starts_with(&[0, 0, 0, 1]) {
            4
        } else if data[offset..].starts_with(&[0, 0, 1]) {
            3
        } else {
            offset += 1;
            continue;
        };
        if let Some(start) = nal_start {
            let mut end = offset;
            while end > start && data[end - 1] == 0 {
                end -= 1;
            }
            let size = end.saturating_sub(start);
            match data[start] & 0x1f {
                7 => sps = sps.saturating_add(size),
                8 => pps = pps.saturating_add(size),
                5 => idr = idr.saturating_add(size),
                _ => {}
            }
        }
        nal_start = Some(offset + prefix);
        offset += prefix;
    }
    if let Some(start) = nal_start {
        let mut end = data.len();
        while end > start && data[end - 1] == 0 {
            end -= 1;
        }
        let size = end.saturating_sub(start);
        match data[start] & 0x1f {
            7 => sps = sps.saturating_add(size),
            8 => pps = pps.saturating_add(size),
            5 => idr = idr.saturating_add(size),
            _ => {}
        }
    }
    (sps, pps, idr)
}

fn select_camera_backend<T>(
    backend: crate::devices::CameraBackend,
    v4l2: impl FnOnce() -> Result<T, String>,
    pipewire: impl FnOnce() -> Result<T, String>,
    portal: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    use crate::devices::CameraBackend;
    match backend {
        CameraBackend::V4l2 => v4l2(),
        CameraBackend::PipeWire => pipewire(),
        CameraBackend::Portal => portal(),
        CameraBackend::Auto => v4l2()
            .map_err(|error| {
                crate::zcall_debug!("[zcall-camera] auto backend V4L2 failed: {error}");
                error
            })
            .or_else(|v4l2_error| {
                pipewire()
                    .map_err(|error| {
                        crate::zcall_debug!(
                            "[zcall-camera] auto backend PipeWire failed: {error}"
                        );
                        error
                    })
                    .or_else(|pipewire_error| {
                        portal().map_err(|portal_error| {
                            format!("camera auto-select failed (V4L2: {v4l2_error}; PipeWire: {pipewire_error}; portal: {portal_error})")
                        })
                    })
            }),
    }
}

impl CameraCapture {
    /// Select the configured camera backend. `auto` tries V4L2, native `PipeWire`,
    /// then the XDG Camera portal in that order.
    pub fn start_selected(
        device_path: Option<&str>,
        width: u32,
        height: u32,
        fps: u32,
        bitrate: u32,
    ) -> Result<Self, String> {
        let backend = crate::devices::load_prefs().camera_backend;
        crate::zcall_log!(
            "[zcall-camera] starting capture: backend={backend:?}, device={device_path:?}, requested={}x{}@{}fps, bitrate={}bps",
            width,
            height,
            fps,
            bitrate
        );
        let result = select_camera_backend(
            backend,
            || Self::start(device_path, width, height, fps, bitrate),
            || Self::start_pipewire_direct_selected(device_path, width, height, fps, bitrate),
            || Self::start_pipewire_portal(width, height, fps, bitrate),
        );
        match &result {
            Ok(capture) => crate::zcall_log!(
                "[zcall-camera] capture backend active: preference={backend:?}, actual={}, device={device_path:?}, {}x{}@{}fps",
                capture.backend_name(),
                width,
                height,
                fps
            ),
            Err(error) => crate::zcall_log!(
                "[zcall-camera] capture backend failed (preference={backend:?}): {error}"
            ),
        }
        result
    }

    pub fn start(
        device_path: Option<&str>,
        width: u32,
        height: u32,
        fps: u32,
        bitrate: u32,
    ) -> Result<Self, String> {
        v4l2::start_v4l2(device_path, width, height, fps, bitrate)
    }

    #[must_use]
    pub const fn backend_name(&self) -> &'static str {
        self.backend
    }

    #[must_use]
    pub fn stats(&self) -> CameraStats {
        self.diagnostics.snapshot()
    }

    pub fn try_recv(&self) -> Option<EncodedCameraFrame> {
        self.frames.try_recv().ok()
    }

    /// True once the capture worker stopped (device unplugged, busy, or the
    /// portal stream ended). The engine restarts capture with a short backoff.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Acquire)
    }

    /// Force the next captured frame through a fresh encoder, producing SPS/PPS
    /// and an IDR frame for a remote decoder that requested recovery.
    pub fn request_keyframe(&self) {
        crate::zcall_debug!("[zcall-camera] keyframe requested");
        self.force_keyframe.store(true, Ordering::Release);
    }

    pub fn stop(&self) {
        crate::zcall_log!("[zcall-camera] capture stop requested");
        self.stop.store(true, Ordering::Release);
        if let Ok(mut worker) = self.worker.lock() {
            if let Some(worker) = worker.take() {
                let _ = std::thread::Builder::new()
                    .name("zcall-camera-reaper".into())
                    .spawn(move || {
                        let _ = worker.join();
                    });
            }
        }
    }
}

impl Drop for CameraCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Reorder packed UYVY 4:2:2 into the V4L2 YUYV byte order.
fn uyvy_to_yuyv(input: &[u8], width: usize, height: usize, stride: usize) -> Option<Vec<u8>> {
    if width < 2
        || height == 0
        || !width.is_multiple_of(2)
        || stride < width.checked_mul(2)?
        || input.len() < stride.checked_mul(height)?
    {
        return None;
    }
    let mut output = vec![0; width.checked_mul(height)?.checked_mul(2)?];
    for row in 0..height {
        let src = row * stride;
        let dst = row * width * 2;
        for x in (0..width).step_by(2) {
            let s = src + x * 2;
            let d = dst + x * 2;
            output[d] = input[s + 1];
            output[d + 1] = input[s];
            output[d + 2] = input[s + 3];
            output[d + 3] = input[s + 2];
        }
    }
    Some(output)
}

/// Convert packed BGRA pixels to YUYV 4:2:2 for the existing camera encoder path.
fn bgra_to_yuyv(input: &[u8], width: usize, height: usize, stride: usize) -> Option<Vec<u8>> {
    if width < 2
        || height == 0
        || !width.is_multiple_of(2)
        || stride < width.checked_mul(4)?
        || input.len() < stride.checked_mul(height)?
    {
        return None;
    }
    let mut output = vec![0; width.checked_mul(height)?.checked_mul(2)?];
    let to_y = |r: i32, g: i32, b: i32| ((66 * r + 129 * g + 25 * b + 128) >> 8) + 16;
    let to_u = |r: i32, g: i32, b: i32| ((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128;
    let to_v = |r: i32, g: i32, b: i32| ((112 * r - 94 * g - 18 * b + 128) >> 8) + 128;
    let clamp = |value: i32| value.clamp(0, 255) as u8;
    for y in 0..height {
        for x in (0..width).step_by(2) {
            let p0 = y * stride + x * 4;
            let p1 = p0 + 4;
            let (b0, g0, r0) = (
                i32::from(input[p0]),
                i32::from(input[p0 + 1]),
                i32::from(input[p0 + 2]),
            );
            let (b1, g1, r1) = (
                i32::from(input[p1]),
                i32::from(input[p1 + 1]),
                i32::from(input[p1 + 2]),
            );
            let out = (y * width + x) * 2;
            output[out] = clamp(to_y(r0, g0, b0));
            output[out + 1] = clamp(i32::midpoint(to_u(r0, g0, b0), to_u(r1, g1, b1)));
            output[out + 2] = clamp(to_y(r1, g1, b1));
            output[out + 3] = clamp(i32::midpoint(to_v(r0, g0, b0), to_v(r1, g1, b1)));
        }
    }
    Some(output)
}

/// Convert packed YUYV 4:2:2 into planar I420 4:2:0, averaging chroma across
/// each adjacent pair of rows. stride is the V4L2 bytes-per-line value.
pub(super) fn yuyv_to_i420(
    input: &[u8],
    width: usize,
    height: usize,
    stride: usize,
) -> Option<YUVBuffer> {
    if width == 0
        || height == 0
        || !width.is_multiple_of(2)
        || !height.is_multiple_of(2)
        || stride < width * 2
    {
        return None;
    }
    let required = stride.checked_mul(height)?;
    if input.len() < required {
        return None;
    }

    let luma_len = width.checked_mul(height)?;
    let chroma_len = luma_len / 4;
    let mut output = vec![0u8; luma_len + chroma_len * 2];

    for y in 0..height {
        let row = &input[y * stride..y * stride + width * 2];
        for pair in 0..(width / 2) {
            let src = pair * 4;
            let dst = y * width + pair * 2;
            output[dst] = row[src];
            output[dst + 1] = row[src + 2];
        }
    }

    let u_offset = luma_len;
    let v_offset = luma_len + chroma_len;
    for y in (0..height).step_by(2) {
        let row0 = &input[y * stride..y * stride + width * 2];
        let row1 = &input[(y + 1) * stride..(y + 1) * stride + width * 2];
        for pair in 0..(width / 2) {
            let src = pair * 4;
            let dst = (y / 2) * (width / 2) + pair;
            output[u_offset + dst] =
                (u16::from(row0[src + 1]) + u16::from(row1[src + 1])).div_ceil(2) as u8;
            output[v_offset + dst] =
                (u16::from(row0[src + 3]) + u16::from(row1[src + 3])).div_ceil(2) as u8;
        }
    }

    Some(YUVBuffer::from_vec(output, width, height))
}

fn take_keyframe_request(requested: &AtomicBool) -> bool {
    requested.swap(false, Ordering::AcqRel)
}

#[cfg(test)]
#[path = "../tests/camera.rs"]
mod tests;
