//! Floating toolbar, action bar and popovers drawn beside the selection.

use eframe::egui::{
    self, Align2, Color32, FontFamily, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind,
    pos2, vec2,
};
use serde_json::json;

use super::{
    Action, Chrome, Overlay, RectF, action_bar_actions,
    strings::{self, t},
    theme, tooltip,
};
use crate::annotate::{Selection, Tool};

pub(super) fn stroke_at(position: f32, track_x: f32, track_w: f32) -> f32 {
    let fraction = ((position - track_x) / track_w).clamp(0.0, 1.0);
    if fraction < 0.25 {
        2.0
    } else if fraction < 0.75 {
        4.0
    } else {
        8.0
    }
}

fn pen_dot_size(stroke: f32) -> f32 {
    if stroke <= 2.0 {
        8.0
    } else if stroke <= 4.0 {
        12.0
    } else {
        17.0
    }
}

const SHAPES: [(Tool, &str); 4] = [
    (Tool::Rect, "rectangle"),
    (Tool::Arrow, "arrow"),
    (Tool::Ellipse, "oval"),
    (Tool::Line, "line"),
];

#[derive(Clone, Copy)]
struct ToolCell<'a> {
    index: u8,
    icon: &'a str,
    size: f32,
    tool: Option<Tool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Hit {
    Tool(u8),
    Action(Action),
    Shape(Tool),
    Color(usize),
    Pen(u8),
    OcrClose,
    OcrCopy,
    OcrShare,
}

fn count_f32(count: usize) -> f32 {
    u32::try_from(count).map_or(f32::MAX, |value| f64::from(value) as f32)
}

pub(super) fn pen_geometry(rect: Rect) -> (f32, f32, f32) {
    let track_w = rect.width() - 52.0;
    let track_x = rect.left() + 26.0;
    let slider_y = rect.top() + 75.0;
    (track_x, track_w, slider_y)
}

fn tool_cell(bar: Rect, index: u8) -> Rect {
    Rect::from_min_size(
        bar.min + vec2(0.0, count_f32(index as usize) * theme::TOOL_BUTTON_HEIGHT),
        vec2(theme::TOOL_BUTTON, theme::TOOL_BUTTON_HEIGHT),
    )
}

fn action_cell(rect: Rect, index: usize) -> Rect {
    Rect::from_min_size(
        pos2(
            rect.left() + 4.0 + count_f32(index) * (theme::ACTION_BUTTON + 4.0),
            rect.top(),
        ),
        vec2(theme::ACTION_BUTTON, theme::ACTION_BUTTON),
    )
}

fn shape_cell(rect: Rect, index: usize) -> Rect {
    Rect::from_min_size(
        pos2(
            rect.left() + 4.0 + count_f32(index) * theme::ACTION_BUTTON,
            rect.top(),
        ),
        vec2(theme::ACTION_BUTTON, theme::ACTION_BUTTON),
    )
}

fn marker_center(index: usize, track_w: f32) -> f32 {
    match index {
        0 => 0.0,
        2 => track_w,
        _ => track_w / 2.0,
    }
}

fn color_cells(rect: Rect) -> [Rect; 4] {
    let inner_x = rect.left() + 10.0;
    let inner_w = rect.width() - 20.0;
    let step = (inner_w - 44.0) / 3.0;
    std::array::from_fn(|index| {
        Rect::from_min_size(
            pos2(inner_x + step * count_f32(index), rect.top() + 10.0),
            vec2(44.0, 44.0),
        )
    })
}

