//! Floating toolbar, action bar and popovers drawn beside the selection.

use gpui::prelude::*;
use gpui::{
    AnyElement, Bounds, ColorExt, Context, Hsla, IntoElement, PathBuilder, SharedString, Styled,
    canvas, div, hsla, point, px,
};
use serde_json::json;

use super::{
    Action, Chrome, Overlay, RectF, action_bar_actions,
    strings::{self, t},
    theme, tooltip,
};
use crate::annotate::{Selection, Tool};

fn stroke_at(position: f32, track_x: f32, track_w: f32) -> f32 {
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

struct ToolCell {
    id: &'static str,
    icon: &'static str,
    active: bool,
    icon_color: Hsla,
    tip: SharedString,
}

fn count_f32(count: usize) -> f32 {
    u32::try_from(count).map_or(f32::MAX, |value| f64::from(value) as f32)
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

    fn tool_cell(
        &self,
        cx: &mut Context<Self>,
        cell: ToolCell,
        on_click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let ToolCell {
            id,
            icon,
            active,
            icon_color,
            tip,
        } = cell;
        let mut view = div()
            .id(SharedString::from(format!("tool-{id}")))
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .w(px(theme::TOOL_BUTTON))
            .h(px(theme::TOOL_BUTTON_HEIGHT))
            .rounded(px(2.0))
            .cursor_pointer()
            .hover(|this| this.bg(theme::HOVER_DARK))
            .on_click(cx.listener(move |this, _, _, cx| {
                on_click(this, cx);
                cx.notify();
            }))
            .tooltip(tooltip::view(tip, self.ui_font.clone()))
            .child(self.icons.element(
                icon,
                if id == "ocr" { 36.0 } else { theme::TOOL_ICON },
                icon_color,
            ));
        if active {
            view = view.bg(self.theme.selected_bg);
        }
        if id == "shape" {
            view = view.child(Self::corner_triangle(theme::WHITE));
        }
        view.into_any_element()
    }

    fn toggle_cell(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        icon: &'static str,
        tool: Tool,
        tip: SharedString,
    ) -> AnyElement {
        let active = self.tool == Some(tool);
        self.tool_cell(
            cx,
            ToolCell {
                id,
                icon,
                active,
                icon_color: if active { theme::ACCENT } else { theme::WHITE },
                tip,
            },
            move |this, _| this.toggle_tool(tool),
        )
    }

    pub(super) fn build_toolbar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let rect = self.chrome.toolbar;
        let mut bar = div()
            .absolute()
            .left(px(rect.x))
            .top(px(rect.y))
            .w(px(rect.w))
            .h(px(rect.h))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(0.0))
            .py(px(0.0))
            .bg(theme::DARK)
            .rounded(px(4.0))
            .shadow(theme::panel_shadow());

        bar = bar.child(self.toggle_cell(
            cx,
            "text",
            "text",
            Tool::Text,
            t(&self.options.locale, "Text (Alt+T)", "Văn bản (Alt+T)").into(),
        ));
        bar = bar.child(self.toggle_cell(
            cx,
            "draw",
            "draw",
            Tool::Doodle,
            t(&self.options.locale, "Draw (Alt+D)", "Vẽ (Alt+D)").into(),
        ));

        let shape_active = self.tool == Some(self.shape);
        bar = bar.child(self.tool_cell(
            cx,
            ToolCell {
                id: "shape",
                icon: self.shape_icon(),
                active: shape_active,
                icon_color: if shape_active {
                    theme::ACCENT
                } else {
                    theme::WHITE
                },
                tip: self.shape_tooltip(),
            },
            |this, _| {
                this.menu_open = !this.menu_open;
                this.palette_open = false;
                this.tool = Some(this.shape);
            },
        ));

        bar = bar.child(self.toggle_cell(
            cx,
            "blur",
            "blur",
            Tool::Mosaic,
            t(&self.options.locale, "Blur (Alt+B)", "Làm mờ (Alt+B)").into(),
        ));

        bar = bar.child(self.color_cell(cx));

        let can_undo = !self.undo.is_empty();
        bar = bar.child(self.tool_cell(
            cx,
            ToolCell {
                id: "undo",
                icon: "undo",
                active: false,
                icon_color: if can_undo {
                    theme::WHITE
                } else {
                    hsla(0.0, 0.0, 1.0, 0.45)
                },
                tip: t(&self.options.locale, "Undo (Ctrl+Z)", "Hoàn tác (Ctrl+Z)").into(),
            },
            |this, _| this.undo(),
        ));

        if self.ocr_available() {
            bar = bar.child(self.tool_cell(
                cx,
                ToolCell {
                    id: "ocr",
                    icon: "ocr",
                    active: false,
                    icon_color: theme::WHITE,
                    tip: SharedString::from("OCR"),
                },
                super::Overlay::run_ocr,
            ));
        }

        bar.into_any_element()
    }

    fn color_cell(&self, cx: &mut Context<Self>) -> AnyElement {
        let color = theme::PALETTE[self.color_index];
        let dot = pen_dot_size(self.stroke);
        let swatch = div()
            .w(px(30.0))
            .h(px(30.0))
            .rounded(px(15.0))
            .bg(theme::WHITE)
            .border(px(1.0))
            .border_color(theme::BORDER)
            .flex()
            .items_center()
            .justify_center()
            .child(div().w(px(dot)).h(px(dot)).rounded(px(dot / 2.0)).bg(color));
        div()
            .id("tool-color")
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .w(px(theme::TOOL_BUTTON))
            .h(px(theme::TOOL_BUTTON_HEIGHT))
            .rounded(px(2.0))
            .cursor_pointer()
            .hover(|this| this.bg(theme::HOVER_DARK))
            .on_click(cx.listener(|this, _, _, cx| {
                this.palette_open = !this.palette_open;
                this.menu_open = false;
                cx.notify();
            }))
            .tooltip(tooltip::view(
                t(
                    &self.options.locale,
                    "Pick colors/pen size",
                    "Chọn màu/cỡ bút",
                ),
                self.ui_font.clone(),
            ))
            .child(swatch)
            .child(Self::corner_triangle(theme::WHITE))
            .into_any_element()
    }

    pub(super) fn build_shape_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let rect = self.chrome.menu;
        let mut menu = div()
            .absolute()
            .left(px(rect.x))
            .top(px(rect.y))
            .w(px(rect.w))
            .h(px(rect.h))
            .flex()
            .items_center()
            .gap(px(0.0))
            .px(px(4.0))
            .h(px(theme::ACTION_BUTTON))
            .bg(theme::SURFACE)
            .rounded(px(2.0))
            .border(px(1.0))
            .border_color(theme::BORDER)
            .shadow(theme::panel_shadow());
        for (tool, icon) in SHAPES {
            let active = self.shape == tool;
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
            menu = menu.child(
                div()
                    .id(SharedString::from(format!("shape-{icon}")))
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(theme::ACTION_BUTTON))
                    .h(px(theme::ACTION_BUTTON))
                    .rounded(px(2.0))
                    .cursor_pointer()
                    .when(active, |this| this.bg(theme::ACCENT_SOFT))
                    .hover(|this| this.bg(theme::ACCENT_SOFT))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.shape = tool;
                        this.tool = Some(tool);
                        this.menu_open = false;
                        cx.notify();
                    }))
                    .tooltip(tooltip::view(tip, self.ui_font.clone()))
                    .child(self.icons.element(
                        icon,
                        theme::TOOL_ICON,
                        if active { theme::ACCENT } else { theme::ICON },
                    )),
            );
        }
        menu.into_any_element()
    }

    pub(super) fn build_palette(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let rect = self.chrome.palette;
        let mut panel = div()
            .absolute()
            .left(px(rect.x))
            .top(px(rect.y))
            .w(px(rect.w))
            .h(px(rect.h))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .p(px(10.0))
            .bg(theme::SURFACE)
            .rounded(px(2.0))
            .border(px(1.0))
            .border_color(theme::BORDER)
            .shadow(theme::panel_shadow());

        panel = panel.child(self.palette_colors(cx));
        panel = panel.child(div().h(px(1.0)).w_full().bg(theme::BORDER));
        panel = panel.child(self.pen_slider(cx));
        panel.into_any_element()
    }

    fn palette_colors(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut colors = div().flex().items_center().justify_between().w_full();
        for (index, color) in theme::PALETTE.into_iter().enumerate() {
            colors = colors.child(
                div()
                    .id(SharedString::from(format!("color-{index}")))
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(44.0))
                    .h(px(44.0))
                    .rounded(px(3.0))
                    .cursor_pointer()
                    .when(index == self.color_index, |this| {
                        this.bg(theme::ACCENT_SOFT)
                    })
                    .hover(|this| this.bg(theme::ACCENT_SOFT))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.color_index = index;
                        cx.notify();
                    }))
                    .child(div().w(px(24.0)).h(px(24.0)).rounded(px(12.0)).bg(color)),
            );
        }
        colors.into_any_element()
    }

    fn pen_slider(&self, cx: &mut Context<Self>) -> AnyElement {
        let rect = self.chrome.palette;
        let track_w = rect.w - 52.0;
        let track_x = rect.x + 26.0;
        let sizes = [
            (2.0_f32, 8.0, 16.0, "Small pen", "Cỡ bút nhỏ"),
            (4.0_f32, 14.0, 20.0, "Medium pen", "Cỡ bút vừa"),
            (8.0_f32, 20.0, 24.0, "Large pen", "Cỡ bút lớn"),
        ];
        let mut slider = div()
            .id("pen-size")
            .relative()
            .w(px(track_w))
            .ml(px(16.0))
            .h(px(28.0))
            .cursor_pointer()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    this.stroke = stroke_at(f32::from(event.position.x), track_x, track_w);
                    cx.notify();
                }),
            )
            .on_mouse_move(
                cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                    if event.pressed_button != Some(gpui::MouseButton::Left) {
                        return;
                    }
                    let next = stroke_at(f32::from(event.position.x), track_x, track_w);
                    if (this.stroke - next).abs() > 0.01 {
                        this.stroke = next;
                        cx.notify();
                    }
                }),
            )
            .child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .top(px(13.0))
                    .w(px(track_w))
                    .h(px(2.0))
                    .bg(theme::BORDER),
            );
        for (index, (stroke, dot, _knob, en_tip, vi_tip)) in sizes.into_iter().enumerate() {
            // Keep the three marker centres on the track ends and its midpoint,
            // so the middle knob stays centred between the two end circles.
            let center = match index {
                0 => 0.0,
                2 => track_w,
                _ => track_w / 2.0,
            };
            slider =
                slider.child(self.pen_marker(cx, index, stroke, dot, (en_tip, vi_tip), center));
        }
        slider.into_any_element()
    }

    fn pen_marker(
        &self,
        cx: &mut Context<Self>,
        index: usize,
        stroke: f32,
        dot: f32,
        tip: (&'static str, &'static str),
        center: f32,
    ) -> AnyElement {
        let selected = (self.stroke - stroke).abs() < 0.1;
        let size = if selected { 26.0 } else { dot };
        let left = center - size / 2.0;
        let mut marker = div()
            .id(SharedString::from(format!("pen-{index}")))
            .absolute()
            .left(px(left))
            .top(px(14.0 - size / 2.0))
            .w(px(size))
            .h(px(size))
            .rounded(px(size / 2.0))
            .cursor_pointer()
            .tooltip(tooltip::view(
                t(&self.options.locale, tip.0, tip.1),
                self.ui_font.clone(),
            ))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.stroke = stroke;
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        if selected {
            // Same inner/outer ratio as the toolbar preview (30 px).
            let inner = pen_dot_size(stroke) * size / 30.0;
            marker = marker
                .bg(theme::SURFACE)
                .shadow(theme::panel_shadow())
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w(px(inner))
                        .h(px(inner))
                        .rounded(px(inner / 2.0))
                        .bg(theme::PALETTE[self.color_index.min(theme::PALETTE.len() - 1)]),
                );
        } else {
            marker = marker.bg(theme::ICON_MUTED);
        }
        marker.into_any_element()
    }

    pub(super) fn build_action_bar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let rect = self.chrome.actions;
        let mut bar = div()
            .absolute()
            .left(px(rect.x))
            .top(px(rect.y))
            .w(px(rect.w))
            .h(px(rect.h))
            .flex()
            .items_center()
            .gap(px(4.0))
            .px(px(4.0))
            .bg(theme::DARK)
            .rounded(px(4.0))
            .shadow(theme::panel_shadow());
        for action in action_bar_actions(&self.options) {
            let (id, icon, color, tip) = match action {
                Action::Cancel => (
                    "cancel",
                    "cancel",
                    theme::WHITE,
                    t(&self.options.locale, "Exit (ESC)", "Thoát (ESC)").to_owned(),
                ),
                Action::Forward => (
                    "forward",
                    "forward",
                    theme::WHITE,
                    t(&self.options.locale, "Forward", "Chuyển tiếp").to_owned(),
                ),
                Action::Send2me => (
                    "send2me",
                    "truyenfile",
                    theme::WHITE,
                    strings::my_cloud(&self.options),
                ),
                Action::Save => (
                    "save",
                    "save",
                    theme::WHITE,
                    t(&self.options.locale, "Save (Ctrl+S)", "Lưu (Ctrl+S)").to_owned(),
                ),
                Action::Copy => (
                    "copy",
                    "copy",
                    theme::WHITE,
                    t(&self.options.locale, "Copy (Ctrl+C)", "Sao chép (Ctrl+C)").to_owned(),
                ),
                Action::Accept => (
                    "done",
                    "done",
                    theme::DONE,
                    t(&self.options.locale, "Done (Enter)", "Xong (Enter)").to_owned(),
                ),
                Action::ForwardText => continue,
            };
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("action-{id}")))
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(theme::ACTION_BUTTON))
                    .h(px(theme::ACTION_BUTTON))
                    .rounded(px(3.0))
                    .cursor_pointer()
                    .hover(|this| this.bg(theme::WHITE.opacity(0.12)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.action(action, window, cx);
                    }))
                    .tooltip(tooltip::view(tip, self.ui_font.clone()))
                    .child(self.icons.element(icon, theme::ACTION_ICON, color)),
            );
        }
        bar.into_any_element()
    }

    pub(super) fn build_hint(&self) -> AnyElement {
        let width = 440.0_f32.min(self.win_w - 32.0);
        div()
            .absolute()
            .left(px((self.win_w - width) / 2.0))
            .top(px(28.0))
            .w(px(width))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .p(px(24.0))
            .bg(theme::HINT_BG)
            .rounded(px(4.0))
            .font_family(self.ui_font.clone())
            .text_size(px(16.0))
            .text_color(theme::WHITE)
            .child(t(
                &self.options.locale,
                "- Click & drag to select captured region",
                "- Nhấn và kéo chuột để chọn vùng màn hình cần chụp",
            ))
            .child(t(
                &self.options.locale,
                "- Hold Shift to move drawing",
                "- Giữ Shift và di chuột để di chuyển hình",
            ))
            .child(
                div()
                    .italic()
                    .text_size(px(12.0))
                    .child(strings::hint(&self.options.locale, self.hint_index)),
            )
            .child(div().mt(px(8.0)).text_size(px(18.0)).child(t(
                &self.options.locale,
                "Press ESC to exit",
                "Nhấn ESC để thoát",
            )))
            .into_any_element()
    }

    pub(super) fn build_toast(&self, text: String) -> AnyElement {
        div()
            .absolute()
            .left(px((self.win_w - 240.0) / 2.0))
            .top(px(self.win_h / 2.0 - 24.0))
            .w(px(240.0))
            .flex()
            .items_center()
            .justify_center()
            .px(px(20.0))
            .py(px(14.0))
            .rounded(px(8.0))
            .bg(theme::TOAST_BG)
            .font_family(self.ui_font.clone())
            .text_size(px(14.0))
            .font_weight(theme::medium())
            .text_color(theme::WHITE)
            .child(text)
            .into_any_element()
    }

    pub(super) fn build_ocr_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let rect = self.chrome.ocr;
        let mut panel = div()
            .absolute()
            .left(px(rect.x))
            .top(px(rect.y))
            .w(px(rect.w))
            .h(px(rect.h))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(14.0))
            .bg(theme::OCR_BG)
            .rounded(px(8.0))
            .shadow(theme::panel_shadow())
            .font_family(self.ui_font.clone());
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(theme::medium())
                        .text_color(theme::OCR_TITLE)
                        .child(t(&self.options.locale, "Content", "Nội dung")),
                )
                .child(
                    div()
                        .id("ocr-close")
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(24.0))
                        .h(px(24.0))
                        .cursor_pointer()
                        .rounded(px(12.0))
                        .hover(|this| this.bg(self.theme.border))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.ocr_text = None;
                            this.ocr_status = None;
                            cx.notify();
                        }))
                        .child(self.icons.element("close", 18.0, theme::OCR_TITLE)),
                ),
        );

        let body = self
            .ocr_text
            .clone()
            .or_else(|| self.ocr_status.clone())
            .unwrap_or_default();
        panel = panel.child(
            div()
                .flex_1()
                .w_full()
                .overflow_hidden()
                .text_size(px(13.0))
                .text_color(theme::TEXT)
                .child(body),
        );

        let mut footer = div().flex().items_center().justify_end().gap(px(18.0));
        if self.ocr_text.is_some() {
            footer = footer.child(
                div()
                    .id("ocr-copy")
                    .cursor_pointer()
                    .text_size(px(13.0))
                    .text_color(theme::OCR_LINK)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(text) = this.ocr_text.clone() {
                            this.copy_text(text);
                        }
                        this.toast(t(&this.options.locale, "Copied", "Đã sao chép"), cx);
                        cx.notify();
                    }))
                    .child(t(&self.options.locale, "Copy", "Sao chép")),
            );
            if self.options.ocr.can_share {
                footer = footer.child(
                    div()
                        .id("ocr-share")
                        .cursor_pointer()
                        .text_size(px(13.0))
                        .text_color(theme::OCR_LINK)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.action(Action::ForwardText, window, cx);
                        }))
                        .child(t(&self.options.locale, "Share", "Chia sẻ")),
                );
            }
        }
        panel = panel.child(footer);
        panel.into_any_element()
    }

    pub(super) fn ocr_available(&self) -> bool {
        self.options.ocr.enabled && self.ocr.is_some()
    }

    fn corner_triangle(color: Hsla) -> AnyElement {
        canvas(
            |_, _, _| (),
            move |bounds: Bounds<gpui::Pixels>, (), window, _| {
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                let x = bounds.origin.x;
                let y = bounds.origin.y;
                let mut builder = PathBuilder::fill();
                builder.move_to(point(x + px(w), y + px(h)));
                builder.line_to(point(x, y + px(h)));
                builder.line_to(point(x + px(w), y));
                builder.close();
                if let Ok(path) = builder.build() {
                    window.paint_path(path, color);
                }
            },
        )
        .absolute()
        .right(px(0.0))
        .bottom(px(0.0))
        .w(px(10.0))
        .h(px(10.0))
        .into_any_element()
    }

    fn shape_tooltip(&self) -> SharedString {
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

    pub(super) fn run_ocr(&mut self, cx: &mut Context<Self>) {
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
        let Some(base_image) = self.rgba_image() else {
            return;
        };
        let base =
            crate::annotate::render_crop(&base_image, sel, self.scale_x, self.scale_y, &[], None);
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
        let writer = self.writer.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { ocr.recognize(&base) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(text) if !text.trim().is_empty() => {
                        this.ocr_text = Some(text.clone());
                        this.ocr_status = None;
                        writer.send(
                            "cap:logActionOcr",
                            json!({ "action": "ocr", "length": text.len() }),
                        );
                    }
                    Ok(_) => {
                        this.ocr_status = Some(
                            t(
                                &this.options.locale,
                                "No text detected in this image",
                                "Không tìm thấy văn bản trong ảnh này",
                            )
                            .into(),
                        );
                    }
                    Err(error) => {
                        crate::log::error(format!("OCR failed: {error:#}"));
                        this.ocr_status = Some(
                            t(
                                &this.options.locale,
                                "An error occurred. Try again later.",
                                "Đã xảy ra lỗi. Vui lòng thử lại sau.",
                            )
                            .into(),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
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
}
