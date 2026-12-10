//! Overall window sizes taken from `spec/zcall-js-plugin-ui-spec.md` §4.1.
//!
//! Only the outer frame dimensions live here. Button positions, styles and
//! interaction flows inside the client area stay with the Darwin specification
//! (`spec/zcall-darwin-ui-spec.md`) and are never copied from the JS spec.
//!
//! The JS table defines these surfaces:
//!
//! - `CALL-WIN-VOICE`   450 × 672, fixed size.
//! - `CALL-WIN-VIDEO`   640 × 400, resizable, minimum 560 × 350.
//! - `CALL-WIN-COMPACT` 320 × 230, fixed size.
//! - `IN-WINDOW`        344 × 232 (voice / cannot answer) or 344 × 290
//!   (video with an answer button), from `Hn = 232 + 58 × V × A`.
//!
//! The fullscreen surface uses the work area supplied by the desktop
//! environment and therefore has no fixed constant.

use egui::{vec2, Vec2};

/// `IN-WINDOW` width (JS spec §3.1).
pub const INCOMING_WIDTH: f32 = 344.0;
/// `IN-WINDOW` height when the notice has no video answer button.
pub const INCOMING_HEIGHT: f32 = 232.0;
/// `IN-WINDOW` height when the notice has video and can be answered.
pub const INCOMING_HEIGHT_VIDEO: f32 = 290.0;

/// `CALL-WIN-VOICE` width (JS spec §4.1).
pub const VOICE_WIDTH: f32 = 450.0;
/// `CALL-WIN-VOICE` height (JS spec §4.1).
pub const VOICE_HEIGHT: f32 = 672.0;

/// `CALL-WIN-VIDEO` default width (JS spec §4.1).
pub const VIDEO_WIDTH: f32 = 640.0;
/// `CALL-WIN-VIDEO` default height (JS spec §4.1).
pub const VIDEO_HEIGHT: f32 = 400.0;
/// `CALL-WIN-VIDEO` minimum width.
pub const VIDEO_MIN_WIDTH: f32 = 560.0;
/// `CALL-WIN-VIDEO` minimum height.
pub const VIDEO_MIN_HEIGHT: f32 = 350.0;

/// `CALL-WIN-COMPACT` width (JS spec §4.1).
pub const COMPACT_WIDTH: f32 = 320.0;
/// `CALL-WIN-COMPACT` height (JS spec §4.1).
pub const COMPACT_HEIGHT: f32 = 230.0;

/// `IN-WINDOW`: `Hn = 232 + 58 × V × A`, collapsed to the two outer sizes.
#[must_use]
pub fn incoming(video: bool, no_answer: bool) -> Vec2 {
    let height = if video && !no_answer {
        INCOMING_HEIGHT_VIDEO
    } else {
        INCOMING_HEIGHT
    };
    vec2(INCOMING_WIDTH, height)
}

/// `CALL-WIN-VOICE` client size.
#[must_use]
pub fn voice() -> Vec2 {
    vec2(VOICE_WIDTH, VOICE_HEIGHT)
}

/// `CALL-WIN-VIDEO` default client size.
#[must_use]
pub fn video() -> Vec2 {
    vec2(VIDEO_WIDTH, VIDEO_HEIGHT)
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
    fn incoming_heights_follow_the_js_formula() {
        assert_eq!(incoming(false, false), vec2(344.0, 232.0));
        assert_eq!(incoming(true, false), vec2(344.0, 290.0));
        assert_eq!(incoming(true, true), vec2(344.0, 232.0));
        assert_eq!(incoming(false, true), vec2(344.0, 232.0));
    }

    #[test]
    fn call_surfaces_match_the_js_spec() {
        assert_eq!(voice(), vec2(450.0, 672.0));
        assert_eq!(video(), vec2(640.0, 400.0));
        assert_eq!(video_minimum(), vec2(560.0, 350.0));
        assert_eq!(compact(), vec2(320.0, 230.0));
    }
}
