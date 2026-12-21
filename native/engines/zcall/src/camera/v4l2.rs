//! V4L2 device probing and capture-format negotiation.

use super::{
    encode_camera_frame, CameraCapture, CameraDiagnostics, CameraFrameContext, EncodedCameraFrame,
};
use crate::ui::encoder::{EncoderConfig, PixelFormat, VideoEncoder};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex};
use std::thread;
#[cfg(target_os = "linux")]
use v4l::buffer::Type;
#[cfg(target_os = "linux")]
use v4l::device::Device;
#[cfg(target_os = "linux")]
use v4l::format::FourCC;
#[cfg(target_os = "linux")]
use v4l::io::mmap::Stream as MmapStream;
#[cfg(target_os = "linux")]
use v4l::io::traits::CaptureStream;
#[cfg(target_os = "linux")]
use v4l::video::Capture;

#[cfg(target_os = "linux")]
fn io_error_detail(error: &std::io::Error) -> String {
    format!(
        "kind={:?} errno={:?} message={}",
        error.kind(),
        error.raw_os_error(),
        error
    )
}

#[cfg(target_os = "linux")]
fn format_fps(interval: &v4l::frameinterval::FrameIntervalEnum) -> String {
    match interval {
        v4l::frameinterval::FrameIntervalEnum::Discrete(fraction) => {
            let numerator = fraction.numerator.max(1);
            format!("{}fps", fraction.denominator / numerator)
        }
        v4l::frameinterval::FrameIntervalEnum::Stepwise(step) => {
            format!("stepwise({} - {})", step.max, step.min)
        }
    }
}

#[cfg(target_os = "linux")]
fn describe_video_node(path: &str) -> String {
    let Ok(device) = Device::with_path(path) else {
        return format!("node={path} open=error");
    };
    let Ok(caps) = device.query_caps() else {
        return format!("node={path} caps=error");
    };
    let formats = device.enum_formats().unwrap_or_default();
    let mut format_parts = Vec::new();
    for format in formats.iter().take(8) {
        let mut size_parts = Vec::new();
        if let Ok(sizes) = device.enum_framesizes(format.fourcc) {
            for size in sizes.iter().take(6) {
                let size_text = match &size.size {
                    v4l::framesize::FrameSizeEnum::Discrete(discrete) => {
                        let fps = device
                            .enum_frameintervals(format.fourcc, discrete.width, discrete.height)
                            .map_or_default(|intervals| {
                                intervals
                                    .iter()
                                    .take(6)
                                    .map(|interval| format_fps(&interval.interval))
                                    .collect::<Vec<_>>()
                                    .join(",")
                            });
                        format!("{}x{}@[{fps}]", discrete.width, discrete.height)
                    }
                    v4l::framesize::FrameSizeEnum::Stepwise(step) => format!(
                        "stepwise({}x{}-{}x{} step {}x{})",
                        step.min_width,
                        step.min_height,
                        step.max_width,
                        step.max_height,
                        step.step_width,
                        step.step_height
                    ),
                };
                size_parts.push(size_text);
            }
        }
        format_parts.push(format!(
            "{}:{}[{}]",
            format.fourcc,
            format.description.trim(),
            size_parts.join(";")
        ));
    }
    format!(
        "node={path} card=\"{}\" driver=\"{}\" bus=\"{}\" caps={:?} formats=[{}]",
        caps.card,
        caps.driver,
        caps.bus,
        caps.capabilities,
        format_parts.join(" ")
    )
}

#[cfg(target_os = "linux")]
fn log_video_inventory(stage: &str) {
    let directory = Path::new("/sys/class/video4linux");
    let Ok(entries) = fs::read_dir(directory) else {
        crate::zcall_log!(
            "[zcall-camera] V4L2 inventory {stage}: /sys/class/video4linux unavailable"
        );
        return;
    };
    let mut nodes = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name.starts_with("video")
                .then(|| format!("/dev/{name}"))
                .filter(|path| Path::new(path).exists())
        })
        .collect::<Vec<_>>();
    nodes.sort();
    if nodes.is_empty() {
        crate::zcall_log!("[zcall-camera] V4L2 inventory {stage}: no /dev/video* nodes");
        return;
    }
    for node in nodes {
        crate::zcall_log!(
            "[zcall-camera] V4L2 inventory {stage}: {}",
            describe_video_node(&node)
        );
    }
}

