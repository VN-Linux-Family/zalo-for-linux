use egui::{pos2, vec2, Pos2, Rect, Vec2};

use crate::ui::{theme, window};

pub const GAP: f32 = 4.0;
pub const CELL_RATIO: f32 = 820.0 / 482.0;
pub const THUMB_RATIO: f32 = 437.0 / 285.0;
pub const COLUMN_SHARE: f32 = 437.0 / 1996.0;
pub const THUMB_GAP: f32 = crate::ui::theme::G0;
pub const COLUMN_GAP: f32 = crate::ui::theme::G1;
pub const COLUMN_RIGHT: f32 = 2.0;

/// Incoming notice anchors at the top-right: `x = Xmax - 344 - 10`, `y = 10`.
#[must_use]
pub fn incoming_pos(screen: Vec2) -> Pos2 {
    window::snap_pos(pos2(
        window::clamp(screen.x - 344.0 - 10.0, 8.0, screen.x - 344.0 - 8.0),
        10.0,
    ))
}

#[must_use]
pub fn centered(size: Vec2, screen: Vec2) -> Pos2 {
    window::snap_pos(pos2((screen.x - size.x) / 2.0, (screen.y - size.y) / 2.0))
}

#[must_use]
pub fn compact_pos(screen: Vec2) -> Pos2 {
    window::snap_pos(pos2(
        window::clamp(screen.x - 339.0, 8.0, screen.x - 300.0 - 8.0),
        window::clamp(64.0, 8.0, screen.y - 264.0 - 8.0),
    ))
}

/// Bottom control bar starts at `H - 50`; the button row at `H - 45`.
#[must_use]
pub fn bar_y(size: Vec2) -> f32 {
    (size.y - 50.0).round()
}

#[must_use]
pub fn button_row_y(size: Vec2) -> f32 {
    (size.y - 45.0).round()
}

/// Drop-down buttons sit one pixel lower than the main row (`ydrop`).
#[must_use]
pub fn button_drop_y(size: Vec2) -> f32 {
    (size.y - 44.0).round()
}

/// `xc` is clamped to keep the central cluster away from the edge clusters.
#[must_use]
pub fn center_x(width: f32) -> f32 {
    window::clamp(width / 2.0, 208.0, (width - 208.0).max(208.0)).round()
}

/// Positions from the Darwin specification, re-anchored to the JavaScript
/// window frame: speaker/camera and microphone pills in the centre, the end
/// button between them, share and invite on the left and layout/full-screen/
/// settings on the right.
#[must_use]
pub fn bar_button_pos(width: f32, height: f32) -> BarPositions {
    let xc = center_x(width);
    let ybtn = button_row_y(vec2(width, height));
    let ydrop = button_drop_y(vec2(width, height));
    BarPositions {
        share: window::snap_pos(pos2(5.0, ybtn)),
        invite: window::snap_pos(pos2(49.0, ybtn)),
        camera: window::snap_pos(pos2(xc - 124.0, ybtn)),
        camera_drop: window::snap_pos(pos2(xc - 84.0, ydrop)),
        end: window::snap_pos(pos2(xc - 20.0, ybtn)),
        mic: window::snap_pos(pos2(xc + 44.0, ybtn)),
        mic_drop: window::snap_pos(pos2(xc + 84.0, ydrop)),
        fullscreen: window::snap_pos(pos2(width - 141.0, ybtn)),
        fullscreen_alone: window::snap_pos(pos2(width - 93.0, ybtn)),
        layout: window::snap_pos(pos2(width - 93.0, ybtn)),
        settings: window::snap_pos(pos2(width - 45.0, ybtn)),
    }
}

#[derive(Clone, Copy, Debug)]
pub struct BarPositions {
    pub share: Pos2,
    pub invite: Pos2,
    pub camera: Pos2,
    pub camera_drop: Pos2,
    pub end: Pos2,
    pub mic: Pos2,
    pub mic_drop: Pos2,
    pub fullscreen: Pos2,
    pub fullscreen_alone: Pos2,
    pub layout: Pos2,
    pub settings: Pos2,
}

/// Radius of a circular control.
#[must_use]
pub fn tool_size(_width: f32) -> f32 {
    40.0
}

/// Grid layout for a group call (`6.9`).
#[derive(Clone, Copy, Debug, Default)]
pub struct GridLayout {
    pub cols: usize,
    pub rows: usize,
    pub cell_w: f32,
    pub cell_h: f32,
    pub origin_x: f32,
    pub origin_y: f32,
    pub count: usize,
    pub stage_w: f32,
    pub valid: bool,
}

