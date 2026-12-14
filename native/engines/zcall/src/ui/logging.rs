//! Bridge from the `log` facade used by `eframe`/`egui_glow` into the native
//! call log, plus the UI's video backend registry.
//!
//! The OpenGL backend reports its renderer/vendor/version through `log` right
//! after it creates the glow context. Keeping that in the call log proves which
//! GPU driver actually rendered the UI. The encoder and decoder register their
//! selected `GStreamer` element (or the `OpenH264` fallback) here, so one place
//! reports the complete render/encode/decode pipeline.

use std::collections::BTreeMap;
use std::sync::{Mutex, Once};

static INSTALL: Once = Once::new();
static RENDERER: Mutex<Option<RenderBackend>> = Mutex::new(None);
static VIDEO_BACKENDS: Mutex<BTreeMap<String, VideoBackend>> = Mutex::new(BTreeMap::new());

#[derive(Clone, Debug)]
struct RenderBackend {
    renderer: String,
    vendor: String,
    version: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct VideoBackend {
    codec: String,
    backend: String,
    element: Option<String>,
    hardware: bool,
}

impl VideoBackend {
    fn describe(&self) -> String {
        let element = self
            .element
            .as_deref()
            .map_or_else(String::new, |element| format!(" element={element}"));
        format!(
            "codec={} backend={} hardware={}{element}",
            self.codec, self.backend, self.hardware
        )
    }
}

struct Bridge;

impl log::Log for Bridge {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Debug || metadata.target().starts_with("egui_glow")
    }

    fn log(&self, record: &log::Record<'_>) {
        let target = record.target();
        let message = record.args().to_string();
        if target == "egui_glow::painter" {
            capture_renderer(&message);
            return;
        }
        if target.starts_with("eframe") || target.starts_with("egui_glow") {
            crate::logging::debug(format_args!("[zcall-ui] {target}: {message}"));
        }
    }

    fn flush(&self) {}
}

fn capture_renderer(message: &str) {
    let field = |prefix: &str| {
        message.lines().find_map(|line| {
            line.trim()
                .strip_prefix(prefix)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        })
    };
    let Some(renderer) = field("opengl renderer:") else {
        return;
    };
    let vendor = field("opengl vendor:").unwrap_or_else(|| "unknown".to_string());
    let version = field("opengl version:").unwrap_or_else(|| "unknown".to_string());
    crate::logging::debug(format_args!(
        "[zcall-ui] {}",
        message.trim().replace('\n', " | ")
    ));
    let changed = {
        let Ok(mut slot) = RENDERER.lock() else {
            return;
        };
        let next = RenderBackend {
            renderer: renderer.clone(),
            vendor: vendor.clone(),
            version: version.clone(),
        };
        let changed = slot.as_ref().is_none_or(|current| {
            current.renderer != next.renderer
                || current.vendor != next.vendor
                || current.version != next.version
        });
        if changed {
            *slot = Some(next);
        }
        changed
    };
    if !changed {
        return;
    }
    crate::logging::log(format_args!(
        "[zcall-ui] render backend: api=OpenGL gpu=\"{renderer}\" vendor=\"{vendor}\" version=\"{version}\""
    ));
    if is_software_renderer(&renderer) {
        crate::logging::log(format_args!(
            "[zcall-ui] WARNING: OpenGL software rasterizer active: {renderer}"
        ));
    }
    log_pipeline_summary();
}

fn is_software_renderer(renderer: &str) -> bool {
    let renderer = renderer.to_ascii_lowercase();
    renderer.contains("llvmpipe") || renderer.contains("softpipe") || renderer.contains("swrast")
}

/// Install the bridge once, before eframe creates its window.
pub(crate) fn install() {
    INSTALL.call_once(|| {
        static BRIDGE: Bridge = Bridge;
        if log::set_logger(&BRIDGE).is_ok() {
            log::set_max_level(log::LevelFilter::Debug);
        }
    });
}

/// The GL renderer string captured from the glow context, when available.
pub(crate) fn renderer() -> Option<String> {
    RENDERER
        .lock()
        .ok()
        .and_then(|slot| slot.as_ref().map(|render| render.renderer.clone()))
}

/// Record the encoder backend selected for camera or screen capture.
pub(crate) fn set_encoder_backend(
    usage: &str,
    codec: &str,
    backend: &str,
    element: Option<&str>,
    hardware: bool,
) {
    record_video_backend(
        &format!("encode:{usage}"),
        &VideoBackend {
            codec: codec.to_string(),
            backend: backend.to_string(),
            element: element.map(str::to_owned),
            hardware,
        },
    );
}

/// Record the decoder backend selected for a local or remote video stream.
pub(crate) fn set_decoder_backend(
    usage: &str,
    codec: &str,
    backend: &str,
    element: Option<&str>,
    hardware: bool,
) {
    record_video_backend(
        &format!("decode:{usage}"),
        &VideoBackend {
            codec: codec.to_string(),
            backend: backend.to_string(),
            element: element.map(str::to_owned),
            hardware,
        },
    );
}

fn record_video_backend(key: &str, backend: &VideoBackend) {
    let changed = {
        let Ok(mut backends) = VIDEO_BACKENDS.lock() else {
            return;
        };
        if backends.get(key) == Some(backend) {
            false
        } else {
            backends.insert(key.to_string(), backend.clone());
            true
        }
    };
    if !changed {
        return;
    }
    crate::logging::log(format_args!(
        "[zcall-ui] video backend {key}: {}",
        backend.describe()
    ));
    log_pipeline_summary();
}

fn log_pipeline_summary() {
    let render = RENDERER.lock().ok().and_then(|slot| slot.clone());
    let backends = VIDEO_BACKENDS
        .lock()
        .ok()
        .map(|backends| {
            backends
                .iter()
                .map(|(key, backend)| format!("{key}=[{}]", backend.describe()))
                .collect::<Vec<_>>()
                .join(" | ")
        })
        .filter(|summary| !summary.is_empty());
    let gpu = render.map_or_else(
        || "unknown".to_string(),
        |render| {
            format!(
                "{} (vendor={}, version={})",
                render.renderer, render.vendor, render.version
            )
        },
    );
    let backends = backends.unwrap_or_else(|| "not selected yet".to_string());
    crate::logging::log(format_args!("[zcall-ui] pipeline: gpu={gpu} | {backends}"));
}
