//! Small dark tooltip used by the capture chrome.

use eframe::egui::{Align2, Color32, FontFamily, FontId, Painter, Rect, Stroke, pos2, vec2};

use super::theme;

/// Paint the tooltip centred above `anchor`, flipping below when there is no
/// room. The panel metrics match the reference tooltip (8x4 padding, 12 px text).
pub(super) fn paint(painter: &Painter, font: &FontFamily, anchor: Rect, text: &str, win: Rect) {
    let galley = painter.layout_no_wrap(
        text.to_owned(),
        FontId::new(12.0, font.clone()),
        theme::WHITE,
    );
    let panel = Rect::from_min_size(pos2(0.0, 0.0), galley.size() + vec2(16.0, 8.0));
    let mut x = anchor.center().x - panel.width() / 2.0;
    x = x.clamp(
        win.left() + 4.0,
        (win.right() - panel.width() - 4.0).max(win.left() + 4.0),
    );
    let mut y = anchor.top() - panel.height() - 6.0;
    if y < win.top() + 4.0 {
        y = anchor.bottom() + 6.0;
    }
    let panel = Rect::from_min_size(pos2(x, y), panel.size());
    painter.rect_filled(panel, 4.0, Color32::from_rgba_unmultiplied(0, 0, 0, 219));
    painter.galley(
        pos2(panel.left() + 8.0, panel.top() + 4.0),
        galley,
        theme::WHITE,
    );
    let _ = (Align2::LEFT_TOP, Stroke::NONE);
}
