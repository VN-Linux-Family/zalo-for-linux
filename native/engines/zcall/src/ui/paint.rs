//! Small immediate-mode painting helpers (no widget textures, no image decoders).

use egui::{
    pos2, vec2, Align2, Color32, CornerRadius, FontId, Id, Painter, Rect, Response, Sense, Stroke,
    StrokeKind, Ui,
};

use crate::ui::theme;

/// Every image the legacy JavaScript call UI could load, in the same order as
/// its `ICON` table, plus the controls the desktop layout adds.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Icon {
    End,
    AcceptAudio,
    AcceptVideo,
    Camera,
    CameraOff,
    CameraDisabled,
    Mic,
    MicOff,
    MicDisabled,
    MicMuted,
    MenuMic,
    MenuCamera,
    MenuSpeaker,
    Caret,
    CaretDisabled,
    Settings,
    Share,
    ShareOff,
    Grid,
    Conference,
    Pin,
    Unpin,
    Fullscreen,
    FullscreenOff,
    Close,
    Check,
    Speaker,
    SpeakerOff,
    More,
    Plus,
    Window,
}

#[derive(Clone, Copy)]
pub struct ButtonState {
    pub enabled: bool,
    pub active: bool,
    pub style: ButtonStyle,
    pub input_enabled: bool,
}

#[derive(Clone)]
pub struct TextButtonStyle {
    pub font: FontId,
    pub background: Color32,
    pub text_color: Color32,
    pub radius: f32,
}

#[derive(Clone, Copy)]
pub struct ButtonStyle {
    pub background: Option<Color32>,
    pub radius: f32,
    pub icon: Color32,
    pub border: Option<Color32>,
}

impl ButtonStyle {
    #[must_use]
    pub const fn transparent(radius: f32) -> Self {
        Self {
            background: None,
            radius,
            icon: theme::C7,
            border: None,
        }
    }

    #[must_use]
    pub const fn filled(background: Color32, radius: f32, icon: Color32) -> Self {
        Self {
            background: Some(background),
            radius,
            icon,
            border: None,
        }
    }

    #[must_use]
    pub const fn bordered(
        background: Color32,
        radius: f32,
        icon: Color32,
        border: Color32,
    ) -> Self {
        Self {
            background: Some(background),
            radius,
            icon,
            border: Some(border),
        }
    }
}

