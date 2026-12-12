//! Bridge from the `log` facade used by `eframe`/`egui_glow` and `FFmpeg`
//! into the native call log.
//!
//! The OpenGL backend reports the `GL_RENDERER` string through `log` right
//! after it creates the glow context. Keeping that line in the call log proves
//! which GPU driver actually rendered the UI. The same bridge observes
//! `FFmpeg` hardware-acceleration failures so the decoder can abandon a
//! partially supported Vulkan device and retry with VA-API.

use std::sync::{Mutex, Once};

static INSTALL: Once = Once::new();
static RENDERER: Mutex<Option<String>> = Mutex::new(None);
static PROBE: Mutex<Probe> = Mutex::new(Probe::idle());

/// Hardware decode backend currently being probed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProbeBackend {
    Vulkan,
    Vaapi,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Probe {
    backend: Option<ProbeBackend>,
    failed: bool,
}

impl Probe {
    const fn idle() -> Self {
        Self {
            backend: None,
            failed: false,
        }
    }
}

struct Bridge;

impl log::Log for Bridge {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Debug
            || metadata.target().starts_with("ez_ffmpeg::ffmpeg")
            || metadata.target().starts_with("egui_glow")
    }

    fn log(&self, record: &log::Record<'_>) {
        let target = record.target();
        let message = record.args().to_string();
        if target == "egui_glow::painter" {
            capture_renderer(&message);
            return;
        }
        if target.starts_with("ez_ffmpeg::ffmpeg") {
            observe_ffmpeg(&message);
            if record.level() <= log::Level::Warn {
                crate::logging::log(format_args!("[zcall-video] {message}"));
            }
            return;
        }
        if target.starts_with("eframe") || target.starts_with("egui_glow") {
            crate::logging::debug(format_args!("[zcall-ui] {target}: {message}"));
        }
    }

    fn flush(&self) {}
}

fn capture_renderer(message: &str) {
    let renderer = message.lines().find_map(|line| {
        line.trim()
            .strip_prefix("opengl renderer:")
            .map(str::trim)
            .filter(|value| !value.is_empty())
    });
    let Some(renderer) = renderer else {
        return;
    };
    crate::logging::log(format_args!(
        "[zcall-ui] OpenGL renderer: {renderer} (version/vendor follow)"
    ));
    crate::logging::debug(format_args!(
        "[zcall-ui] {}",
        message.trim().replace('\n', " | ")
    ));
    if is_software_renderer(renderer) {
        crate::logging::log(format_args!(
            "[zcall-ui] WARNING: OpenGL software rasterizer active: {renderer}"
        ));
    }
    if let Ok(mut slot) = RENDERER.lock() {
        *slot = Some(renderer.to_owned());
    }
}

fn is_software_renderer(renderer: &str) -> bool {
    let renderer = renderer.to_ascii_lowercase();
    renderer.contains("llvmpipe") || renderer.contains("softpipe") || renderer.contains("swrast")
}

fn observe_ffmpeg(message: &str) {
    let Ok(mut probe) = PROBE.lock() else {
        return;
    };
    let Some(backend) = probe.backend else {
        return;
    };
    let name = match backend {
        ProbeBackend::Vulkan => "vulkan",
        ProbeBackend::Vaapi => "vaapi",
    };
    if message.contains(&format!("Failed setup for format {name}"))
        || message.contains("hwaccel initialisation returned error")
    {
        probe.failed = true;
    }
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

/// Begin watching one hardware backend attempt.
pub(crate) fn begin_probe(backend: ProbeBackend) {
    if let Ok(mut probe) = PROBE.lock() {
        *probe = Probe {
            backend: Some(backend),
            failed: false,
        };
    }
}

/// True if `FFmpeg` reported that the backend could not be initialised.
pub(crate) fn probe_failed() -> bool {
    PROBE.lock().is_ok_and(|probe| probe.failed)
}

/// Stop attributing `FFmpeg` diagnostics to a hardware attempt.
pub(crate) fn end_probe() {
    if let Ok(mut probe) = PROBE.lock() {
        *probe = Probe::idle();
    }
}

/// The GL renderer string captured from the glow context, when available.
pub(crate) fn renderer() -> Option<String> {
    RENDERER.lock().ok().and_then(|slot| slot.clone())
}