impl Overlay {
    pub(super) fn layout_chrome(&self, sel: Selection) -> Chrome {
        let tools = 6 + usize::from(self.ocr_available());
        let tool_h = count_f32(tools) * theme::TOOL_BUTTON_HEIGHT;

        let actions = action_bar_actions(&self.options);
        let action_w = count_f32(actions.len()) * theme::ACTION_BUTTON
            + count_f32(actions.len().saturating_sub(1)) * 4.0
            + 8.0;
        let action_x = (sel.right() - action_w).clamp(8.0, (self.win_w - 8.0 - action_w).max(8.0));
        let action_y = if sel.bottom() + 8.0 + theme::ACTION_BAR_HEIGHT <= self.win_h - 8.0 {
            sel.bottom() + 8.0
        } else {
            (sel.bottom() - 10.0 - theme::ACTION_BAR_HEIGHT)
                .clamp(8.0, (self.win_h - 8.0 - theme::ACTION_BAR_HEIGHT).max(8.0))
        };
        let actions_rect = RectF::new(action_x, action_y, action_w, theme::ACTION_BAR_HEIGHT);

        let tool_x = if sel.right() + 8.0 + theme::TOOL_BUTTON <= self.win_w - 8.0 {
            sel.right() + 8.0
        } else {
            (sel.x - 8.0 - theme::TOOL_BUTTON).max(0.0)
        };
        // Bottom-aligned with the selection; a full-screen selection lifts the
        // bar just above the inset action bar.
        let tool_bottom = sel.bottom().min(action_y + 7.0);
        let tool_y = (tool_bottom - tool_h).clamp(8.0, (self.win_h - 8.0 - tool_h).max(8.0));
        let toolbar = RectF::new(tool_x, tool_y, theme::TOOL_BUTTON, tool_h);

        let menu_w = 4.0 * theme::ACTION_BUTTON + 8.0;
        let menu_x = if toolbar.right() + 4.0 + menu_w <= self.win_w - 8.0 {
            toolbar.right() + 4.0
        } else {
            (toolbar.x - 4.0 - menu_w).max(8.0)
        };
        let menu_y = (toolbar.y + 2.0 * theme::TOOL_BUTTON_HEIGHT)
            .clamp(8.0, (self.win_h - theme::ACTION_BUTTON).max(8.0));
        let menu = RectF::new(menu_x, menu_y, menu_w, theme::ACTION_BUTTON);

        let palette_w = 198.0;
        let palette_x = if toolbar.right() + 4.0 + palette_w <= self.win_w - 8.0 {
            toolbar.right() + 4.0
        } else {
            (toolbar.x - 4.0 - palette_w).max(8.0)
        };
        let palette_y =
            (toolbar.y + 4.0 * theme::TOOL_BUTTON_HEIGHT).clamp(8.0, (self.win_h - 124.0).max(8.0));
        let palette = RectF::new(palette_x, palette_y, palette_w, 120.0);

        let ocr_w = 360.0_f32.min(self.win_w - 16.0);
        let ocr_h = 260.0_f32.min(self.win_h - 16.0);
        let ocr_x = (sel.right() - ocr_w).clamp(8.0, (self.win_w - 8.0 - ocr_w).max(8.0));
        let ocr_y = if sel.bottom() + 10.0 + ocr_h <= self.win_h - 8.0 {
            sel.bottom() + 10.0
        } else {
            (sel.bottom() - 10.0 - ocr_h).clamp(8.0, (self.win_h - 8.0 - ocr_h).max(8.0))
        };
        let ocr = RectF::new(ocr_x, ocr_y, ocr_w, ocr_h);

        Chrome {
            toolbar,
            actions: actions_rect,
            menu,
            palette,
            ocr,
        }
    }

    /// Which chrome control is under `p`. The layout mirrors the painted
    /// cells so a press only starts a selection when no control was hit.
    pub(super) fn hit_test(&self, ctx: &egui::Context, p: Pos2) -> Option<Hit> {
        self.hit_toolbar(p)
            .or_else(|| self.hit_actions(p))
            .or_else(|| self.hit_shape_menu(p))
            .or_else(|| self.hit_palette(p))
            .or_else(|| self.hit_ocr(ctx, p))
    }

    fn hit_toolbar(&self, p: Pos2) -> Option<Hit> {
        let point = super::PointF::new(p.x, p.y);
        if !self.chrome.toolbar.contains(point) {
            return None;
        }
        let index = ((p.y - self.chrome.toolbar.y) / theme::TOOL_BUTTON_HEIGHT)
            .floor()
            .clamp(0.0, 6.0) as u8;
        Some(Hit::Tool(index))
    }

    fn hit_actions(&self, p: Pos2) -> Option<Hit> {
        let point = super::PointF::new(p.x, p.y);
        if !self.chrome.actions.contains(point) {
            return None;
        }
        for (index, action) in action_bar_actions(&self.options).into_iter().enumerate() {
            let cell = action_cell(self.chrome.actions.to_rect(), index);
            if cell.contains(p) {
                return Some(Hit::Action(action));
            }
        }
        None
    }

    fn hit_shape_menu(&self, p: Pos2) -> Option<Hit> {
        let point = super::PointF::new(p.x, p.y);
        if self.popover != Some(super::Popover::ShapeMenu) || !self.chrome.menu.contains(point) {
            return None;
        }
        for (index, (tool, _)) in SHAPES.into_iter().enumerate() {
            if shape_cell(self.chrome.menu.to_rect(), index).contains(p) {
                return Some(Hit::Shape(tool));
            }
        }
        None
    }

    fn hit_palette(&self, p: Pos2) -> Option<Hit> {
        let point = super::PointF::new(p.x, p.y);
        if self.popover != Some(super::Popover::Palette) || !self.chrome.palette.contains(point) {
            return None;
        }
        let rect = self.chrome.palette.to_rect();
        for (index, cell) in color_cells(rect).into_iter().enumerate() {
            if cell.contains(p) {
                return Some(Hit::Color(index));
            }
        }
        self.hit_pen(rect, p)
    }

