//! Bridge from the `log` facade used by `eframe`/`egui_glow` into the native
//! call log.
//!
//! The OpenGL backend reports the `GL_RENDERER` string through `log` right
//! after it creates the glow context. Keeping that line in the call log proves
//! which GPU driver actually rendered the UI.

use std::sync::{Mutex, Once};

static INSTALL: Once = Once::new();
static RENDERER: Mutex<Option<String>> = Mutex::new(None);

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
    RENDERER.lock().ok().and_then(|slot| slot.clone())
}
