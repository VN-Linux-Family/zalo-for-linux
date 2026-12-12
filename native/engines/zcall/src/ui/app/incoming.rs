//! Incoming-call notice window, following the legacy JavaScript plugin.
//!
//! The notice is a 344 px wide blue card at the top-right of the work area. A
//! 60 px avatar sits under the close button, the caller's name and the call
//! description are centred below it, the decline/answer pair starts at y=162
//! and a full-width "answer without camera" button closes the layout.

use super::{
    paint, pos2, theme, vec2, Action, App, ButtonStyle, Color32, Control, Icon, Instant, Rect,
    Sense, Stroke, StrokeKind,
};

impl App {
    pub(super) fn draw_incoming(&mut self, _ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
        let painter = ui.painter();
        paint::gradient(painter, rect, theme::C5, theme::C3, 16);
        painter.rect_filled(
            Rect::from_min_size(rect.min, vec2(rect.width(), 6.0)),
            egui::CornerRadius::ZERO,
            theme::C5,
        );
        let input = self.input_enabled();
        let no_answer = self.state.status_code == "incomingGroupUnsupported";
        let video = self.state.flags.video && !no_answer;
        self.draw_incoming_header(ui, rect, video);
        self.draw_incoming_close(ui, rect, input);
        self.draw_incoming_buttons(ui, rect, video, no_answer, input);
        if video {
            self.draw_incoming_camera_bar(ui, rect, input);
        }
    }

    fn draw_incoming_header(&self, ui: &egui::Ui, rect: Rect, video: bool) {
        let painter = ui.painter();
        let avatar_rect =
            Rect::from_center_size(pos2(rect.center().x, rect.top() + 53.0), vec2(60.0, 60.0));
        self.draw_avatar(
            ui,
            avatar_rect,
            &self.state.avatar,
            &self.texts.peer_initial,
            Color32::from_rgba_unmultiplied(255, 255, 255, 64),
        );
        painter.circle_stroke(avatar_rect.center(), 30.0, Stroke::new(1.0, theme::C18));
        let name_rect = Rect::from_min_size(
            pos2(rect.left() + 16.0, rect.top() + 87.0),
            vec2((rect.width() - 32.0).max(1.0), 24.0),
        );
        let clipped = painter.with_clip_rect(name_rect);
        paint::text_center(
            &clipped,
            name_rect,
            &self.texts.peer_name,
            theme::t1(),
            theme::C7,
        );
        let status = if self.texts.status.is_empty() {
            self.i18n.tr(if video {
                "incomingVideo"
            } else {
                "incomingVoice"
            })
        } else {
            &self.texts.status
        };
        let sub_rect = Rect::from_min_size(
            pos2(rect.left() + 12.0, rect.top() + 112.0),
            vec2((rect.width() - 24.0).max(1.0), 21.0),
        );
        let clipped = painter.with_clip_rect(sub_rect);
        paint::text_center(&clipped, sub_rect, status, theme::t3(), theme::C7);
    }

    fn draw_incoming_close(&mut self, ui: &egui::Ui, rect: Rect, input: bool) {
        let close = Rect::from_min_size(
            pos2(rect.right() - 5.0 - 24.0, rect.top() + 5.0),
            vec2(24.0, 24.0),
        );
        if self
            .control(
                ui,
                Control {
                    rect: close,
                    id: 0x1002,
                    icon: Icon::Close,
                    enabled: true,
                    active: false,
                    style: ButtonStyle::transparent(theme::R0),
                },
                input,
            )
            .clicked()
        {
            self.send(Action::Reject);
            self.mark_ending(ui.ctx());
        }
    }

    fn draw_incoming_buttons(
        &mut self,
        ui: &egui::Ui,
        rect: Rect,
        video: bool,
        no_answer: bool,
        input: bool,
    ) {
        let row_y = rect.top() + (rect.height() - 115.0).max(162.0);
        let reject_left = if no_answer {
            rect.left() + rect.width() / 2.0 - 24.0
        } else {
            rect.left() + rect.width() / 2.0 - 52.0
        };
        let reject_rect = Rect::from_min_size(pos2(reject_left, row_y), vec2(48.0, 48.0));
        if self
            .control(
                ui,
                Control {
                    rect: reject_rect,
                    id: 0x1003,
                    icon: Icon::End,
                    enabled: !self.input_flags.end.closing,
                    active: false,
                    style: ButtonStyle::transparent(theme::R4),
                },
                input,
            )
            .clicked()
        {
            self.send(Action::Reject);
            self.mark_ending(ui.ctx());
            self.state.status_code = "declined".into();
            self.rebuild_texts();
        }
        if no_answer {
            return;
        }
        let mut accept_rect =
            Rect::from_min_size(pos2(reject_rect.left() + 56.0, row_y), vec2(48.0, 48.0));
        if self
            .shake_until
            .is_some_and(|deadline| Instant::now() < deadline)
        {
            let elapsed = self.started_at.elapsed().as_secs_f32();
            accept_rect = accept_rect.translate(vec2((elapsed / 0.04).sin() * 3.0, 0.0));
        }
        if self
            .control(
                ui,
                Control {
                    rect: accept_rect,
                    id: 0x1004,
                    icon: if video {
                        Icon::AcceptVideo
                    } else {
                        Icon::AcceptAudio
                    },
                    enabled: !self.input_flags.end.closing,
                    active: false,
                    style: ButtonStyle::transparent(theme::R4),
                },
                input,
            )
            .clicked()
        {
            self.send(Action::Accept { cam_off: false });
        }
    }

    fn draw_incoming_camera_bar(&mut self, ui: &egui::Ui, rect: Rect, input: bool) {
        let bar = Rect::from_min_size(
            pos2(rect.left() + 22.0, rect.bottom() - 59.0),
            vec2(300.0, 48.0),
        );
        let response = ui.interact(bar, egui::Id::unique(0x1006u64), Sense::click());
        let bg = if response.hovered() {
            theme::C19
        } else {
            theme::C17
        };
        ui.painter()
            .rect_filled(bar, egui::CornerRadius::same(4), bg);
        ui.painter().rect_stroke(
            bar,
            egui::CornerRadius::same(4),
            Stroke::new(0.5, theme::C18),
            StrokeKind::Inside,
        );
        self.icons.paint(
            ui.painter(),
            Icon::CameraOff,
            Rect::from_center_size(pos2(bar.left() + 22.0, bar.center().y), vec2(32.0, 32.0)),
            theme::C7,
        );
        let label_rect = Rect::from_min_max(
            pos2(bar.left() + 40.0, bar.top()),
            pos2(bar.right() - 8.0, bar.bottom()),
        );
        paint::text_left(
            &ui.painter().with_clip_rect(label_rect),
            label_rect,
            self.i18n.tr("answerNoCamera"),
            theme::font_regular(17.0),
            theme::C7,
        );
        if response.clicked() && input {
            self.send(Action::Accept { cam_off: true });
        }
    }
}
