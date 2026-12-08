//! Voice-call window.

use super::{
    paint, pos2, theme, vec2, Action, App, ButtonStyle, Color32, Control, Icon, MenuKind, Rect,
    Stroke, StrokeKind,
};

impl App {
    pub(super) fn draw_voice(&mut self, ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
        self.draw_voice_header(ui, rect);
        self.draw_voice_buttons(ui, rect);
        self.draw_peer_notes(ui.painter(), rect);
        let _ = ctx;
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
        painter.rect_filled(chip, egui::CornerRadius::same(theme::R1 as u8), theme::C16);
        let quality = if self.texts.network.is_empty() {
            self.i18n.tr("connected")
        } else {
            &self.texts.network
        };
        paint::text_center(painter, chip, quality, theme::t3(), theme::C7);
    }

    fn draw_voice_buttons(&mut self, ui: &egui::Ui, rect: Rect) {
        let y = rect.top() + rect.height() - 130.0;
        let input = self.input_enabled();
        self.draw_voice_media_buttons(ui, rect, y, input);
        self.draw_voice_utility_buttons(ui, rect, input);
        self.draw_labels(ui.painter(), rect, y);
    }

    fn paint_media_pills(ui: &egui::Ui, rect: Rect, y: f32) {
        let painter = ui.painter();
        for x in [100.0, 308.0] {
            let pill = Rect::from_min_size(pos2(rect.left() + x, y), vec2(80.0, 40.0));
            painter.rect_filled(
                pill,
                egui::CornerRadius::same(paint::radius_u8(theme::R3)),
                Color32::from_rgb(0x1D, 0x1D, 0x1D),
            );
            painter.rect_stroke(
                pill,
                egui::CornerRadius::same(paint::radius_u8(theme::R3)),
                Stroke::new(1.0, Color32::from_rgb(0x3A, 0x3A, 0x3A)),
                StrokeKind::Inside,
            );
        }
    }

    fn draw_voice_media_buttons(&mut self, ui: &egui::Ui, rect: Rect, y: f32, input: bool) {
        Self::paint_media_pills(ui, rect, y);
        let speaker = Rect::from_min_size(pos2(rect.left() + 100.0, y), vec2(40.0, 40.0));
        if self
            .control(
                ui,
                Control {
                    rect: speaker,
                    id: 0x1201,
                    icon: if self.state.audio.speaker_off {
                        Icon::SpeakerOff
                    } else {
                        Icon::Speaker
                    },
                    enabled: self.state.is_connected(),
                    active: self.state.audio.speaker_off,
                    style: ButtonStyle::transparent(theme::R3),
                },
                input,
            )
            .clicked()
        {
            self.send(Action::Speaker {
                off: !self.state.audio.speaker_off,
            });
        }
        let speaker_drop =
            Rect::from_min_size(pos2(rect.left() + 140.0, y + 1.0), vec2(37.0, 37.0));
        if self
            .control(
                ui,
                Control {
                    rect: speaker_drop,
                    id: 0x1202,
                    icon: Icon::Caret,
                    enabled: true,
                    active: false,
                    style: ButtonStyle::transparent(theme::R0),
                },
                input,
            )
            .clicked()
        {
            self.open_device_menu(MenuKind::Speaker, speaker_drop);
        }
        self.draw_voice_end_button(ui, rect, y, input);
        let mic = Rect::from_min_size(pos2(rect.left() + 308.0, y), vec2(40.0, 40.0));
        if self
            .control(
                ui,
                Control {
                    rect: mic,
                    id: 0x1204,
                    icon: if self.state.audio.muted {
                        Icon::MicOff
                    } else {
                        Icon::Mic
                    },
                    enabled: self.state.is_connected(),
                    active: self.state.audio.muted,
                    style: ButtonStyle::transparent(theme::R3),
                },
                input,
            )
            .clicked()
        {
            self.send(Action::Mute {
                on: !self.state.audio.muted,
            });
        }
        let mic_drop = Rect::from_min_size(pos2(rect.left() + 348.0, y + 1.0), vec2(37.0, 37.0));
        if self
            .control(
                ui,
                Control {
                    rect: mic_drop,
                    id: 0x1205,
                    icon: Icon::Caret,
                    enabled: true,
                    active: false,
                    style: ButtonStyle::transparent(theme::R0),
                },
                input,
            )
            .clicked()
        {
            self.open_device_menu(MenuKind::Mic, mic_drop);
        }
    }

    fn draw_voice_end_button(&mut self, ui: &egui::Ui, rect: Rect, y: f32, input: bool) {
        let end = Rect::from_min_size(pos2(rect.left() + 204.0, y), vec2(40.0, 40.0));
        if self
            .control(
                ui,
                Control {
                    rect: end,
                    id: 0x1203,
                    icon: Icon::End,
                    enabled: !self.state.is_ended(),
                    active: false,
                    style: ButtonStyle::filled(theme::C9, theme::R3, theme::C7),
                },
                input,
            )
            .clicked()
        {
            self.send(Action::Hangup);
            self.mark_ending(ui.ctx());
        }
    }

    fn draw_voice_utility_buttons(&mut self, ui: &egui::Ui, rect: Rect, input: bool) {
        let settings = Rect::from_min_size(
            pos2(rect.left() + 414.0, rect.bottom() - 34.0),
            vec2(22.0, 22.0),
        );
        if self
            .control(
                ui,
                Control {
                    rect: settings,
                    id: 0x1206,
                    icon: Icon::Settings,
                    enabled: true,
                    active: false,
                    style: ButtonStyle::transparent(theme::R3),
                },
                input,
            )
            .clicked()
        {
            self.open_settings();
        }
        let close = Rect::from_min_size(
            pos2(rect.left() + 414.0, rect.top() + 12.0),
            vec2(24.0, 24.0),
        );
        if self
            .control(
                ui,
                Control {
                    rect: close,
                    id: 0x1207,
                    icon: Icon::Close,
                    enabled: true,
                    active: false,
                    style: ButtonStyle::filled(theme::C15, theme::R2, theme::C7),
                },
                input,
            )
            .clicked()
        {
            self.send(Action::Hangup);
            self.mark_ending(ui.ctx());
        }
    }

    fn draw_labels(&self, painter: &egui::Painter, rect: Rect, y: f32) {
        for (x, key) in [(100.0, "speaker"), (204.0, "end"), (308.0, "microphone")] {
            let label = self.i18n.tr(key);
            let label_rect =
                Rect::from_min_size(pos2(rect.left() + x - 20.0, y + 46.0), vec2(80.0, 18.0));
            paint::text_center(painter, label_rect, label, theme::t5(), theme::C7);
        }
    }
}