    fn hit_pen(&self, rect: Rect, p: Pos2) -> Option<Hit> {
        let (track_x, track_w, slider_y) = pen_geometry(rect);
        let marker_y = slider_y + 14.0;
        for (index, stroke) in [2.0_f32, 4.0, 8.0].into_iter().enumerate() {
            let size: f32 = if (self.stroke - stroke).abs() < 0.1 {
                26.0
            } else if stroke <= 2.0 {
                8.0
            } else if stroke <= 4.0 {
                14.0
            } else {
                20.0
            };
            let center = marker_center(index, track_w);
            let hit = Rect::from_center_size(
                pos2(track_x + center, marker_y),
                vec2(size.max(12.0), size.max(12.0)),
            );
            if hit.contains(p) {
                return Some(Hit::Pen(index as u8));
            }
        }
        Rect::from_min_size(pos2(track_x, slider_y), vec2(track_w, 28.0))
            .contains(p)
            .then_some(Hit::Pen(255))
    }

    fn hit_ocr(&self, ctx: &egui::Context, p: Pos2) -> Option<Hit> {
        let point = super::PointF::new(p.x, p.y);
        if (self.ocr_text.is_none() && self.ocr_status.is_none())
            || !self.chrome.ocr.contains(point)
        {
            return None;
        }
        let rect = self.chrome.ocr.to_rect();
        let close = Rect::from_min_size(
            pos2(rect.right() - 38.0, rect.top() + 14.0),
            vec2(24.0, 24.0),
        );
        if close.contains(p) {
            return Some(Hit::OcrClose);
        }
        self.ocr_text.as_ref()?;
        let footer_y = rect.bottom() - 14.0 - 18.0;
        let copy = t(&self.options.locale, "Copy", "Sao chép");
        let share = t(&self.options.locale, "Share", "Chia sẻ");
        let copy_w = text_width(ctx, copy, 13.0, &self.ui_font);
        let share_w = text_width(ctx, share, 13.0, &self.ui_font);
        let mut right = rect.right() - 14.0;
        let share_rect = Rect::from_min_size(pos2(right - share_w, footer_y), vec2(share_w, 18.0));
        right -= share_w + 18.0;
        let copy_rect = Rect::from_min_size(pos2(right - copy_w, footer_y), vec2(copy_w, 18.0));
        if self.options.ocr.can_share && share_rect.contains(p) {
            return Some(Hit::OcrShare);
        }
        copy_rect.contains(p).then_some(Hit::OcrCopy)
    }

    pub(super) fn execute_hit(&mut self, hit: Hit, ctx: &egui::Context) {
        match hit {
            Hit::Tool(index) => match index {
                0 => self.toggle_tool(Tool::Text),
                1 => self.toggle_tool(Tool::Doodle),
                2 => {
                    self.popover = if self.popover == Some(super::Popover::ShapeMenu) {
                        None
                    } else {
                        Some(super::Popover::ShapeMenu)
                    };
                    self.tool = Some(self.shape);
                }
                3 => self.toggle_tool(Tool::Mosaic),
                4 => {
                    self.popover = if self.popover == Some(super::Popover::Palette) {
                        None
                    } else {
                        Some(super::Popover::Palette)
                    };
                }
                5 => self.undo(),
                6 => self.run_ocr(ctx),
                _ => {}
            },
            Hit::Action(action) => self.action(action, ctx),
            Hit::Shape(tool) => {
                self.shape = tool;
                self.tool = Some(tool);
                self.popover = None;
            }
            Hit::Color(index) => self.color_index = index,
            Hit::Pen(255) => {}
            Hit::Pen(index) => {
                self.stroke = [2.0, 4.0, 8.0][index as usize];
            }
            Hit::OcrClose => {
                self.ocr_text = None;
                self.ocr_status = None;
            }
            Hit::OcrCopy => {
                if let Some(text) = self.ocr_text.clone() {
                    self.copy_text(text);
                }
                self.toast(t(&self.options.locale, "Copied", "Đã sao chép"), ctx);
            }
            Hit::OcrShare => self.action(Action::ForwardText, ctx),
        }
    }

    fn tool_tip(&self, index: u8) -> Option<String> {
        Some(match index {
            0 => t(&self.options.locale, "Text (Alt+T)", "Văn bản (Alt+T)").into(),
            1 => t(&self.options.locale, "Draw (Alt+D)", "Vẽ (Alt+D)").into(),
            2 => self.shape_tooltip(),
            3 => t(&self.options.locale, "Blur (Alt+B)", "Làm mờ (Alt+B)").into(),
            4 => t(
                &self.options.locale,
                "Pick colors/pen size",
                "Chọn màu/cỡ bút",
            )
            .into(),
            5 => t(&self.options.locale, "Undo (Ctrl+Z)", "Hoàn tác (Ctrl+Z)").into(),
            6 => "OCR".into(),
            _ => return None,
        })
    }

