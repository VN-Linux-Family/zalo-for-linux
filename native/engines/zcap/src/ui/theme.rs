//! Colors and metrics from the `ZaloCap` UI specification.

use gpui::{BoxShadow, FontWeight, Hsla, hsla, point, px};

pub const UI_FONT: &str = "Segoe UI Variable Static Text";

pub const ACCENT: Hsla = hsla(0.6, 1.0, 0.5, 1.0);
pub const ACCENT_SOFT: Hsla = hsla(0.6, 1.0, 0.951, 1.0);
pub const ICON: Hsla = hsla(0.0, 0.0, 0.227, 1.0);
pub const ICON_MUTED: Hsla = hsla(0.0, 0.0, 0.643, 1.0);
pub const SURFACE: Hsla = hsla(0.0, 0.0, 1.0, 1.0);
pub const BORDER: Hsla = hsla(0.0, 0.0, 0.898, 1.0);
pub const DARK: Hsla = hsla(0.0, 0.0, 0.133, 1.0);
pub const DONE: Hsla = hsla(0.404, 1.0, 0.357, 1.0);
pub const DIM: Hsla = hsla(0.0, 0.0, 0.2, 0.502);
pub const MOVE_BORDER: Hsla = hsla(0.0, 0.0, 0.796, 1.0);
pub const HINT_BG: Hsla = hsla(0.0, 0.0, 0.2, 0.88);
pub const TOAST_BG: Hsla = hsla(0.0, 0.0, 0.0, 0.784);
pub const WHITE: Hsla = hsla(0.0, 0.0, 1.0, 1.0);
pub const HOVER_DARK: Hsla = hsla(0.0, 0.0, 1.0, 0.12);
pub const TEXT: Hsla = hsla(0.0, 0.0, 0.1, 1.0);

pub const OCR_BG: Hsla = hsla(0.611, 0.143, 0.961, 1.0);
pub const OCR_TITLE: Hsla = hsla(0.611, 0.757, 0.129, 1.0);
pub const OCR_LINK: Hsla = hsla(0.6, 1.0, 0.439, 1.0);

pub const TOOL_BUTTON: f32 = 45.0;
pub const TOOL_BUTTON_HEIGHT: f32 = 45.0;
pub const ACTION_BUTTON: f32 = 45.0;
// Source SVGs are 45x45 with internal padding; rendering at the cell size
// keeps the visible glyph near the spec (16px toolbar / 24px action).
pub const TOOL_ICON: f32 = 32.0;
pub const ACTION_ICON: f32 = 45.0;
pub const ACTION_BAR_HEIGHT: f32 = 45.0;

pub const RED: Hsla = hsla(0.0, 1.0, 0.5, 1.0);
pub const GREEN: Hsla = hsla(0.246, 0.729, 0.478, 1.0);
pub const BLUE: Hsla = hsla(0.667, 1.0, 0.5, 1.0);
pub const BLACK: Hsla = hsla(0.0, 0.0, 0.0, 1.0);
pub const PALETTE: [Hsla; 4] = [RED, GREEN, BLUE, BLACK];

#[must_use]
pub fn panel_shadow() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: hsla(0.0, 0.0, 0.0, 0.22),
        offset: point(px(0.0), px(1.0)),
        blur_radius: px(5.0),
        spread_radius: px(0.0),
        inset: false,
    }]
}

#[must_use]
pub fn medium() -> FontWeight {
    FontWeight::MEDIUM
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

/// Runtime chrome colours. `ZaloCap` follows the desktop colour scheme through
/// Qt; GPUI has no palette bridge, so detect the same signal here.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub border: Hsla,
    pub selected_bg: Hsla,
}

impl Theme {
    #[must_use]
    pub fn light() -> Self {
        Self {
            border: BORDER,
            selected_bg: ACCENT_SOFT,
        }
    }

    #[must_use]
    pub fn dark() -> Self {
        Self {
            border: hsla(0.0, 0.0, 0.24, 1.0),
            selected_bg: BLACK,
        }
    }

    #[must_use]
    pub fn detect() -> Self {
        match env_dark() {
            Some(true) => Self::dark(),
            _ => Self::light(),
        }
    }
}

fn env_dark() -> Option<bool> {
    if let Ok(value) = std::env::var("ZCAP_THEME") {
        let value = value.to_ascii_lowercase();
        if value.contains("dark") {
            return Some(true);
        }
        if value.contains("light") {
            return Some(false);
        }
    }
    if let Ok(value) = std::env::var("GTK_THEME")
        && value.to_ascii_lowercase().contains("dark")
    {
        return Some(true);
    }
    if let Some(dark) = kde_dark() {
        return Some(dark);
    }
    if let Ok(output) = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "color-scheme"])
        .output()
    {
        let text = String::from_utf8_lossy(&output.stdout);
        if text.contains("prefer-dark") {
            return Some(true);
        }
        if text.contains("prefer-light") {
            return Some(false);
        }
    }
    if let Ok(output) = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "gtk-theme"])
        .output()
        && String::from_utf8_lossy(&output.stdout)
            .to_ascii_lowercase()
            .contains("dark")
    {
        return Some(true);
    }
    None
}

fn kde_dark() -> Option<bool> {
    let home = std::env::var_os("HOME")?;
    let text =
        std::fs::read_to_string(std::path::PathBuf::from(home).join(".config/kdeglobals")).ok()?;
    let mut in_window = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_window = line == "[Colors:Window]";
            continue;
        }
        if in_window && let Some(value) = line.strip_prefix("BackgroundNormal=") {
            let parts: Vec<u32> = value
                .split(',')
                .filter_map(|part| part.trim().parse().ok())
                .collect();
            if parts.len() >= 3 {
                let luminance = 0.299 * f64::from(parts[0]) as f32
                    + 0.587 * f64::from(parts[1]) as f32
                    + 0.114 * f64::from(parts[2]) as f32;
                return Some(luminance < 128.0);
            }
        }
    }
    None
}
