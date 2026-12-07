//! Colours, typography, spacing and state styling from `spec/zcall-darwin-ui-spec.md`.

use std::sync::{Arc, OnceLock};

use egui::{Color32, FontFamily, FontId};

// C0..C22 from the specification's colour table.
pub const C0: Color32 = Color32::from_rgb(0x1A, 0x1A, 0x1A);
pub const C1: Color32 = Color32::from_rgb(0x0A, 0x0A, 0x0A);
pub const C2: Color32 = Color32::from_rgb(0x00, 0x00, 0x00);
pub const C3: Color32 = Color32::from_rgb(0x00, 0x68, 0xFF);
pub const C4: Color32 = Color32::from_rgb(0x00, 0x4B, 0xB9);
pub const C5: Color32 = Color32::from_rgb(0x39, 0x89, 0xFF);
pub const C6: Color32 = Color32::from_rgb(0xE5, 0xEF, 0xFF);
pub const C7: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);
pub const C8: Color32 = Color32::from_rgb(0xAB, 0xB4, 0xBC);
pub const C9: Color32 = Color32::from_rgb(0xDB, 0x34, 0x2E);
pub const C10: Color32 = Color32::from_rgb(0xE2, 0x61, 0x5D);
pub const C11: Color32 = Color32::from_rgb(0x15, 0xA8, 0x5F);
pub const C12: Color32 = Color32::from_rgb(0xF5, 0xA6, 0x23);
pub const C13: Color32 = Color32::from_rgb(0xE1, 0xE4, 0xEA);
pub const C14: Color32 = Color32::from_rgb(0xF4, 0xF5, 0xF7);
pub const C15: Color32 = Color32::from_rgb(0x1A, 0x1A, 0x1A);
pub const C16: Color32 = Color32::from_rgb(0x00, 0x00, 0x00);
pub const C17: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 40);
pub const C18: Color32 = Color32::from_rgba_premultiplied(255, 255, 255, 128);
pub const C19: Color32 = Color32::from_rgba_premultiplied(255, 255, 255, 31);
pub const C20: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 64);
pub const C21: Color32 = Color32::from_rgb(0xFC, 0xEE, 0xEC);
pub const C22: Color32 = Color32::from_rgb(0xEB, 0xFB, 0xF2);

pub const DARK_TEXT: Color32 = Color32::from_rgb(0x05, 0x0A, 0x19);
pub const DARK_TEXT_2: Color32 = Color32::from_rgb(0x00, 0x1A, 0x33);

// Spacing (G0..G5) and corner radii (R0..R4).
pub const G0: f32 = 4.0;
pub const G1: f32 = 8.0;
pub const G2: f32 = 10.0;
pub const G3: f32 = 12.0;
pub const G4: f32 = 16.0;
pub const G5: f32 = 24.0;
pub const R0: f32 = 4.0;
pub const R1: f32 = 8.0;
pub const R2: f32 = 12.0;
pub const R3: f32 = 20.0;
pub const R4: f32 = 24.0;

/// The `semibold` family is installed from `assets/fonts/ZaloSegoeUI-Semibold.ttf`.
static SEMIBOLD: OnceLock<Arc<str>> = OnceLock::new();

pub fn semibold_family_name() -> Arc<str> {
    Arc::clone(SEMIBOLD.get_or_init(|| Arc::from("semibold")))
}

/// Converts an index/dimension to `f32` without a lossy direct `as` cast.
#[must_use]
pub fn f32_of(value: usize) -> f32 {
    f32::from(u16::try_from(value).unwrap_or(u16::MAX))
}

#[must_use]
pub fn font_regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

#[must_use]
pub fn font_semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(semibold_family_name()))
}

/// T0: 19/24, 600.
#[must_use]
pub fn t0() -> FontId {
    font_semibold(19.0)
}

/// T1: 18/24, 600.
#[must_use]
pub fn t1() -> FontId {
    font_semibold(18.0)
}

/// T2: 16/22, 600.
#[must_use]
pub fn t2() -> FontId {
    font_semibold(16.0)
}