#[cfg(target_os = "linux")]
fn log_privacy_control(device: &Device, path: &str) {
    // V4L2_CID_PRIVACY from linux/v4l2-controls.h.
    const V4L2_CID_PRIVACY: u32 = 0x009a_0910;
    match device.control(V4L2_CID_PRIVACY) {
        Ok(control) => crate::zcall_log!(
            "[zcall-camera] V4L2 privacy control {path}: value={:?}",
            control.value
        ),
        Err(error) => crate::zcall_debug!(
            "[zcall-camera] V4L2 privacy control {path} unavailable: {}",
            io_error_detail(&error)
        ),
    }
}

#[cfg(target_os = "linux")]
pub(super) fn open_camera_device(
    device_path: Option<&str>,
    width: u32,
    height: u32,
) -> Result<(Device, String, usize, usize, usize), String> {
    log_video_inventory("before-open");
    // Inventory only advertises nodes with V4L2 capture + streaming capability
    // and YUYV support. Probe the saved choice first, then try the other verified
    // nodes; a metadata node or a capture node that rejects our format is not a
    // usable camera for this pipeline.
    let available = camera_device_paths();
    let mut candidates = Vec::with_capacity(available.len());
    if let Some(preferred) = device_path.filter(|path| !path.is_empty()) {
        if available.iter().any(|(path, _)| path == preferred) {
            candidates.push(preferred.to_owned());
        }
    }
    for (path, _) in available {
        if !candidates.iter().any(|candidate| candidate == &path) {
            candidates.push(path);
        }
    }

    let mut errors = Vec::new();
    for path in candidates {
        match try_open_camera_device(&path, width, height) {
            Ok((device, actual_width, actual_height, stride)) => {
                crate::zcall_log!(
                    "[zcall-camera] V4L2 device selected: {path}, {}x{}, stride={stride}",
                    actual_width,
                    actual_height
                );
                log_privacy_control(&device, &path);
                log_video_inventory("after-open");
                return Ok((device, path, actual_width, actual_height, stride));
            }
            Err(error) => {
                crate::zcall_debug!("[zcall-camera] V4L2 candidate {path} rejected: {error}");
                errors.push(error);
            }
        }
    }
    if errors.is_empty() {
        Err("No usable V4L2 camera found (requires capture, streaming, and YUYV)".into())
    } else {
        Err(format!("No usable V4L2 camera: {}", errors.join("; ")))
    }
}

#[cfg(target_os = "linux")]
fn try_open_camera_device(
    path: &str,
    width: u32,
    height: u32,
) -> Result<(Device, usize, usize, usize), String> {
    let device = Device::with_path(path).map_err(|error| {
        crate::zcall_log!(
            "[zcall-camera] V4L2 open failed: path={path}, {}",
            io_error_detail(&error)
        );
        format!("Open {path}: {error}")
    })?;
    let mut format = device.format().map_err(|error| {
        crate::zcall_debug!(
            "[zcall-camera] V4L2 read format failed: path={path}, {}",
            io_error_detail(&error)
        );
        format!("Read camera format {path}: {error}")
    })?;
    format.width = width.clamp(160, 1920) & !1;
    format.height = height.clamp(120, 1080) & !1;
    format.fourcc = FourCC::new(b"YUYV");
    let format = device.set_format(&format).map_err(|error| {
        crate::zcall_log!(
            "[zcall-camera] V4L2 set format failed: path={path}, {}x{} YUYV, {}",
            format.width,
            format.height,
            io_error_detail(&error)
        );
        format!("Configure camera {path}: {error}")
    })?;

    if format.fourcc != FourCC::new(b"YUYV") {
        return Err(format!(
            "Camera {path} did not accept YUYV (returned {:?})",
            format.fourcc
        ));
    }
    let actual_width = format.width as usize;
    let actual_height = format.height as usize;
    if actual_width < 2
        || actual_height < 2
        || !actual_width.is_multiple_of(2)
        || !actual_height.is_multiple_of(2)
        || (format.stride as usize) < actual_width * 2
    {
        return Err(format!(
            "Invalid YUYV camera format {}x{} stride {}",
            actual_width, actual_height, format.stride
        ));
    }

    Ok((device, actual_width, actual_height, format.stride as usize))
}

