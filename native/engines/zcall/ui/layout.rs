//! Geometry from section 3 of `spec/zcall-darwin-ui-spec.md`.
//!
//! Every function here is allocation-free: the render loop only copies these
//! values onto the stack.

use egui::{pos2, vec2, Pos2, Rect, Vec2};

use crate::gui::theme;

pub const GAP: f32 = crate::gui::theme::G2;
pub const CELL_RATIO: f32 = 1.7;
pub const THUMB_RATIO: f32 = 437.0 / 285.0;
pub const COLUMN_SHARE: f32 = 437.0 / 1996.0;
pub const THUMB_GAP: f32 = crate::gui::theme::G0;
pub const COLUMN_GAP: f32 = crate::gui::theme::G1;
pub const COLUMN_RIGHT: f32 = 2.0;

#[must_use]
pub fn clamp(value: f32, min: f32, max: f32) -> f32 {
    value.max(min).min(max)
}

/// Incoming notice: 344 wide; 291 with video, 232 for voice or "answer without camera".
#[must_use]
pub fn incoming_size(video: bool, no_answer: bool) -> Vec2 {
    vec2(344.0, if video && !no_answer { 291.0 } else { 232.0 })
}

#[must_use]
pub fn incoming_pos(screen: Vec2) -> Pos2 {
    pos2(
        clamp(
            screen.x - 344.0 - 10.0,
            8.0,
            (screen.x - 344.0 - 8.0).max(8.0),
        ),
        10.0,
    )
}

/// Default 1:1 video window from `3.2`, with the documented 500x300 minimum.
#[must_use]
pub fn video_size(screen: Vec2) -> Vec2 {
    let w0 = (screen.x / 2.0).max(600.0);
    let h0 = 9.0 * w0 / 16.0;
    let w = w0.min(screen.x - 48.0).max(500.0);
    let h = h0.min(screen.y - 96.0).max(300.0);
    vec2(w, h)
}

#[must_use]
pub fn voice_size(screen: Vec2) -> Vec2 {
    let height = clamp(screen.y.min(610.0) - 60.0, 420.0, screen.y - 16.0);
    vec2(448.0, height)
}

#[must_use]
pub fn centered(size: Vec2, screen: Vec2) -> Pos2 {
    pos2(
        ((screen.x - size.x) / 2.0).max(0.0),
        ((screen.y - size.y) / 2.0).max(0.0),
    )
}

#[must_use]
pub fn compact_size() -> Vec2 {
    vec2(300.0, 264.0)
}

#[must_use]
pub fn compact_pos(screen: Vec2) -> Pos2 {
    pos2(
        clamp(
            screen.x - 339.0,
            8.0,
            (screen.x - compact_size().x - 8.0).max(8.0),
        ),
        clamp(64.0, 8.0, (screen.y - compact_size().y - 8.0).max(8.0)),
    )
}

/// Bottom control bar starts at `H - 50`; the button row at `H - 45`.
#[must_use]
pub fn bar_y(size: Vec2) -> f32 {
    size.y - 50.0
}

#[must_use]
pub fn button_row_y(size: Vec2) -> f32 {
    size.y - 45.0
}

/// `xc` is clamped to keep the central cluster away from the edge clusters.
#[must_use]
pub fn center_x(width: f32) -> f32 {
    clamp(width / 2.0, 208.0, (width - 208.0).max(208.0))
}

/// The six positions of the always-present centre cluster and right cluster.
#[must_use]
pub fn bar_button_pos(width: f32, height: f32) -> BarPositions {
    let xc = center_x(width);
    BarPositions {
        share: pos2(5.0, button_row_y(vec2(width, height))),
        invite: pos2(49.0, button_row_y(vec2(width, height))),
        add: pos2(93.0, button_row_y(vec2(width, height))),
        speaker: pos2(xc - 100.0, button_row_y(vec2(width, height))),
        speaker_drop: pos2(xc - 60.0, height - 44.0),
        end: pos2(xc - 20.0, button_row_y(vec2(width, height))),
        mic: pos2(xc + 20.0, button_row_y(vec2(width, height))),
        mic_drop: pos2(xc + 60.0, height - 44.0),
        layout: pos2(width - 145.0, button_row_y(vec2(width, height))),
        camera: pos2(width - 195.0, button_row_y(vec2(width, height))),
        more: pos2(width - 245.0, button_row_y(vec2(width, height))),
        fullscreen: pos2(width - 95.0, button_row_y(vec2(width, height))),
        settings: pos2(width - 45.0, button_row_y(vec2(width, height))),
    }
}