    pub(super) fn tip_for(&self, hit: Hit) -> Option<(Rect, String)> {
        match hit {
            Hit::Tool(index) => {
                let cell = Rect::from_min_size(
                    pos2(
                        self.chrome.toolbar.x,
                        self.chrome.toolbar.y
                            + count_f32(index as usize) * theme::TOOL_BUTTON_HEIGHT,
                    ),
                    vec2(theme::TOOL_BUTTON, theme::TOOL_BUTTON_HEIGHT),
                );
                self.tool_tip(index).map(|tip| (cell, tip))
            }
            Hit::Action(action) => {
                let actions = action_bar_actions(&self.options);
                let index = actions.iter().position(|candidate| *candidate == action)?;
                let cell = Rect::from_min_size(
                    pos2(
                        self.chrome.actions.x
                            + 4.0
                            + count_f32(index) * (theme::ACTION_BUTTON + 4.0),
                        self.chrome.actions.y,
                    ),
                    vec2(theme::ACTION_BUTTON, theme::ACTION_BUTTON),
                );
                let tip = match action {
                    Action::Cancel => {
                        t(&self.options.locale, "Exit (ESC)", "Thoát (ESC)").to_owned()
                    }
                    Action::Forward => t(&self.options.locale, "Forward", "Chuyển tiếp").to_owned(),
                    Action::Send2me => strings::my_cloud(&self.options),
                    Action::Save => {
                        t(&self.options.locale, "Save (Ctrl+S)", "Lưu (Ctrl+S)").to_owned()
                    }
                    Action::Copy => {
                        t(&self.options.locale, "Copy (Ctrl+C)", "Sao chép (Ctrl+C)").to_owned()
                    }
                    Action::Accept => {
                        t(&self.options.locale, "Done (Enter)", "Xong (Enter)").to_owned()
                    }
                    Action::ForwardText => return None,
                };
                Some((cell, tip))
            }
            Hit::Shape(tool) => {
                let index = SHAPES
                    .iter()
                    .position(|(candidate, _)| *candidate == tool)?;
                let cell = Rect::from_min_size(
                    pos2(
                        self.chrome.menu.x + 4.0 + count_f32(index) * theme::ACTION_BUTTON,
                        self.chrome.menu.y,
                    ),
                    vec2(theme::ACTION_BUTTON, theme::ACTION_BUTTON),
                );
                let tip = match tool {
                    Tool::Arrow => t(&self.options.locale, "Arrow (Alt+A)", "Mũi tên (Alt+A)"),
                    Tool::Ellipse => t(&self.options.locale, "Circle (Alt+C)", "Hình tròn (Alt+C)"),
                    Tool::Line => t(&self.options.locale, "Line", "Đường thẳng"),
                    _ => t(
                        &self.options.locale,
                        "Rectangle (Alt+R)",
                        "Hình chữ nhật (Alt+R)",
                    ),
                };
                Some((cell, tip.to_owned()))
            }
            Hit::Color(_) | Hit::OcrClose | Hit::OcrCopy | Hit::OcrShare | Hit::Pen(255) => None,
            Hit::Pen(index) => {
                let rect = self.chrome.palette.to_rect();
                let (track_x, track_w, slider_y) = pen_geometry(rect);
                let center = match index {
                    0 => 0.0,
                    2 => track_w,
                    _ => track_w / 2.0,
                };
                let cell =
                    Rect::from_min_size(pos2(track_x + center - 8.0, slider_y), vec2(16.0, 28.0));
                let tips = [
                    ("Small pen", "Cỡ bút nhỏ"),
                    ("Medium pen", "Cỡ bút vừa"),
                    ("Large pen", "Cỡ bút lớn"),
                ];
                let (en, vi) = tips[(index as usize).min(2)];
                Some((cell, t(&self.options.locale, en, vi).to_owned()))
            }
        }
    }

    pub(super) fn paint_toolbar(&mut self, ctx: &egui::Context, painter: &Painter) {
        let rect = self.chrome.toolbar.to_rect();
        let hover = self.hit_test(ctx, self.mouse_screen());
        Self::shadow(painter, rect, 4.0);
        painter.rect_filled(rect, 4.0, theme::DARK);
        self.paint_tool_cell(
            ctx,
            painter,
            rect,
            ToolCell {
                index: 0,
                icon: "text",
                size: 32.0,
                tool: Some(Tool::Text),
            },
            hover,
        );
        self.paint_tool_cell(
            ctx,
            painter,
            rect,
            ToolCell {
                index: 1,
                icon: "draw",
                size: 32.0,
                tool: Some(Tool::Doodle),
            },
            hover,
        );
        self.paint_shape_cell(ctx, painter, rect, hover);
        self.paint_tool_cell(
            ctx,
            painter,
            rect,
            ToolCell {
                index: 3,
                icon: "blur",
                size: 32.0,
                tool: Some(Tool::Mosaic),
            },
            hover,
        );
        self.paint_color_cell(painter, rect, hover);
        self.paint_undo_cell(ctx, painter, rect, hover);
        if self.ocr_available() {
            self.paint_tool_cell(
                ctx,
                painter,
                rect,
                ToolCell {
                    index: 6,
                    icon: "ocr",
                    size: 36.0,
                    tool: None,
                },
                hover,
            );
        }
    }

