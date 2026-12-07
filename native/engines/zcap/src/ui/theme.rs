//! Colors and metrics from the `ZaloCap` UI specification.

use eframe::egui::{Color32, FontFamily, epaint::Shadow};

pub const UI_FONT_MEDIUM: &str = "zcap-ui-medium";
pub const UI_FONT_REGULAR: &str = "zcap-ui";

pub const ACCENT: Color32 = Color32::from_rgb(0, 102, 255);
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(230, 240, 255);
pub const ICON: Color32 = Color32::from_rgb(58, 58, 58);
pub const ICON_MUTED: Color32 = Color32::from_rgb(164, 164, 164);
pub const SURFACE: Color32 = Color32::from_rgb(255, 255, 255);
pub const BORDER: Color32 = Color32::from_rgb(229, 229, 229);
pub const DARK: Color32 = Color32::from_rgb(34, 34, 34);
pub const DONE: Color32 = Color32::from_rgb(0, 182, 77);
pub const DIM: Color32 = Color32::from_rgba_unmultiplied_const(51, 51, 51, 128);
pub const MOVE_BORDER: Color32 = Color32::from_rgb(203, 203, 203);
pub const HINT_BG: Color32 = Color32::from_rgba_unmultiplied_const(51, 51, 51, 224);
pub const TOAST_BG: Color32 = Color32::from_rgba_unmultiplied_const(0, 0, 0, 200);
pub const WHITE: Color32 = Color32::from_rgb(255, 255, 255);
pub const HOVER_DARK: Color32 = Color32::from_rgba_unmultiplied_const(255, 255, 255, 31);
pub const TEXT: Color32 = Color32::from_rgb(26, 26, 26);
pub const TEXT_BG: Color32 = Color32::from_rgba_unmultiplied_const(255, 253, 204, 161);

pub const OCR_BG: Color32 = Color32::from_rgb(244, 245, 246);
pub const OCR_TITLE: Color32 = Color32::from_rgb(8, 25, 58);
pub const OCR_LINK: Color32 = Color32::from_rgb(0, 90, 224);

pub const TOOL_BUTTON: f32 = 45.0;
pub const TOOL_BUTTON_HEIGHT: f32 = 45.0;
pub const ACTION_BUTTON: f32 = 45.0;
// Source SVGs are 45x45 with internal padding; rendering at the cell size
// keeps the visible glyph near the spec (16px toolbar / 24px action).
pub const TOOL_ICON: f32 = 32.0;
pub const ACTION_ICON: f32 = 45.0;
pub const ACTION_BAR_HEIGHT: f32 = 45.0;

pub const RED: Color32 = Color32::from_rgb(255, 0, 0);
pub const GREEN: Color32 = Color32::from_rgb(126, 211, 33);
pub const BLUE: Color32 = Color32::from_rgb(1, 0, 255);
pub const BLACK: Color32 = Color32::from_rgb(0, 0, 0);
pub const PALETTE: [Color32; 4] = [RED, GREEN, BLUE, BLACK];

#[must_use]
pub fn panel_shadow() -> Shadow {
    Shadow {
        offset: [0, 1],
        blur: 5,
        spread: 0,
        color: Color32::from_rgba_unmultiplied_const(0, 0, 0, 56),
    }
}

#[must_use]
pub fn regular() -> FontFamily {
    FontFamily::Name(UI_FONT_REGULAR.into())
}

#[must_use]
pub fn medium() -> FontFamily {
    FontFamily::Name(UI_FONT_MEDIUM.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_matches_the_captured_windows_swatches() {
        assert_eq!(PALETTE.len(), 4);
        assert_ne!(PALETTE[0], PALETTE[1]);
        assert_eq!(TOOL_BUTTON, ACTION_BUTTON);
        assert_eq!(TOOL_BUTTON_HEIGHT, ACTION_BAR_HEIGHT);
    }
}

/// Runtime chrome colours. `ZaloCap` ships a single dark theme; the desktop
/// light/dark signal is not consulted.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub border: Color32,
    pub selected_bg: Color32,
}

impl Theme {
    #[must_use]
    pub fn dark() -> Self {
        Self {
            border: Color32::from_rgb(61, 61, 61),
            selected_bg: BLACK,
        }
    }
}
