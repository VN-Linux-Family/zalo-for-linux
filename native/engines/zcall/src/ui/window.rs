//! Window policy for the call surfaces.
//!
//! The window manager owns the title bar, the frame and the
//! close/minimize/maximize buttons. The call UI never draws that chrome
//! itself (no client-side decorations and no macOS traffic lights), and every
//! coordinate in the other UI modules is relative to the client area below the
//! system title bar.

use egui::{pos2, Pos2, Rect, Vec2};

use crate::ui::{size, WindowKind};

/// Call windows always use server-side decorations (SSD).
///
/// The value is deliberately a constant instead of a runtime option so that no
/// surface can silently fall back to a hand-drawn title bar.
pub const SERVER_SIDE_DECORATIONS: bool = true;

/// Builds the native window exactly as the desktop environment expects it.
///
/// Decorations, their buttons, borders and title text are left to the window
/// manager. The UI only supplies the client-area size and position.
#[cfg(test)]
#[must_use]
pub fn native_options(kind: WindowKind, title: &str) -> eframe::NativeOptions {
    native_options_with_acceleration(
        kind,
        title,
        eframe::egui_glow::HardwareAcceleration::Required,
    )
}

/// Builds the window with an explicit OpenGL acceleration policy.
///
/// The renderer is always `Glow`; there is no wgpu/Vulkan path for egui.
#[must_use]
pub fn native_options_with_acceleration(
    kind: WindowKind,
    title: &str,
    hardware_acceleration: eframe::egui_glow::HardwareAcceleration,
) -> eframe::NativeOptions {
    let video = matches!(kind, WindowKind::Video);
    let viewport = egui::ViewportBuilder::default()
        .with_inner_size(kind.size())
        .with_decorations(SERVER_SIDE_DECORATIONS)
        // Only the 1:1/group video surface is resizable (Darwin spec §3.2); the
        // notice, voice, compact and dialog surfaces keep their specified size.
        .with_resizable(video)
        .with_always_on_top()
        .with_title(title);
    let viewport = if video {
        viewport.with_min_inner_size(size::video_minimum())
    } else {
        viewport
    };
    eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        multisampling: 0,
        depth_buffer: 0,
        stencil_buffer: 0,
        centered: false,
        persist_window: false,
        system_font_fallback: false,
        dithering: false,
        glow_options: eframe::egui_glow::GlowConfiguration {
            vsync: true,
            hardware_acceleration,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// OpenGL policies to try, in order.
///
/// A machine with a DRM render node must create a hardware context first. Only
/// when that fails (or when there is no physical GPU at all) may eframe select
/// a software rasterizer such as llvmpipe.
#[must_use]
pub fn acceleration_attempts() -> Vec<eframe::egui_glow::HardwareAcceleration> {
    use eframe::egui_glow::HardwareAcceleration;
    if has_render_node() {
        vec![
            HardwareAcceleration::Required,
            HardwareAcceleration::Preferred,
        ]
    } else {
        vec![HardwareAcceleration::Preferred]
    }
}

fn has_render_node() -> bool {
    std::fs::read_dir("/dev/dri").is_ok_and(|entries| {
        entries.filter_map(Result::ok).any(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with("renderD"))
        })
    })
}

/// `G(v, a, b) = min(max(v, a), b)` from the specification.
#[must_use]
pub fn clamp(value: f32, min: f32, max: f32) -> f32 {
    value.max(min).min(max)
}

/// Rounds a client-area coordinate to the nearest whole logical pixel.
#[must_use]
pub fn snap_pos(position: Pos2) -> Pos2 {
    pos2(position.x.round(), position.y.round())
}

/// Rounds a client-area size up to whole logical pixels.
#[must_use]
pub fn snap_size(size: Vec2) -> Vec2 {
    Vec2::new(size.x.ceil(), size.y.ceil())
}

/// Builds an integer-aligned client-area rectangle.
#[must_use]
pub fn rect(min: Pos2, size: Vec2) -> Rect {
    Rect::from_min_size(snap_pos(min), snap_size(size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decorations_are_always_server_side() {
        for kind in [
            WindowKind::Incoming {
                video: true,
                no_answer: false,
            },
            WindowKind::Voice,
            WindowKind::Video,
        ] {
            let options = native_options(kind, "Zalo Call - Zalo");
            assert_eq!(options.viewport.decorations, Some(true));
            assert_eq!(options.viewport.title.as_deref(), Some("Zalo Call - Zalo"));
            // The DE decides which buttons to show (GNOME may hide maximize).
            assert_eq!(options.viewport.close_button, None);
            assert_eq!(options.viewport.minimize_button, None);
            assert_eq!(options.viewport.maximize_button, None);
        }
    }

    #[test]
    fn initial_sizes_come_from_the_darwin_spec() {
        let video = native_options(WindowKind::Video, "Zalo Call - Zalo");
        assert_eq!(video.viewport.inner_size, Some(size::video()));
        assert_eq!(video.viewport.min_inner_size, Some(size::video_minimum()));
        assert_eq!(video.viewport.resizable, Some(true));

        let voice = native_options(WindowKind::Voice, "Zalo Call - Zalo");
        assert_eq!(voice.viewport.inner_size, Some(size::voice()));
        assert_eq!(voice.viewport.min_inner_size, None);
        assert_eq!(voice.viewport.resizable, Some(false));

        let incoming = native_options(
            WindowKind::Incoming {
                video: true,
                no_answer: false,
            },
            "Zalo Call - Zalo",
        );
        assert_eq!(
            incoming.viewport.inner_size,
            Some(size::incoming(true, false))
        );
        assert_eq!(incoming.viewport.resizable, Some(false));
    }

    #[test]
    fn rounds_coordinates_to_nearest_and_sizes_up() {
        assert_eq!(snap_pos(pos2(10.4, 10.6)), pos2(10.0, 11.0));
        assert_eq!(snap_size(Vec2::new(10.1, 10.9)), Vec2::new(11.0, 11.0));

        let snapped = rect(pos2(4.5, 5.5), Vec2::new(10.2, 20.1));
        assert_eq!(snapped.min, pos2(5.0, 6.0));
        assert_eq!(snapped.size(), Vec2::new(11.0, 21.0));
    }

    #[test]
    fn g_clamps_like_the_specification() {
        assert_eq!(clamp(5.0, 8.0, 10.0), 8.0);
        assert_eq!(clamp(12.0, 8.0, 10.0), 10.0);
        assert_eq!(clamp(9.0, 8.0, 10.0), 9.0);
    }
}