    fn paint_tool_cell(
        &mut self,
        ctx: &egui::Context,
        painter: &Painter,
        bar: Rect,
        cell: ToolCell<'_>,
        hover: Option<Hit>,
    ) {
        let rect = tool_cell(bar, cell.index);
        let active = cell.tool.is_some_and(|tool| self.tool == Some(tool));
        Self::hover_cell(painter, rect, hover == Some(Hit::Tool(cell.index)));
        self.paint_active_bg(painter, rect, active);
        let color = if active { theme::ACCENT } else { theme::WHITE };
        self.paint_icon(ctx, painter, cell.icon, rect.center(), cell.size, color);
    }

    fn paint_active_bg(&self, painter: &Painter, cell: Rect, active: bool) {
        if active {
            painter.rect_filled(cell, 2.0, self.theme.selected_bg);
        }
    }

    fn paint_shape_cell(
        &mut self,
        ctx: &egui::Context,
        painter: &Painter,
        bar: Rect,
        hover: Option<Hit>,
    ) {
        let cell = tool_cell(bar, 2);
        Self::hover_cell(painter, cell, hover == Some(Hit::Tool(2)));
        let active = self.tool == Some(self.shape);
        self.paint_active_bg(painter, cell, active);
        self.paint_icon(
            ctx,
            painter,
            self.shape_icon(),
            cell.center(),
            theme::TOOL_ICON,
            if active { theme::ACCENT } else { theme::WHITE },
        );
        Self::corner_triangle(painter, cell);
    }

    fn paint_color_cell(&mut self, painter: &Painter, bar: Rect, hover: Option<Hit>) {
        let cell = tool_cell(bar, 4);
        Self::hover_cell(painter, cell, hover == Some(Hit::Tool(4)));
        let color = theme::PALETTE[self.color_index.min(theme::PALETTE.len() - 1)];
        painter.circle_filled(cell.center(), 15.0, theme::WHITE);
        painter.circle_stroke(cell.center(), 15.0, Stroke::new(1.0, theme::BORDER));
        painter.circle_filled(cell.center(), pen_dot_size(self.stroke) / 2.0, color);
        Self::corner_triangle(painter, cell);
    }

    fn paint_undo_cell(
        &mut self,
        ctx: &egui::Context,
        painter: &Painter,
        bar: Rect,
        hover: Option<Hit>,
    ) {
        let cell = tool_cell(bar, 5);
        Self::hover_cell(painter, cell, hover == Some(Hit::Tool(5)));
        let color = if self.undo.is_empty() {
            Color32::from_rgba_unmultiplied_const(255, 255, 255, 115)
        } else {
            theme::WHITE
        };
        self.paint_icon(ctx, painter, "undo", cell.center(), theme::TOOL_ICON, color);
    }

    pub(super) fn paint_shape_menu(&mut self, ctx: &egui::Context, painter: &Painter) {
        let rect = self.chrome.menu.to_rect();
        let hover = self.hit_test(ctx, self.mouse_screen());
        Self::shadow(painter, rect, 2.0);
        painter.rect_filled(rect, 2.0, theme::SURFACE);
        painter.rect_stroke(
            rect,
            2.0,
            Stroke::new(1.0, theme::BORDER),
            StrokeKind::Inside,
        );
        for (index, (tool, icon)) in SHAPES.into_iter().enumerate() {
            let cell = Rect::from_min_size(
                pos2(
                    rect.left() + 4.0 + count_f32(index) * theme::ACTION_BUTTON,
                    rect.top(),
                ),
                vec2(theme::ACTION_BUTTON, theme::ACTION_BUTTON),
            );
            let selected = self.shape == tool;
            if selected || hover == Some(Hit::Shape(tool)) {
                painter.rect_filled(cell, 2.0, theme::ACCENT_SOFT);
            }
            self.paint_icon(
                ctx,
                painter,
                icon,
                cell.center(),
                theme::TOOL_ICON,
                if selected { theme::ACCENT } else { theme::ICON },
            );
        }
    }