#[cfg(target_os = "linux")]
fn apply_capture_fps(device: &Device, fps: u32) -> u32 {
    match device.set_params(&v4l::video::capture::Parameters::with_fps(fps)) {
        Ok(actual) => {
            let numerator = actual.interval.numerator.max(1);
            let actual_fps = (actual.interval.denominator / numerator).max(1);
            crate::zcall_debug!(
                "[zcall-camera] V4L2 frame interval applied: requested={fps}fps, actual={actual_fps}fps ({})",
                actual.interval
            );
            actual_fps
        }
        Err(error) => {
            crate::zcall_debug!("[zcall-camera] V4L2 frame interval {fps}fps not applied: {error}");
            fps
        }
    }
}

#[cfg(target_os = "linux")]
struct V4l2Worker {
    stream: MmapStream<'static>,
    path: String,
    frame_context: CameraFrameContext,
    stop: Arc<AtomicBool>,
    force_keyframe: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    diagnostics: CameraDiagnostics,
    tx: std::sync::mpsc::SyncSender<EncodedCameraFrame>,
}

#[cfg(target_os = "linux")]
fn run_v4l2_worker(worker: V4l2Worker) {
    let V4l2Worker {
        mut stream,
        path,
        frame_context,
        stop: worker_stop,
        force_keyframe: worker_force_keyframe,
        finished: worker_finished,
        diagnostics: worker_diagnostics,
        tx,
    } = worker;
    let mut encoder: Option<VideoEncoder> = None;
    let mut frame_count = 0u64;
    crate::zcall_log!("[zcall-camera] V4L2 capture worker started");

    while !worker_stop.load(Ordering::Relaxed) {
        match stream.next() {
            Ok((data, _metadata)) => {
                frame_count += 1;
                worker_diagnostics.note_captured();
                if frame_count == 1 {
                    crate::zcall_log!(
                        "[zcall-camera] first_frame captured: path={path}, {} bytes, {}x{}, stride={}",
                        data.len(),
                        frame_context.actual_width,
                        frame_context.actual_height,
                        frame_context.stride
                    );
                }
                let expected = frame_context
                    .stride
                    .saturating_mul(frame_context.actual_height);
                if data.is_empty() {
                    crate::zcall_log!("[zcall-camera] V4L2 frame {frame_count} is 0 bytes");
                } else if data.len() < expected {
                    crate::zcall_log!(
                        "[zcall-camera] V4L2 short frame {frame_count}: {} bytes < expected {expected}",
                        data.len()
                    );
                }
                crate::zcall_trace!(
                    "[zcall-camera] V4L2 frame {frame_count}: {} bytes",
                    data.len()
                );
                if !encode_camera_frame(
                    data,
                    &mut encoder,
                    &worker_force_keyframe,
                    &frame_context,
                    &worker_diagnostics,
                    &tx,
                ) {
                    break;
                }
            }
            Err(error) => {
                if !worker_stop.load(Ordering::Relaxed) {
                    crate::zcall_log!(
                        "[zcall-camera] V4L2 capture error: {}",
                        io_error_detail(&error)
                    );
                    worker_diagnostics
                        .note_error(&format!("V4L2 capture: {}", io_error_detail(&error)));
                }
                break;
            }
        }
    }
    crate::zcall_log!(
        "[zcall-camera] V4L2 capture worker ended after {frame_count} frame(s), stop_requested={}, last_error={:?}",
        worker_stop.load(Ordering::Relaxed),
        worker_diagnostics.snapshot().last_error
    );
    worker_finished.store(true, Ordering::Release);
}

