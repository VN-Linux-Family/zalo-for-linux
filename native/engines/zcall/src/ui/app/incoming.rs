//! Incoming-call notice window.

use super::{
    paint, pos2, theme, vec2, Action, App, ButtonStyle, Color32, Control, Icon, Id, Instant,
    MenuKind, Rect, Sense, Stroke, StrokeKind,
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
        self.draw_incoming_chrome(ui, rect, input);
        self.draw_incoming_buttons(ui, rect, video, no_answer, input);
        if video {
            self.draw_incoming_camera_bar(ui, rect, input);
        }
    }

    fn draw_incoming_header(&self, ui: &egui::Ui, rect: Rect, video: bool) {
        let painter = ui.painter();
        let avatar_rect =
            Rect::from_center_size(pos2(rect.center().x, rect.top() + 54.0), vec2(60.0, 60.0));
        self.draw_avatar(
            ui,
            avatar_rect,
            &self.state.avatar,
            &self.texts.peer_initial,
            Color32::from_rgba_premultiplied(255, 255, 255, 64),
        );
        painter.circle_stroke(avatar_rect.center(), 30.0, Stroke::new(1.0, theme::C18));
        let name_rect = Rect::from_min_size(
            pos2(rect.left() + 22.0, rect.top() + 96.0),
            vec2(rect.width() - 44.0, 28.0),
        );
        let clipped = painter.with_clip_rect(name_rect);
        paint::text_center(
            &clipped,
            name_rect,
            &self.texts.peer_name,
            theme::t0(),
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
            pos2(rect.left() + 22.0, rect.top() + 124.0),
            vec2(rect.width() - 44.0, 20.0),
        );
        let clipped = painter.with_clip_rect(sub_rect);
        paint::text_center(&clipped, sub_rect, status, theme::t3(), theme::C7);
    }

    fn draw_incoming_chrome(&mut self, ui: &egui::Ui, rect: Rect, input: bool) {
        let settings = Rect::from_min_size(
            pos2(rect.right() - 32.0, rect.top() + 12.0),
            vec2(22.0, 22.0),
        );
        if self
            .control(
                ui,
                Control {
                    rect: settings,
                    id: 0x1001,
                    icon: Icon::Settings,
                    enabled: true,
                    active: false,
                    style: ButtonStyle::bordered(
                        theme::C15,
                        theme::R3,
                        theme::C7,
                        Color32::TRANSPARENT,
                    ),
                },
                input,
            )
            .clicked()
        {
            self.open_device_menu(MenuKind::All, settings);
        }
        let close =
            Rect::from_min_size(pos2(rect.left() + 5.0, rect.top() + 5.0), vec2(24.0, 24.0));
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
        let row_y = rect.top() + rect.height() - 115.0;
        let answer_rect = if video {
            Rect::from_min_size(pos2(rect.center().x - 24.0, row_y), vec2(48.0, 48.0))
        } else {
            Rect::from_min_size(pos2(rect.center().x + 4.0, row_y), vec2(48.0, 48.0))
        };
        let reject_rect = if video {
            Rect::from_min_size(pos2(rect.center().x - 72.0, row_y), vec2(48.0, 48.0))
        } else {
            Rect::from_min_size(pos2(rect.center().x - 52.0, row_y), vec2(48.0, 48.0))
        };
        if self
            .control(
                ui,
                Control {
                    rect: reject_rect,
                    id: 0x1003,
                    icon: Icon::End,
                    enabled: !self.input_flags.end.closing,
                    active: false,
                    style: ButtonStyle::filled(theme::C9, theme::R4, theme::C7),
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
        let mut answer = answer_rect;
        if self
            .shake_until
            .is_some_and(|deadline| Instant::now() < deadline)
        {
            let elapsed = self.started_at.elapsed().as_secs_f32();
            answer = answer.translate(vec2((elapsed / 0.04).sin() * 3.0, 0.0));
        }
        if self
            .control(
                ui,
                Control {
                    rect: answer,
                    id: 0x1004,
                    icon: if video {
                        Icon::AcceptVideo
                    } else {
                        Icon::AcceptAudio
                    },
                    enabled: !self.input_flags.end.closing,
                    active: false,
                    style: ButtonStyle::filled(theme::C11, theme::R4, theme::C7),
                },
                input,
            )
            .clicked()
        {
            self.send(Action::Accept {
                cam_off: self.state.session.cam_start_off,
            });
        }
        if video {
            let video_rect =
                Rect::from_min_size(pos2(rect.center().x + 24.0, row_y), vec2(48.0, 48.0));
            if self
                .control(
                    ui,
                    Control {
                        rect: video_rect,
                        id: 0x1005,
                        icon: Icon::AcceptVideo,
                        enabled: !self.input_flags.end.closing,
                        active: false,
                        style: ButtonStyle::filled(theme::C11, theme::R4, theme::C7),
                    },
                    input,
                )
                .clicked()
            {
                self.send(Action::Accept { cam_off: false });
            }
        }
    }

    fn draw_incoming_camera_bar(&mut self, ui: &egui::Ui, rect: Rect, input: bool) {
        let painter = ui.painter();
        let bar = Rect::from_min_size(
            pos2(rect.left() + 22.0, rect.bottom() - 59.0),
            vec2(300.0, 48.0),
        );
        let bg = if self.state.session.cam_start_off {
            theme::C3
        } else {
            theme::C17
        };
        painter.rect_filled(bar, egui::CornerRadius::same(8), bg);
        painter.rect_stroke(
            bar,
            egui::CornerRadius::same(8),
            Stroke::new(0.5, theme::C18),
            StrokeKind::Inside,
        );
        self.icons.paint(
            painter,
            Icon::CameraOff,
            Rect::from_center_size(pos2(bar.left() + 26.0, bar.center().y), vec2(22.0, 22.0)),
            theme::C7,
        );
        let label = self.i18n.tr("answerNoCamera");
        let label_rect = Rect::from_min_max(
            pos2(bar.left() + 42.0, bar.top()),
            pos2(bar.right() - 8.0, bar.bottom()),
        );
        let clipped = painter.with_clip_rect(label_rect);
        paint::text_left(&clipped, label_rect, label, theme::t3(), theme::C7);
        if ui
            .interact(bar, Id::unique(0x1006u64), Sense::click())
            .clicked()
            && input
        {
            self.state.session.cam_start_off = !self.state.session.cam_start_off;
        }
    }
}