    pub(super) fn paint_palette(&mut self, ctx: &egui::Context, painter: &Painter) {
        let rect = self.chrome.palette.to_rect();
        let hover = self.hit_test(ctx, self.mouse_screen());
        Self::shadow(painter, rect, 2.0);
        painter.rect_filled(rect, 2.0, theme::SURFACE);
        painter.rect_stroke(
            rect,
            2.0,
            Stroke::new(1.0, theme::BORDER),
            StrokeKind::Inside,
        );

        for (index, cell) in color_cells(rect).into_iter().enumerate() {
            if index == self.color_index || hover == Some(Hit::Color(index)) {
                painter.rect_filled(cell, 3.0, theme::ACCENT_SOFT);
            }
            painter.circle_filled(
                cell.center(),
                12.0,
                theme::PALETTE[index.min(theme::PALETTE.len() - 1)],
            );
        }

        painter.rect_filled(
            Rect::from_min_size(
                pos2(rect.left() + 10.0, rect.top() + 64.0),
                vec2(rect.width() - 20.0, 1.0),
            ),
            0.0,
            theme::BORDER,
        );

        let (track_x, track_w, slider_y) = pen_geometry(rect);
        painter.rect_filled(
            Rect::from_min_size(pos2(track_x, slider_y + 13.0), vec2(track_w, 2.0)),
            0.0,
            theme::BORDER,
        );
        for (index, (stroke, dot, center)) in [
            (2.0_f32, 8.0_f32, 0.0_f32),
            (4.0, 14.0, track_w / 2.0),
            (8.0, 20.0, track_w),
        ]
        .into_iter()
        .enumerate()
        {
            let selected = (self.stroke - stroke).abs() < 0.1;
            let size = if selected { 26.0 } else { dot };
            let center = pos2(track_x + center, slider_y + 14.0);
            if selected {
                Self::shadow(
                    painter,
                    Rect::from_center_size(center, vec2(size, size)),
                    size / 2.0,
                );
                painter.circle_filled(center, size / 2.0, theme::SURFACE);
                let inner = pen_dot_size(stroke) * size / 30.0;
                painter.circle_filled(
                    center,
                    inner / 2.0,
                    theme::PALETTE[self.color_index.min(theme::PALETTE.len() - 1)],
                );
            } else {
                painter.circle_filled(center, size / 2.0, theme::ICON_MUTED);
            }
            let _ = index;
        }
    }

    pub(super) fn paint_action_bar(&mut self, ctx: &egui::Context, painter: &Painter) {
        let rect = self.chrome.actions.to_rect();
        let hover = self.hit_test(ctx, self.mouse_screen());
        Self::shadow(painter, rect, 4.0);
        painter.rect_filled(rect, 4.0, theme::DARK);
        for (index, action) in action_bar_actions(&self.options).into_iter().enumerate() {
            let (icon, color) = match action {
                Action::Cancel => ("cancel", theme::WHITE),
                Action::Forward => ("forward", theme::WHITE),
                Action::Send2me => ("truyenfile", theme::WHITE),
                Action::Save => ("save", theme::WHITE),
                Action::Copy => ("copy", theme::WHITE),
                Action::Accept => ("done", theme::DONE),
                Action::ForwardText => continue,
            };
            let cell = Rect::from_min_size(
                pos2(
                    rect.left() + 4.0 + count_f32(index) * (theme::ACTION_BUTTON + 4.0),
                    rect.top(),
                ),
                vec2(theme::ACTION_BUTTON, theme::ACTION_BUTTON),
            );
            if hover == Some(Hit::Action(action)) {
                painter.rect_filled(
                    cell,
                    3.0,
                    Color32::from_rgba_unmultiplied_const(255, 255, 255, 31),
                );
            }
            self.paint_icon(ctx, painter, icon, cell.center(), theme::ACTION_ICON, color);
        }
    }

    pub(super) fn paint_hint(&mut self, painter: &Painter) {
        let width = 440.0_f32.min(self.win_w - 32.0);
        let left = (self.win_w - width) / 2.0;
        let top = 28.0;
        let rect = Rect::from_min_size(pos2(left, top), vec2(width, 0.0));
        let lines = [
            (
                t(
                    &self.options.locale,
                    "- Click & drag to select captured region",
                    "- Nhấn và kéo chuột để chọn vùng màn hình cần chụp",
                ),
                16.0_f32,
            ),
            (
                t(
                    &self.options.locale,
                    "- Hold Shift to move drawing",
                    "- Giữ Shift và di chuột để di chuyển hình",
                ),
                16.0,
            ),
            (strings::hint(&self.options.locale, self.hint_index), 12.0),
            (
                t(
                    &self.options.locale,
                    "Press ESC to exit",
                    "Nhấn ESC để thoát",
                ),
                18.0,
            ),
        ];
        let wrap = width - 48.0;
        let mut galleys = Vec::with_capacity(lines.len());
        for (text, size) in lines {
            galleys.push(painter.layout(
                text.to_owned(),
                FontId::new(size, self.ui_font.clone()),
                theme::WHITE,
                wrap,
            ));
        }
        let mut height = 48.0;
        for galley in &galleys {
            height += galley.size().y;
        }
        height += 16.0 * 3.0 + 8.0;
        let panel = Rect::from_min_size(rect.min, vec2(width, height));
        painter.rect_filled(panel, 4.0, theme::HINT_BG);
        let mut y = panel.top() + 24.0;
        for (index, galley) in galleys.into_iter().enumerate() {
            if index == 3 {
                y += 8.0;
            }
            let line_height = galley.size().y;
            painter.galley(pos2(panel.left() + 24.0, y), galley, theme::WHITE);
            y += line_height;
            if index < 3 {
                y += 16.0;
            }
        }
    }

