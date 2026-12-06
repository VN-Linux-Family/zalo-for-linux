//! Small dark tooltip used by the capture chrome.

use gpui::prelude::*;
use gpui::{AnyView, App, AppContext, Render, SharedString, Styled, Window, div, hsla, px};

struct TooltipView {
    text: SharedString,
    font: SharedString,
}

impl Render for TooltipView {
    fn render(&mut self, _window: &mut Window, _cx: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(4.0))
            .bg(hsla(0.0, 0.0, 0.0, 0.86))
            .font_family(self.font.clone())
            .text_size(px(12.0))
            .text_color(hsla(0.0, 0.0, 1.0, 1.0))
            .child(self.text.clone())
    }
}

pub(super) fn view(
    text: impl Into<SharedString>,
    font: SharedString,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| {
        cx.new(|_| TooltipView {
            text: text.clone(),
            font: font.clone(),
        })
        .into()
    }
}
