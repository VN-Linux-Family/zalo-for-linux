//! Voice-call window.

use super::{paint, pos2, theme, vec2, App, Color32, Rect, Stroke};

impl App {
    pub(super) fn draw_voice(&mut self, _ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
        self.draw_voice_header(ui, rect);
        self.draw_peer_notes(ui.painter(), rect);
    }

    fn draw_voice_header(&self, ui: &egui::Ui, rect: Rect) {
        let painter = ui.painter();
        painter.rect_filled(
            rect,
            egui::CornerRadius::ZERO,
            Color32::from_rgb(0x00, 0x75, 0xFF),
        );
        paint::gradient(
            painter,
            Rect::from_min_size(rect.min, vec2(rect.width(), 300.0)),
            Color32::from_rgba_unmultiplied(0x39, 0x89, 0xFF, 51),
            Color32::from_rgba_unmultiplied(0x39, 0x89, 0xFF, 0),
            20,
        );
        let avatar = Rect::from_center_size(
            pos2(rect.center().x, rect.top() + 140.0),
            vec2(120.0, 120.0),
        );
        self.draw_avatar(
            ui,
            avatar,
            &self.state.avatar,
            &self.texts.peer_initial,
            Color32::from_rgba_premultiplied(255, 255, 255, 40),
        );
        painter.circle_stroke(avatar.center(), 60.0, Stroke::new(1.5, theme::C18));
        let name_rect = Rect::from_min_size(
            pos2(rect.left() + 24.0, rect.top() + 216.0),
            vec2(rect.width() - 48.0, 28.0),
        );
        paint::text_center(
            &painter.with_clip_rect(name_rect),
            name_rect,
            &self.texts.peer_name,
            theme::t1(),
            theme::C7,
        );
        if !self.texts.status.is_empty() {
            let status = Rect::from_min_size(
                pos2(rect.left() + 24.0, rect.top() + 244.0),
                vec2(rect.width() - 48.0, 20.0),
            );
            paint::text_center(
                &painter.with_clip_rect(status),
                status,
                &self.texts.status,
                theme::t3(),
                theme::C7,
            );
        }
        let timer = Rect::from_min_size(
            pos2(rect.left() + 24.0, rect.top() + 270.0),
            vec2(rect.width() - 48.0, 24.0),
        );
        paint::text_center(painter, timer, self.texts.timer(), theme::t0(), theme::C7);
        let chip_width = 320.0_f32.min(rect.width() - 80.0);
        let chip = Rect::from_min_size(
            pos2(rect.center().x - chip_width / 2.0, rect.top() + 320.0),
            vec2(chip_width, 48.0),
        );
        painter.rect_filled(
            chip,
            egui::CornerRadius::same(paint::radius_u8(theme::R1)),
            theme::C16,
        );
        let quality = if self.texts.network.is_empty() {
            self.i18n.tr("connected")
        } else {
            &self.texts.network
        };
        paint::text_center(painter, chip, quality, theme::t3(), theme::C7);
    }
}