/// T3: 14/20, 400.
#[must_use]
pub fn t3() -> FontId {
    font_regular(14.0)
}

/// T4: 13/18, 400.
#[must_use]
pub fn t4() -> FontId {
    font_regular(13.0)
}

/// T5: 12/16, 600.
#[must_use]
pub fn t5() -> FontId {
    font_semibold(12.0)
}

/// T6: 14/20, 600.
#[must_use]
pub fn t6() -> FontId {
    font_semibold(14.0)
}

/// Hover state S1: brighten by roughly 10%.
#[must_use]
pub fn hover(color: Color32) -> Color32 {
    color.gamma_multiply(1.10)
}

/// Pressed state S2: darken by 20%.
#[must_use]
pub fn pressed(color: Color32) -> Color32 {
    color.gamma_multiply(0.80)
}

/// Disabled state S4: 45% opacity.
#[must_use]
pub fn disabled(color: Color32) -> Color32 {
    color.gamma_multiply(0.45)
}

/// Formats an elapsed duration as `mm:ss` or `h:mm:ss` into a stack buffer.
///
/// Returns the used length; callers turn it into `&str` with `from_utf8`.
pub fn format_elapsed(elapsed_ms: u64, out: &mut [u8; 16]) -> usize {
    let total = elapsed_ms / 1000;
    let hours = total / 3600;
    let minutes = (total / 60) % 60;
    let seconds = total % 60;
    let mut index = 0;
    if hours > 0 {
        index += write_u64(hours, &mut out[index..]);
        out[index] = b':';
        index += 1;
    }
    index += write_two(minutes, &mut out[index..]);
    out[index] = b':';
    index += 1;
    index += write_two(seconds, &mut out[index..]);
    index
}

/// Formats a network rate in kbit/s into a fixed stack buffer (`12.3 Mbps`).
pub fn format_kbps(kbps: u32, out: &mut [u8; 16]) -> usize {
    if kbps >= 1000 {
        let whole = kbps / 1000;
        let tenth = (kbps % 1000) / 100;
        let mut index = write_u64(u64::from(whole), out);
        out[index] = b'.';
        index += 1;
        index += write_u64(u64::from(tenth), &mut out[index..]);
        for byte in b" Mbps" {
            out[index] = *byte;
            index += 1;
        }
        index
    } else {
        let mut index = write_u64(u64::from(kbps), out);
        for byte in b" kbps" {
            out[index] = *byte;
            index += 1;
        }
        index
    }
}

fn write_two(value: u64, out: &mut [u8]) -> usize {
    out[0] = b'0' + u8::try_from((value / 10) % 10).unwrap_or(0);
    out[1] = b'0' + u8::try_from(value % 10).unwrap_or(0);
    2
}

fn write_u64(mut value: u64, out: &mut [u8]) -> usize {
    if value == 0 {
        out[0] = b'0';
        return 1;
    }
    let mut digits = [0u8; 20];
    let mut count = 0;
    while value > 0 {
        digits[count] = b'0' + u8::try_from(value % 10).unwrap_or(0);
        value /= 10;
        count += 1;
    }
    for index in 0..count {
        out[index] = digits[count - 1 - index];
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(buffer: &[u8], len: usize) -> &str {
        std::str::from_utf8(&buffer[..len]).unwrap_or("")
    }

    #[test]
    fn formats_call_timers_without_allocating() {
        let mut buffer = [0u8; 16];
        let len = format_elapsed(0, &mut buffer);
        assert_eq!(text(&buffer, len), "00:00");
        let len = format_elapsed(65_000, &mut buffer);
        assert_eq!(text(&buffer, len), "01:05");
        let len = format_elapsed(3_725_000, &mut buffer);
        assert_eq!(text(&buffer, len), "1:02:05");
    }

    #[test]
    fn formats_network_rates_into_sixteen_bytes() {
        let mut buffer = [0u8; 16];
        let len = format_kbps(950, &mut buffer);
        assert_eq!(text(&buffer, len), "950 kbps");
        let len = format_kbps(12_300, &mut buffer);
        assert_eq!(text(&buffer, len), "12.3 Mbps");
    }
}