    pub(super) fn paint_toast(&mut self, painter: &Painter, text: &str) {
        let width = 240.0;
        let left = (self.win_w - width) / 2.0;
        let top = self.win_h / 2.0 - 24.0;
        let galley = painter.layout(
            text.to_owned(),
            FontId::new(14.0, self.ui_font_medium.clone()),
            theme::WHITE,
            width - 40.0,
        );
        let height = galley.size().y + 28.0;
        let rect = Rect::from_min_size(pos2(left, top), vec2(width, height));
        painter.rect_filled(rect, 8.0, theme::TOAST_BG);
        painter.galley(
            pos2(rect.left() + 20.0, rect.top() + 14.0),
            galley,
            theme::WHITE,
        );
    }

    pub(super) fn paint_ocr_panel(&mut self, ctx: &egui::Context, painter: &Painter) {
        let rect = self.chrome.ocr.to_rect();
        let hover = self.hit_test(ctx, self.mouse_screen());
        Self::shadow(painter, rect, 8.0);
        painter.rect_filled(rect, 8.0, theme::OCR_BG);

        let title = t(&self.options.locale, "Content", "Nội dung");
        painter.text(
            pos2(rect.left() + 14.0, rect.top() + 14.0),
            Align2::LEFT_TOP,
            title,
            FontId::new(14.0, self.ui_font_medium.clone()),
            theme::OCR_TITLE,
        );
        let close = Rect::from_min_size(
            pos2(rect.right() - 38.0, rect.top() + 14.0),
            vec2(24.0, 24.0),
        );
        if hover == Some(Hit::OcrClose) {
            painter.circle_filled(close.center(), 12.0, self.theme.border);
        }
        self.paint_icon(
            ctx,
            painter,
            "close",
            close.center(),
            18.0,
            theme::OCR_TITLE,
        );

        let body = self
            .ocr_text
            .clone()
            .or_else(|| self.ocr_status.clone())
            .unwrap_or_default();
        let body_rect = Rect::from_min_max(
            pos2(rect.left() + 14.0, rect.top() + 40.0),
            pos2(rect.right() - 14.0, rect.bottom() - 44.0),
        );
        let clipped = painter.with_clip_rect(body_rect);
        let galley = clipped.layout(
            body,
            FontId::new(13.0, self.ui_font.clone()),
            theme::TEXT,
            body_rect.width(),
        );
        clipped.galley(body_rect.min, galley, theme::TEXT);

        if self.ocr_text.is_some() {
            let copy = t(&self.options.locale, "Copy", "Sao chép");
            let share = t(&self.options.locale, "Share", "Chia sẻ");
            let copy_w = text_width(ctx, copy, 13.0, &self.ui_font);
            let share_w = text_width(ctx, share, 13.0, &self.ui_font);
            let footer_y = rect.bottom() - 14.0 - 13.0;
            let mut right = rect.right() - 14.0;
            if self.options.ocr.can_share {
                painter.text(
                    pos2(right - share_w, footer_y),
                    Align2::LEFT_TOP,
                    share,
                    FontId::new(13.0, self.ui_font.clone()),
                    theme::OCR_LINK,
                );
                right -= share_w + 18.0;
            }
            painter.text(
                pos2(right - copy_w, footer_y),
                Align2::LEFT_TOP,
                copy,
                FontId::new(13.0, self.ui_font.clone()),
                theme::OCR_LINK,
            );
        }
    }

    fn hover_cell(painter: &Painter, cell: Rect, hovered: bool) {
        if hovered {
            painter.rect_filled(cell, 2.0, theme::HOVER_DARK);
        }
    }

    fn shadow(painter: &Painter, rect: Rect, corner: f32) {
        painter.add(Shape::from(theme::panel_shadow().as_shape(rect, corner)));
    }

    fn paint_icon(
        &mut self,
        ctx: &egui::Context,
        painter: &Painter,
        name: &str,
        center: Pos2,
        size: f32,
        color: Color32,
    ) {
        let rect = Rect::from_center_size(center, vec2(size, size));
        let icons = self.icons.clone();
        icons.paint(
            painter,
            ctx,
            &mut self.icon_cache,
            super::icons::IconSpec {
                name,
                rect,
                size,
                color,
            },
            &self.ui_font,
        );
    }

