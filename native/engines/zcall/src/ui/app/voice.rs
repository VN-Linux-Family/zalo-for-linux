//! Voice-call window, following the legacy JavaScript plugin layout.
//!
//! The whole picture area is black with the caller's blurred avatar behind it.
//! The avatar is centred below the top edge (125 px while ringing, 160 px once
//! connected) and the call status sits directly under it. The timer is a small
//! green label in the top-left corner and the peer-state chips are centred at
//! the top; the toolbar is painted by the coordinator above this surface.

use super::{fit_rect, paint, pos2, theme, vec2, App, Color32, Rect, Stroke};

const TIMER_GREEN: Color32 = Color32::from_rgb(0x42, 0xD5, 0x8C);
const AVATAR_BACKGROUND: Color32 = Color32::from_rgb(0x2A, 0x2A, 0x2A);
const RING_IDLE: Color32 = Color32::from_rgba_premultiplied(150, 150, 150, 140);

impl App {
    pub(super) fn draw_voice(&mut self, _ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
        let stage = Rect::from_min_size(
            rect.min,
            vec2(rect.width(), (rect.height() - 50.0).max(1.0)),
        );
        self.draw_voice_background(ui, stage);
        self.draw_voice_center(ui, stage);
        self.draw_voice_timer(ui, stage);
        self.draw_peer_notes(ui.painter(), stage);
    }

    fn draw_voice_background(&self, ui: &egui::Ui, stage: Rect) {
        let painter = ui.painter();
        painter.rect_filled(stage, egui::CornerRadius::ZERO, theme::C2);
        // A voice call uses our own avatar first, like the legacy renderer.
        let avatar = if self.state.self_avatar.is_empty() {
            self.state.avatar.as_str()
        } else {
            self.state.self_avatar.as_str()
        };
        let Some(texture) = self.avatar_backgrounds.get(avatar) else {
            return;
        };
        let [width, height] = texture.resolution();
        let outer = stage.expand(60.0);
        let target = fit_rect(outer, theme::f32_of(width), theme::f32_of(height), true);
        painter.with_clip_rect(stage).image(
            texture.id(),
            target,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            // The asset is pre-blurred; brightness 0.32 matches the old CSS.
            Color32::from_rgb(82, 82, 82),
        );
    }

    fn draw_voice_center(&self, ui: &egui::Ui, stage: Rect) {
        let connected = self.state.is_connected();
        let diameter = if connected { 160.0 } else { 125.0 };
        let top = if connected { 232.0 } else { 265.0 };
        let avatar = Rect::from_min_size(
            pos2(
                stage.left() + (stage.width() - diameter) / 2.0,
                stage.top() + top,
            ),
            vec2(diameter, diameter),
        );
        self.draw_avatar(
            ui,
            avatar,
            &self.state.avatar,
            &self.texts.peer_initial,
            AVATAR_BACKGROUND,
        );
        if connected {
            ui.painter().circle_stroke(
                avatar.center(),
                diameter / 2.0,
                Stroke::new(2.0, theme::C7),
            );
        } else {
            ui.painter().circle_stroke(
                avatar.center(),
                diameter / 2.0 - 3.0,
                Stroke::new(6.0, RING_IDLE),
            );
        }
        if connected || self.texts.status.is_empty() {
            return;
        }
        let status = Rect::from_min_size(
            pos2(stage.left(), stage.top() + 390.0),
            vec2(stage.width(), 20.0),
        );
        paint::text_center(
            &ui.painter().with_clip_rect(status),
            status,
            &self.texts.status,
            theme::font_regular(16.0),
            theme::C7,
        );
    }

    fn draw_voice_timer(&self, ui: &egui::Ui, stage: Rect) {
        let timer = self.texts.timer();
        if timer.is_empty() {
            return;
        }
        let rect = Rect::from_min_size(
            pos2(stage.left() + 17.0, stage.top() + 8.0),
            vec2(90.0, 18.0),
        );
        paint::text_left(
            ui.painter(),
            rect,
            timer,
            theme::font_semibold(13.0),
            TIMER_GREEN,
        );
    }
}