#[derive(Clone, Copy, Debug)]
pub struct BarPositions {
    pub share: Pos2,
    pub invite: Pos2,
    pub add: Pos2,
    pub speaker: Pos2,
    pub speaker_drop: Pos2,
    pub end: Pos2,
    pub mic: Pos2,
    pub mic_drop: Pos2,
    pub layout: Pos2,
    pub camera: Pos2,
    pub more: Pos2,
    pub fullscreen: Pos2,
    pub settings: Pos2,
}

/// Bottom bar hides the left tools below 720 px and the layout tool below 560.
#[must_use]
pub fn show_left_tools(width: f32) -> bool {
    width >= 720.0
}

/// Radius of a circular control; 36 below 560 px, otherwise 40.
#[must_use]
pub fn tool_size(width: f32) -> f32 {
    if width < 560.0 {
        36.0
    } else {
        40.0
    }
}

/// Grid layout for a group call (`3.9`).
#[derive(Clone, Copy, Debug, Default)]
pub struct GridLayout {
    pub cols: usize,
    pub rows: usize,
    pub cell_w: f32,
    pub cell_h: f32,
    pub origin_x: f32,
    pub origin_y: f32,
    pub valid: bool,
}

#[must_use]
pub fn grid_layout(n: usize, width: f32, height: f32) -> GridLayout {
    if n == 0 {
        return GridLayout::default();
    }
    if n == 1 {
        return GridLayout {
            cols: 1,
            rows: 1,
            cell_w: (width - 16.0).max(1.0),
            cell_h: (height - 16.0).max(1.0),
            origin_x: 8.0,
            origin_y: 8.0,
            valid: true,
        };
    }
    let mut best = GridLayout::default();
    let mut best_w = 0.0_f32;
    for cols in 1..=n {
        let rows = n.div_ceil(cols);
        let wt = (width - (theme::f32_of(cols) + 1.0) * GAP) / theme::f32_of(cols);
        let ht = (height - (theme::f32_of(rows) + 1.0) * GAP) / theme::f32_of(rows);
        let tw = wt.min(CELL_RATIO * ht);
        let th = tw / CELL_RATIO;
        let valid =
            theme::f32_of(rows) * th + (theme::f32_of(rows) + 1.0) * GAP <= height && tw > 0.0;
        if valid && tw > best_w + 0.5 {
            best_w = tw;
            let used_w = theme::f32_of(cols) * tw + (theme::f32_of(cols) - 1.0) * GAP;
            let used_h = theme::f32_of(rows) * th + (theme::f32_of(rows) - 1.0) * GAP;
            best = GridLayout {
                cols,
                rows,
                cell_w: tw,
                cell_h: th,
                origin_x: (width - used_w) / 2.0,
                origin_y: (height - used_h) / 2.0,
                valid: true,
            };
        }
    }
    if !best.valid {
        best = GridLayout {
            cols: 1,
            rows: n,
            cell_w: (width - 2.0 * GAP).max(1.0),
            cell_h: ((height - (theme::f32_of(n) + 1.0) * GAP) / theme::f32_of(n)).max(1.0),
            origin_x: GAP,
            origin_y: GAP,
            valid: true,
        };
    }
    best
}

#[must_use]
pub fn grid_cell(layout: &GridLayout, index: usize) -> Rect {
    let col = index.checked_rem(layout.cols).unwrap_or(0);
    let row = index.checked_div(layout.cols).unwrap_or(0);
    let x = layout.origin_x + theme::f32_of(col) * (layout.cell_w + GAP);
    let y = layout.origin_y + theme::f32_of(row) * (layout.cell_h + GAP);
    Rect::from_min_size(pos2(x, y), vec2(layout.cell_w, layout.cell_h))
}