    fn corner_triangle(painter: &Painter, cell: Rect) {
        // The reference overlay used a 10x10 corner marker, not the whole cell.
        let right = cell.right();
        let bottom = cell.bottom();
        painter.add(Shape::convex_polygon(
            vec![
                pos2(right, bottom),
                pos2(right - 10.0, bottom),
                pos2(right, bottom - 10.0),
            ],
            theme::WHITE,
            Stroke::NONE,
        ));
    }

    fn shape_tooltip(&self) -> String {
        let key = match self.shape {
            Tool::Arrow => ("Arrow (Alt+A)", "Mũi tên (Alt+A)"),
            Tool::Ellipse => ("Circle (Alt+C)", "Hình tròn (Alt+C)"),
            Tool::Line => ("Line", "Đường thẳng"),
            _ => ("Rectangle (Alt+R)", "Hình chữ nhật (Alt+R)"),
        };
        t(&self.options.locale, key.0, key.1).into()
    }

    fn shape_icon(&self) -> &'static str {
        match self.shape {
            Tool::Arrow => "arrow",
            Tool::Ellipse => "oval",
            Tool::Line => "line",
            _ => "rectangle",
        }
    }

    pub(super) fn run_ocr(&mut self, ctx: &egui::Context) {
        let Some(sel) = self.selection() else { return };
        if !self.ocr_available() {
            self.ocr_status = Some(
                t(
                    &self.options.locale,
                    "OCR is not available",
                    "OCR không khả dụng",
                )
                .into(),
            );
            return;
        }
        self.ocr_text = None;
        self.ocr_status = Some(t(&self.options.locale, "Recognizing…", "Đang nhận dạng…").into());
        let base = crate::annotate::render_crop_premultiplied(
            &self.base,
            sel,
            self.scale_x,
            self.scale_y,
            &[],
            None,
        );
        let Some(ocr) = self.ocr.clone() else {
            self.ocr_status = Some(
                t(
                    &self.options.locale,
                    "OCR is not available",
                    "OCR không khả dụng",
                )
                .into(),
            );
            return;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let repaint = ctx.clone();
        std::thread::Builder::new()
            .name("zcap-ocr".into())
            .spawn(move || {
                let _ = tx.send(ocr.recognize(&base));
                repaint.request_repaint();
            })
            .ok();
        self.ocr_rx = Some(rx);
    }

    pub(super) fn poll_ocr(&mut self) {
        let Some(rx) = &self.ocr_rx else { return };
        match rx.try_recv() {
            Ok(result) => {
                self.ocr_rx = None;
                match result {
                    Ok(text) if !text.trim().is_empty() => {
                        self.ocr_text = Some(text.clone());
                        self.ocr_status = None;
                        self.writer.send(
                            "cap:logActionOcr",
                            json!({ "action": "ocr", "length": text.len() }),
                        );
                    }
                    Ok(_) => {
                        self.ocr_status = Some(
                            t(
                                &self.options.locale,
                                "No text detected in this image",
                                "Không tìm thấy văn bản trong ảnh này",
                            )
                            .into(),
                        );
                    }
                    Err(error) => {
                        crate::log::error(format!("OCR failed: {error:#}"));
                        self.ocr_status = Some(
                            t(
                                &self.options.locale,
                                "An error occurred. Try again later.",
                                "Đã xảy ra lỗi. Vui lòng thử lại sau.",
                            )
                            .into(),
                        );
                    }
                }
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.ocr_rx = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }

    pub(super) fn ocr_available(&self) -> bool {
        self.options.ocr.enabled && self.ocr.is_some()
    }

    pub(super) fn paint_tooltip(&mut self, painter: &Painter) {
        if let Some((anchor, text)) = self.tooltip.clone() {
            tooltip::paint(
                painter,
                &self.ui_font,
                anchor,
                &text,
                Rect::from_min_size(Pos2::ZERO, vec2(self.win_w, self.win_h)),
            );
        }
    }

    fn mouse_screen(&self) -> Pos2 {
        pos2(
            self.mouse.x * self.zoom + self.pan.x,
            self.mouse.y * self.zoom + self.pan.y,
        )
    }
}

pub(super) fn text_width(ctx: &egui::Context, text: &str, size: f32, font: &FontFamily) -> f32 {
    ctx.fonts_mut(|fonts| {
        fonts
            .layout_no_wrap(
                text.to_owned(),
                FontId::new(size, font.clone()),
                theme::WHITE,
            )
            .size()
            .x
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::CaptureOptions;

    #[test]
    fn panel_buttons_use_the_spec_icons() {
        let options = CaptureOptions::default();
        assert_eq!(action_bar_actions(&options).len(), 6);
    }

    #[test]
    fn stroke_slider_has_three_stops() {
        assert_eq!(stroke_at(0.0, 0.0, 100.0), 2.0);
        assert_eq!(stroke_at(50.0, 0.0, 100.0), 4.0);
        assert_eq!(stroke_at(100.0, 0.0, 100.0), 8.0);
    }
}