#[must_use]
pub fn grid_layout(n: usize, width: f32, height: f32) -> GridLayout {
    if n == 0 {
        return GridLayout::default();
    }
    let mut best = GridLayout::default();
    let mut best_w = 0.0_f32;
    for cols in 1..=n {
        let rows = n.div_ceil(cols);
        let wt = (width - theme::f32_of(cols - 1) * GAP) / theme::f32_of(cols);
        let ht = (height - theme::f32_of(rows - 1) * GAP) / theme::f32_of(rows);
        let tw = wt.min(CELL_RATIO * ht);
        if tw > 0.0 && tw > best_w + 0.5 {
            let th = tw / CELL_RATIO;
            let used_w = theme::f32_of(cols) * tw + theme::f32_of(cols - 1) * GAP;
            let used_h = theme::f32_of(rows) * th + theme::f32_of(rows - 1) * GAP;
            best = GridLayout {
                cols,
                rows,
                cell_w: tw,
                cell_h: th,
                origin_x: (width - used_w) / 2.0,
                origin_y: (height - used_h) / 2.0,
                count: n,
                stage_w: width,
                valid: true,
            };
            best_w = tw;
        }
    }
    if !best.valid {
        best = GridLayout {
            cols: 1,
            rows: n,
            cell_w: width.max(1.0),
            cell_h: ((height - theme::f32_of(n.saturating_sub(1)) * GAP) / theme::f32_of(n))
                .max(1.0),
            origin_x: 0.0,
            origin_y: 0.0,
            count: n,
            stage_w: width,
            valid: true,
        };
    }
    let size = window::snap_size(vec2(best.cell_w, best.cell_h));
    let used_w = theme::f32_of(best.cols) * size.x + theme::f32_of(best.cols - 1) * GAP;
    let used_h = theme::f32_of(best.rows) * size.y + theme::f32_of(best.rows - 1) * GAP;
    best.cell_w = size.x;
    best.cell_h = size.y;
    best.origin_x = window::snap_pos(pos2((best.stage_w - used_w) / 2.0, 0.0)).x;
    best.origin_y = window::snap_pos(pos2(0.0, (height - used_h) / 2.0)).y;
    best
}

#[must_use]
pub fn grid_cell(layout: &GridLayout, index: usize) -> Rect {
    let col = index.checked_rem(layout.cols).unwrap_or(0);
    let row = index.checked_div(layout.cols).unwrap_or(0);
    let in_row = if row + 1 == layout.rows {
        layout
            .count
            .saturating_sub(row.saturating_mul(layout.cols))
            .max(1)
    } else {
        layout.cols
    };
    let row_width =
        theme::f32_of(in_row) * layout.cell_w + theme::f32_of(in_row.saturating_sub(1)) * GAP;
    let left = (layout.stage_w - row_width) / 2.0;
    let x = left + theme::f32_of(col) * (layout.cell_w + GAP);
    let y = layout.origin_y + theme::f32_of(row) * (layout.cell_h + GAP);
    window::rect(pos2(x, y), vec2(layout.cell_w, layout.cell_h))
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
            main: window::rect(Pos2::ZERO, vec2(width, height)),
            column_x: window::snap_pos(pos2(width, 0.0)).x,
            column_w: 0.0,
            thumb_w: 0.0,
            thumb_h: 0.0,
            valid: true,
        };
    }
    let mut column_w = (width * COLUMN_SHARE).clamp(150.0, 320.0);
    let mut thumb_w = column_w;
    let mut thumb_h = column_w / THUMB_RATIO;
    let need = theme::f32_of(rest) * thumb_h + (theme::f32_of(rest) - 1.0) * THUMB_GAP;
    if need > height {
        thumb_h = (height - (theme::f32_of(rest) - 1.0) * THUMB_GAP) / theme::f32_of(rest);
        thumb_w = thumb_h * THUMB_RATIO;
    }
    column_w = window::snap_size(vec2(column_w, 0.0)).x;
    let thumb = window::snap_size(vec2(thumb_w, thumb_h));
    let column_x = window::snap_pos(pos2(width - COLUMN_RIGHT - column_w, 0.0)).x;
    ConferenceLayout {
        main: window::rect(Pos2::ZERO, vec2((column_x - COLUMN_GAP).max(1.0), height)),
        column_x,
        column_w,
        thumb_w: thumb.x,
        thumb_h: thumb.y,
        valid: true,
    }
}

#[must_use]
pub fn conference_thumb(layout: &ConferenceLayout, index: usize) -> Rect {
    let x = layout.column_x + (layout.column_w - layout.thumb_w) / 2.0;
    let y = theme::f32_of(index) * (layout.thumb_h + THUMB_GAP);
    window::rect(pos2(x, y), vec2(layout.thumb_w, layout.thumb_h))
}

#[must_use]
pub fn dialog_pos(size: Vec2, screen: Vec2) -> Pos2 {
    window::snap_pos(pos2((screen.x - size.x) / 2.0, (screen.y - size.y) / 2.0))
}

#[cfg(test)]
mod alignment_tests {
    use super::*;

    #[test]
    fn bar_positions_match_the_reference_window() {
        let positions = bar_button_pos(640.0, 400.0);
        assert_eq!(positions.share, pos2(5.0, 355.0));
        assert_eq!(positions.invite, pos2(49.0, 355.0));
        assert_eq!(positions.camera, pos2(196.0, 355.0));
        assert_eq!(positions.camera_drop, pos2(236.0, 356.0));
        assert_eq!(positions.end, pos2(300.0, 355.0));
        assert_eq!(positions.mic, pos2(364.0, 355.0));
        assert_eq!(positions.mic_drop, pos2(404.0, 356.0));
        assert_eq!(positions.fullscreen, pos2(499.0, 355.0));
        assert_eq!(positions.fullscreen_alone, pos2(547.0, 355.0));
        assert_eq!(positions.layout, pos2(547.0, 355.0));
        assert_eq!(positions.settings, pos2(595.0, 355.0));
    }
}

#[cfg(test)]
#[path = "../tests/ui/layout.rs"]
mod tests;