/// Conference layout from Zalo for macOS: one large view and a column of thumbnails.
#[derive(Clone, Copy, Debug)]
pub struct ConferenceLayout {
    pub main: Rect,
    pub column_x: f32,
    pub column_w: f32,
    pub thumb_w: f32,
    pub thumb_h: f32,
    pub valid: bool,
}

#[must_use]
pub fn conference_layout(rest: usize, width: f32, height: f32) -> ConferenceLayout {
    if rest == 0 {
        return ConferenceLayout {
            main: Rect::from_min_size(Pos2::ZERO, vec2(width, height)),
            column_x: width,
            column_w: 0.0,
            thumb_w: 0.0,
            thumb_h: 0.0,
            valid: true,
        };
    }
    let column_w = (width * COLUMN_SHARE).clamp(150.0, 320.0);
    let mut thumb_w = column_w;
    let mut thumb_h = column_w / THUMB_RATIO;
    let need = theme::f32_of(rest) * thumb_h + (theme::f32_of(rest) - 1.0) * THUMB_GAP;
    if need > height {
        thumb_h = (height - (theme::f32_of(rest) - 1.0) * THUMB_GAP) / theme::f32_of(rest);
        thumb_w = thumb_h * THUMB_RATIO;
    }
    let column_x = width - COLUMN_RIGHT - column_w;
    ConferenceLayout {
        main: Rect::from_min_size(Pos2::ZERO, vec2((column_x - COLUMN_GAP).max(1.0), height)),
        column_x,
        column_w,
        thumb_w,
        thumb_h,
        valid: true,
    }
}

#[must_use]
pub fn conference_thumb(layout: &ConferenceLayout, index: usize) -> Rect {
    let x = layout.column_x + (layout.column_w - layout.thumb_w) / 2.0;
    let y = theme::f32_of(index) * (layout.thumb_h + THUMB_GAP);
    Rect::from_min_size(pos2(x, y), vec2(layout.thumb_w, layout.thumb_h))
}

/// Floating menu (`3.10`): 220 wide, 30 per item plus 12.
#[must_use]
pub fn menu_pos(anchor: Pos2, width: f32, height: f32, screen: Vec2) -> Pos2 {
    let x = clamp(anchor.x, 8.0, (screen.x - width - 8.0).max(8.0));
    let y = clamp(anchor.y, 8.0, (screen.y - height - 8.0).max(8.0));
    pos2(x, y)
}

#[must_use]
pub fn dialog_pos(size: Vec2, screen: Vec2) -> Pos2 {
    pos2(
        ((screen.x - size.x) / 2.0).max(8.0),
        ((screen.y - size.y) / 2.0).max(8.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_window_matches_the_960x540_reference_on_a_1080p_screen() {
        assert_eq!(video_size(vec2(1920.0, 1080.0)), vec2(960.0, 540.0));
    }

    #[test]
    fn voice_window_matches_the_448x550_reference() {
        assert_eq!(voice_size(vec2(1920.0, 1080.0)), vec2(448.0, 550.0));
    }

    #[test]
    fn incoming_notice_uses_the_right_height_and_corner() {
        assert_eq!(incoming_size(true, false), vec2(344.0, 291.0));
        assert_eq!(incoming_size(true, true), vec2(344.0, 232.0));
        assert_eq!(incoming_pos(vec2(1920.0, 1080.0)), pos2(1566.0, 10.0));
    }

    #[test]
    fn grid_uses_the_largest_cell_and_centres_it() {
        let layout = grid_layout(4, 960.0, 490.0);
        assert!(layout.valid);
        assert_eq!(layout.cols, 2);
        assert_eq!(layout.rows, 2);
        let first = grid_cell(&layout, 0);
        let last = grid_cell(&layout, 3);
        assert!(first.width() > 0.0);
        assert!((first.center().x - (960.0 - last.center().x)).abs() < 0.01);
    }

    #[test]
    fn compact_window_sits_at_the_top_right() {
        assert_eq!(compact_pos(vec2(1920.0, 1080.0)), pos2(1581.0, 64.0));
    }

    #[test]
    fn bar_centre_cluster_is_clamped() {
        assert_eq!(center_x(960.0), 480.0);
        assert_eq!(center_x(300.0), 208.0);
    }
}