pub(super) fn start_v4l2(
    device_path: Option<&str>,
    width: u32,
    height: u32,
    fps: u32,
    bitrate: u32,
) -> Result<CameraCapture, String> {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (device_path, width, height, fps, bitrate);
        return Err("V4L2 camera capture is only available on Linux".into());
    }

    #[cfg(target_os = "linux")]
    {
        let (device, path, actual_width, actual_height, stride) =
            open_camera_device(device_path, width, height)?;
        let requested_fps = fps.clamp(5, 30);
        let capture_fps = apply_capture_fps(&device, requested_fps);
        crate::zcall_log!(
            "[zcall-camera] V4L2 stream opening: path={path}, {}x{}, stride={stride}, requested_fps={requested_fps}, capture_fps={capture_fps}, bitrate={bitrate}bps",
            actual_width,
            actual_height
        );

        let frame_context = CameraFrameContext {
            config: EncoderConfig {
                width: actual_width,
                height: actual_height,
                fps: capture_fps,
                bitrate: bitrate.clamp(80_000, 2_000_000),
                high_quality: false,
                screen: false,
                format: PixelFormat::I420,
            },
            actual_width,
            actual_height,
            stride,
            frame_width: u32::try_from(actual_width).unwrap_or(width),
            frame_height: u32::try_from(actual_height).unwrap_or(height),
        };
        let stream = MmapStream::with_buffers(&device, Type::VideoCapture, 4)
            .map_err(|error| format!("Create V4L2 stream {path}: {error}"))?;
        crate::zcall_log!(
            "[zcall-camera] V4L2 mmap stream ready: path={path}, buffers=4, encoder=GStreamer hardware with OpenH264 fallback, intra_period={} frames",
            capture_fps * 2
        );
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let force_keyframe = Arc::new(AtomicBool::new(false));
        let worker_force_keyframe = force_keyframe.clone();
        let finished = Arc::new(AtomicBool::new(false));
        let worker_finished = finished.clone();
        let diagnostics = CameraDiagnostics::default();
        let worker_diagnostics = diagnostics.clone();
        let (tx, frames) = sync_channel(1);
        let worker = thread::Builder::new()
            .name("zcall-camera".into())
            .spawn(move || {
                run_v4l2_worker(V4l2Worker {
                    stream,
                    path,
                    frame_context,
                    stop: worker_stop,
                    force_keyframe: worker_force_keyframe,
                    finished: worker_finished,
                    diagnostics: worker_diagnostics,
                    tx,
                });
            })
            .map_err(|error| format!("Start camera worker: {error}"))?;

        Ok(CameraCapture {
            backend: "v4l2",
            stop,
            force_keyframe,
            frames,
            finished,
            diagnostics,
            worker: Mutex::new(Some(worker)),
        })
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn is_capture_node(flags: v4l::capability::Flags) -> bool {
    use v4l::capability::Flags;
    flags.intersects(Flags::VIDEO_CAPTURE | Flags::VIDEO_CAPTURE_MPLANE)
}

pub(crate) fn camera_device_paths() -> Vec<(String, String)> {
    let mut devices = Vec::new();
    let directory = Path::new("/sys/class/video4linux");
    let Ok(entries) = fs::read_dir(directory) else {
        return devices;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("video") {
            continue;
        }
        let id = format!("/dev/{name}");
        if !Path::new(&id).exists() {
            continue;
        }
        // UVC devices often expose a second metadata-only node with the same
        // product name. Only advertise nodes that can actually capture frames.
        let Ok(device) = v4l::Device::with_path(&id) else {
            continue;
        };
        let Ok(capabilities) = device.query_caps() else {
            continue;
        };
        if !is_capture_node(capabilities.capabilities)
            || !capabilities
                .capabilities
                .contains(v4l::capability::Flags::STREAMING)
        {
            continue;
        }
        let Ok(formats) = device.enum_formats() else {
            continue;
        };
        if !formats
            .iter()
            .any(|format| format.fourcc == FourCC::new(b"YUYV"))
        {
            continue;
        }
        let label = fs::read_to_string(entry.path().join("name"))
            .map(|value| value.trim().to_string())
            .ok()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| name.clone());
        devices.push((id, label));
    }
    devices.sort_by(|a, b| a.0.cmp(&b.0));
    devices
}
