//! Overall call window sizes from `spec/zcall-darwin-ui-spec.md`.
//!
//! The Darwin specification defines the reference content sizes:
//!
//! - `CALL-WIN-VIDEO`: 960 × 540 on a 1920 × 1080 work area, following
//!   `W0 = max(Xmax ÷ 2, 600)`, `H0 = 9 × W0 ÷ 16`, limited by `Xmax − 48`
//!   and `Ymax − 96`; minimum 500 × 300.
//! - `CALL-WIN-VOICE`: keeps the legacy JavaScript plugin size, 450 × 672,
//!   because the voice layout is drawn from that surface.
//! - `IN-WINDOW`: 344 × 291 with a video answer, 344 × 232 otherwise.
//! - `CALL-WIN-COMPACT`: 300 × 264.
//!
//! Button placement and interaction stay in the other UI modules; only the
//! outer client sizes live here. Fullscreen uses the desktop work area.

use egui::{vec2, Vec2};

/// `IN-WINDOW` width (Darwin spec §3.7).
pub const INCOMING_WIDTH: f32 = 344.0;
/// `IN-WINDOW` height for a voice notice.
pub const INCOMING_HEIGHT: f32 = 232.0;
/// `IN-WINDOW` height when the notice offers a video answer.
pub const INCOMING_HEIGHT_VIDEO: f32 = 291.0;

/// `CALL-WIN-VOICE` width from the legacy JavaScript plugin.
pub const VOICE_WIDTH: f32 = 450.0;
/// `CALL-WIN-VOICE` height from the legacy JavaScript plugin.
pub const VOICE_HEIGHT: f32 = 672.0;

/// `CALL-WIN-VIDEO` reference width on a 1920 × 1080 work area.
pub const VIDEO_WIDTH: f32 = 960.0;
/// `CALL-WIN-VIDEO` reference height on a 1920 × 1080 work area.
pub const VIDEO_HEIGHT: f32 = 540.0;
/// `CALL-WIN-VIDEO` minimum width.
pub const VIDEO_MIN_WIDTH: f32 = 500.0;
/// `CALL-WIN-VIDEO` minimum height.
pub const VIDEO_MIN_HEIGHT: f32 = 300.0;

/// `CALL-WIN-COMPACT` width (Darwin spec §1.1).
pub const COMPACT_WIDTH: f32 = 300.0;
/// `CALL-WIN-COMPACT` height (Darwin spec §1.1).
pub const COMPACT_HEIGHT: f32 = 264.0;

/// `IN-WINDOW`: 344 × 291 for a video notice, 344 × 232 otherwise.
#[must_use]
pub fn incoming(video: bool, no_answer: bool) -> Vec2 {
    let height = if video && !no_answer {
        INCOMING_HEIGHT_VIDEO
    } else {
        INCOMING_HEIGHT
    };
    vec2(INCOMING_WIDTH, height)
}

/// `CALL-WIN-VOICE` reference client size.
#[must_use]
pub fn voice() -> Vec2 {
    vec2(VOICE_WIDTH, VOICE_HEIGHT)
}

/// `CALL-WIN-VOICE` client size. The legacy voice surface is fixed.
#[must_use]
pub fn voice_for_screen(_screen: Vec2) -> Vec2 {
    voice()
}

/// `CALL-WIN-VIDEO` reference client size.
#[must_use]
pub fn video() -> Vec2 {
    vec2(VIDEO_WIDTH, VIDEO_HEIGHT)
}

/// `CALL-WIN-VIDEO` client size for the current work area.
#[must_use]
pub fn video_for_screen(screen: Vec2) -> Vec2 {
    let width0 = (screen.x / 2.0).max(600.0);
    let height0 = width0 * 9.0 / 16.0;
    let width = width0.min((screen.x - 48.0).max(VIDEO_MIN_WIDTH));
    let height = height0.min((screen.y - 96.0).max(VIDEO_MIN_HEIGHT));
    vec2(
        width.max(VIDEO_MIN_WIDTH).round(),
        height.max(VIDEO_MIN_HEIGHT).round(),
    )
}

/// `CALL-WIN-VIDEO` minimum client size.
#[must_use]
pub fn video_minimum() -> Vec2 {
    vec2(VIDEO_MIN_WIDTH, VIDEO_MIN_HEIGHT)
}

/// `CALL-WIN-COMPACT` client size.
#[must_use]
pub fn compact() -> Vec2 {
    vec2(COMPACT_WIDTH, COMPACT_HEIGHT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incoming_heights_follow_the_darwin_spec() {
        assert_eq!(incoming(false, false), vec2(344.0, 232.0));
        assert_eq!(incoming(true, false), vec2(344.0, 291.0));
        assert_eq!(incoming(true, true), vec2(344.0, 232.0));
        assert_eq!(incoming(false, true), vec2(344.0, 232.0));
    }

    #[test]
    fn call_surfaces_match_the_darwin_spec() {
        assert_eq!(voice(), vec2(450.0, 672.0));
        assert_eq!(voice_for_screen(vec2(1920.0, 1080.0)), vec2(450.0, 672.0));
        assert_eq!(video(), vec2(960.0, 540.0));
        assert_eq!(video_for_screen(vec2(1920.0, 1080.0)), vec2(960.0, 540.0));
        assert_eq!(video_minimum(), vec2(500.0, 300.0));
        assert_eq!(compact(), vec2(300.0, 264.0));
    }
}