/// Draws a circular/rounded control and returns its click response.
pub fn icon_button(
    ui: &Ui,
    rect: Rect,
    id: u64,
    icon: Icon,
    icons: &crate::ui::assets::IconTextures,
    state: ButtonState,
) -> Response {
    let ButtonState {
        enabled,
        active,
        style,
        input_enabled,
    } = state;
    let response = if input_enabled && enabled {
        ui.interact(rect, Id::unique(id), Sense::click())
    } else {
        ui.interact(rect, Id::unique(id), Sense::hover())
    };
    let hovered = enabled && response.hovered();
    let down = enabled && response.is_pointer_button_down_on();
    let visual = if down {
        rect.shrink(rect.width() * 0.04)
    } else {
        rect
    };
    let background = if active {
        Some(if hovered { theme::C5 } else { theme::C3 })
    } else if let Some(base) = style.background {
        Some(if !enabled {
            theme::disabled(base)
        } else if down {
            theme::pressed(base)
        } else if hovered {
            if base == theme::C9 {
                theme::C10
            } else if base == theme::C3 {
                theme::C4
            } else {
                theme::hover(base)
            }
        } else {
            base
        })
    } else if hovered {
        Some(theme::C19)
    } else {
        None
    };
    if let Some(background) = background {
        ui.painter().rect_filled(
            visual,
            CornerRadius::same(radius_u8(style.radius)),
            background,
        );
    }
    if active || down {
        ui.painter().rect_stroke(
            visual,
            CornerRadius::same(radius_u8(style.radius)),
            Stroke::new(2.0, theme::C5),
            StrokeKind::Inside,
        );
    }
    if let Some(border) = style.border {
        ui.painter().rect_stroke(
            visual,
            CornerRadius::same(radius_u8(style.radius)),
            Stroke::new(
                0.5,
                if enabled {
                    border
                } else {
                    theme::disabled(border)
                },
            ),
            StrokeKind::Inside,
        );
    }
    let color = if enabled {
        style.icon
    } else {
        theme::disabled(style.icon)
    };
    icons.paint(ui.painter(), icon, visual, color);
    if hovered && !down && style.background.is_some() {
        ui.painter().rect_filled(
            visual,
            CornerRadius::same(radius_u8(style.radius)),
            Color32::from_white_alpha(24),
        );
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// A text pill, used for the compact/labels and menu rows.
pub fn text_button(
    ui: &Ui,
    rect: Rect,
    id: u64,
    label: &str,
    style: TextButtonStyle,
    enabled: bool,
    input_enabled: bool,
) -> Response {
    let response = if input_enabled && enabled {
        ui.interact(rect, Id::unique(id), Sense::click())
    } else {
        ui.interact(rect, Id::unique(id), Sense::hover())
    };
    let bg = if !enabled {
        theme::disabled(style.background)
    } else if response.is_pointer_button_down_on() {
        theme::pressed(style.background)
    } else if response.hovered() {
        theme::hover(style.background)
    } else {
        style.background
    };
    ui.painter()
        .rect_filled(rect, CornerRadius::same(radius_u8(style.radius)), bg);
    text_center(
        ui.painter(),
        rect,
        label,
        style.font,
        if enabled {
            style.text_color
        } else {
            theme::disabled(style.text_color)
        },
    );
    if enabled && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

#[must_use]
pub fn radius_u8(radius: f32) -> u8 {
    radius.clamp(0.0, 255.0) as u8
}

pub fn text_center(painter: &Painter, rect: Rect, text: &str, font: FontId, color: Color32) {
    painter.text(rect.center(), Align2::CENTER_CENTER, text, font, color);
}

pub fn text_left(painter: &Painter, rect: Rect, text: &str, font: FontId, color: Color32) {
    painter.text(
        pos2(rect.left(), rect.center().y),
        Align2::LEFT_CENTER,
        text,
        font,
        color,
    );
}

pub fn text_right(painter: &Painter, rect: Rect, text: &str, font: FontId, color: Color32) {
    painter.text(
        pos2(rect.right(), rect.center().y),
        Align2::RIGHT_CENTER,
        text,
        font,
        color,
    );
}

pub fn gradient(painter: &Painter, rect: Rect, top: Color32, bottom: Color32, steps: usize) {
    if steps == 0 || rect.height() <= 0.0 {
        return;
    }
    let step_h = rect.height() / theme::f32_of(steps);
    for index in 0..steps {
        let t = theme::f32_of(index) / theme::f32_of(steps.saturating_sub(1).max(1));
        let color = mix(top, bottom, t);
        let y = rect.top() + theme::f32_of(index) * step_h;
        painter.rect_filled(
            Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), step_h + 1.0)),
            CornerRadius::ZERO,
            color,
        );
    }
}

#[must_use]
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color32::from_rgba_premultiplied(
        lerp(a.r(), b.r()),
        lerp(a.g(), b.g()),
        lerp(a.b(), b.b()),
        lerp(a.a(), b.a()),
    )
}

pub fn avatar(painter: &Painter, rect: Rect, initial: &str, background: Color32) {
    painter.circle_filled(
        rect.center(),
        rect.width().min(rect.height()) / 2.0,
        background,
    );
    if !initial.is_empty() {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            initial,
            theme::font_semibold((rect.height() * 0.42).clamp(11.0, 44.0)),
            theme::C7,
        );
    }
}

pub fn state_dot(painter: &Painter, rect: Rect, color: Color32) {
    painter.circle_filled(pos2(rect.right() - 4.0, rect.top() + 4.0), 3.0, color);
}

pub fn warning_badge(painter: &Painter, rect: Rect) {
    let badge =
        Rect::from_center_size(pos2(rect.right() - 2.0, rect.top() + 2.0), vec2(10.0, 10.0));
    painter.circle_filled(badge.center(), 5.0, theme::C12);
    painter.text(
        badge.center(),
        Align2::CENTER_CENTER,
        "!",
        theme::font_semibold(8.0),
        theme::C2,
    );
}

pub fn shadow(painter: &Painter, rect: Rect) {
    for step in (1..=6u8).rev() {
        let spread = f32::from(step) * 2.0;
        let alpha = 10 * (7 - step);
        let base = theme::C20;
        painter.rect_filled(
            rect.expand(spread),
            CornerRadius::same(radius_u8(theme::R1 + spread)),
            Color32::from_rgba_premultiplied(0, 0, 0, base.a().min(alpha)),
        );
    }
}
