//! Video, group and compact call surfaces.

use super::{
    fit_rect, layout, paint, pos2, theme, vec2, Action, App, ButtonStyle, Color32, Control,
    GroupLayout, Icon, Id, MenuKind, Pos2, Rect, Sense, Stroke, StrokeKind, ViewLayout,
};
use crate::ui::window;
use serde_json::json;

impl App {
    pub(super) fn draw_compact(&mut self, ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
        if self.state.flags.group {
            self.draw_group(ctx, ui, rect);
        } else {
            self.draw_compact_media(ui, rect);
        }
        if !self.texts.timer().is_empty() {
            let chip = Rect::from_min_size(rect.min, vec2(70.0, 33.0));
            ui.painter()
                .rect_filled(chip, egui::CornerRadius::ZERO, theme::C16);
            paint::text_center(
                ui.painter(),
                chip,
                self.texts.timer(),
                theme::font_semibold(13.0),
                Color32::from_rgb(0x42, 0xD5, 0x8C),
            );
        }
        self.draw_compact_bar(ui, rect);
    }

    fn draw_compact_media(&self, ui: &egui::Ui, rect: Rect) {
        let painter = ui.painter();
        let stage = Rect::from_min_size(
            rect.min,
            vec2(rect.width(), (rect.height() - 50.0).max(1.0)),
        );
        painter.rect_filled(stage, egui::CornerRadius::ZERO, theme::C2);
        if self.state.peer.cam_off || self.texture(false, 0).is_none() {
            self.draw_avatar_background(painter, stage, &self.state.avatar);
        }
        if let Some(texture) = self.texture(false, 0) {
            if !self.state.peer.cam_off {
                let [tw, th] = texture.resolution();
                let target = fit_rect(stage, theme::f32_of(tw), theme::f32_of(th), false);
                painter.with_clip_rect(stage).image(
                    texture.id(),
                    target,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                return;
            }
        }
        self.draw_avatar(
            ui,
            Rect::from_center_size(stage.center(), vec2(64.0, 64.0)),
            &self.state.avatar,
            &self.texts.peer_initial,
            Color32::from_rgb(0x2A, 0x2F, 0x36),
        );
    }

    fn draw_compact_bar(&mut self, ui: &egui::Ui, rect: Rect) {
        let bar_color = theme::C1;
        let pill = theme::C0;
        let pill_border = theme::C18;
        let bar = Rect::from_min_size(
            pos2(rect.left(), rect.top() + (rect.height() - 50.0).max(0.0)),
            vec2(rect.width(), 50.0),
        );
        ui.painter()
            .rect_filled(bar, egui::CornerRadius::ZERO, bar_color);
        let input = self.input_enabled();
        let connected = self.state.is_connected();
        let group = self.state.flags.group;
        let show_share = self.state.local.sharing;
        let show_camera = group && !show_share;
        let width = if show_share {
            if group {
                236.0
            } else {
                184.0
            }
        } else if show_camera {
            184.0
        } else {
            132.0
        };
        let mut x = rect.left() + (rect.width() - width) / 2.0;
        let y = rect.top() + rect.height() - 50.0;
        if show_share {
            self.compact_share_button(ui, Rect::from_min_size(pos2(x, y), vec2(40.0, 40.0)), input);
            x += 40.0 + theme::G3;
        }
        if show_camera {
            self.compact_camera_button(
                ui,
                Rect::from_min_size(pos2(x, y), vec2(40.0, 40.0)),
                input,
                connected,
                pill,
                pill_border,
            );
            x += 40.0 + theme::G3;
        }
        self.compact_end_button(ui, Rect::from_min_size(pos2(x, y), vec2(40.0, 40.0)), input);
        x += 40.0 + theme::G3;
        self.compact_mic_pill(ui, pos2(x, y), input, connected, pill, pill_border);
    }

    fn compact_share_button(&mut self, ui: &egui::Ui, rect: Rect, input: bool) {
        if self
            .control(
                ui,
                Control {
                    rect,
                    id: 0x8101,
                    icon: Icon::ShareOff,
                    enabled: true,
                    active: true,
                    style: ButtonStyle::transparent(theme::R3),
                },
                input,
            )
            .clicked()
        {
            self.send(Action::ScreenStop);
        }
    }

    fn compact_camera_button(
        &mut self,
        ui: &egui::Ui,
        rect: Rect,
        input: bool,
        connected: bool,
        pill: Color32,
        border: Color32,
    ) {
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(paint::radius_u8(theme::R3)),
            pill,
        );
        ui.painter().rect_stroke(
            rect,
            egui::CornerRadius::same(paint::radius_u8(theme::R3)),
            Stroke::new(1.0, border),
            StrokeKind::Inside,
        );
        let icon = if self.state.local.camera_on {
            Icon::Camera
        } else {
            Icon::CameraOff
        };
        if self
            .control(
                ui,
                Control {
                    rect,
                    id: 0x8102,
                    icon,
                    enabled: connected,
                    active: false,
                    style: ButtonStyle::transparent(theme::R3),
                },
                input,
            )
            .clicked()
        {
            self.send(Action::Camera {
                on: !self.state.local.camera_on,
            });
        }
    }

    fn compact_end_button(&mut self, ui: &egui::Ui, rect: Rect, input: bool) {
        if self
            .control(
                ui,
                Control {
                    rect,
                    id: 0x8103,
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

    fn compact_mic_pill(
        &mut self,
        ui: &egui::Ui,
        min: Pos2,
        input: bool,
        connected: bool,
        pill: Color32,
        border: Color32,
    ) {
        let pill_rect = Rect::from_min_size(min, vec2(80.0, 40.0));
        ui.painter().rect_filled(
            pill_rect,
            egui::CornerRadius::same(paint::radius_u8(theme::R3)),
            pill,
        );
        ui.painter().rect_stroke(
            pill_rect,
            egui::CornerRadius::same(paint::radius_u8(theme::R3)),
            Stroke::new(1.0, border),
            StrokeKind::Inside,
        );
        let (mic_icon, mic_color) = if !connected {
            (Icon::MicDisabled, theme::C7)
        } else if self.state.audio.muted {
            (Icon::MicOff, theme::C9)
        } else {
            (Icon::Mic, theme::C7)
        };
        let mic = Rect::from_min_size(min, vec2(40.0, 40.0));
        if self
            .control(
                ui,
                Control {
                    rect: mic,
                    id: 0x8104,
                    icon: mic_icon,
                    enabled: connected,
                    active: false,
                    style: ButtonStyle {
                        background: None,
                        radius: theme::R3,
                        icon: mic_color,
                        border: None,
                    },
                },
                input,
            )
            .clicked()
        {
            self.send(Action::Mute {
                on: !self.state.audio.muted,
            });
        }
        let mic_drop = Rect::from_min_size(pos2(min.x + 40.0, min.y), vec2(40.0, 40.0));
        if self
            .control(
                ui,
                Control {
                    rect: mic_drop,
                    id: 0x8105,
                    icon: if connected {
                        Icon::Caret
                    } else {
                        Icon::CaretDisabled
                    },
                    enabled: connected,
                    active: false,
                    style: ButtonStyle::transparent(theme::R3),
                },
                input,
            )
            .clicked()
        {
            self.open_device_menu(MenuKind::Mic, mic_drop);
        }
    }

    pub(super) fn draw_video(&mut self, ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
        let stage = Rect::from_min_size(rect.min, vec2(rect.width(), rect.height() - 50.0));
        ui.painter()
            .rect_filled(stage, egui::CornerRadius::ZERO, theme::C0);
        let connected = self.state.is_connected();
        let peer_video = self.texture(false, 0).is_some() && !self.state.peer.cam_off;
        let self_video = self.texture(true, 0).is_some();
        let split = self.view_layout == ViewLayout::Split
            && connected
            && peer_video
            && !self.input_flags.local_hidden
            && !self.state.flags.group;
        self.draw_video_media(
            ui,
            stage,
            connected,
            peer_video,
            self_video,
            if split {
                ViewLayout::Split
            } else {
                ViewLayout::Merged
            },
        );
        self.draw_video_timer(ui.painter(), stage);
        let surface = ui.interact(stage, Id::unique(0x1200u64), Sense::click());
        if surface.double_clicked()
            && !self.flags.compact
            && !self.state.is_ended()
            && self.menu.is_none()
            && self.dialog.is_none()
        {
            self.toggle_fullscreen(ctx);
        }
        if connected {
            self.draw_self_pip(ctx, ui, rect, split);
        }
        self.draw_peer_notes(ui.painter(), stage);
    }

    fn draw_video_media(
        &self,
        ui: &egui::Ui,
        stage: Rect,
        connected: bool,
        peer_video: bool,
        self_video: bool,
        layout: ViewLayout,
    ) {
        let split = layout == ViewLayout::Split;
        let painter = ui.painter();
        if !connected {
            if self_video && !self.input_flags.local_hidden {
                if let Some(texture) = self.texture(true, 0) {
                    let [tw, th] = texture.resolution();
                    let target = fit_rect(stage, theme::f32_of(tw), theme::f32_of(th), true);
                    painter.with_clip_rect(stage).image(
                        texture.id(),
                        target,
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    painter.rect_filled(
                        stage,
                        egui::CornerRadius::ZERO,
                        Color32::from_black_alpha(89),
                    );
                }
            } else {
                self.draw_video_background(painter, stage);
            }
        } else if !peer_video {
            self.draw_video_background(painter, stage);
        }
        let peer_area = if split {
            Rect::from_min_size(stage.min, vec2(stage.width() / 2.0, stage.height()))
        } else {
            stage
        };
        if peer_video {
            self.draw_peer_video(painter, peer_area);
        } else {
            self.draw_video_avatar(ui, stage);
        }
    }

    fn draw_peer_video(&self, painter: &egui::Painter, area: Rect) {
        if let Some(texture) = self.texture(false, 0) {
            let [tw, th] = texture.resolution();
            let target = fit_rect(area, theme::f32_of(tw), theme::f32_of(th), false);
            painter.with_clip_rect(area).image(
                texture.id(),
                target,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        let label = Rect::from_min_size(
            pos2(area.left(), area.bottom() - 34.0),
            vec2(area.width(), 34.0),
        );
        painter.rect_filled(label, egui::CornerRadius::ZERO, theme::C15);
        paint::text_left(
            &painter.with_clip_rect(label),
            label.shrink2(vec2(9.0, 0.0)),
            &self.texts.peer_name,
            theme::font_regular(16.0),
            theme::C7,
        );
    }

    fn draw_video_avatar(&self, ui: &egui::Ui, stage: Rect) {
        let avatar = Rect::from_center_size(
            pos2(stage.center().x, stage.top() + 64.0 + 42.0),
            vec2(84.0, 84.0),
        );
        self.draw_avatar(
            ui,
            avatar,
            &self.state.avatar,
            &self.texts.peer_initial,
            Color32::from_rgb(0x2A, 0x2F, 0x36),
        );
        if self.texts.status.is_empty() {
            return;
        }
        let status_rect = Rect::from_min_size(
            pos2(stage.left(), stage.top() + 161.0),
            vec2(stage.width(), 20.0),
        );
        paint::text_center(
            &ui.painter().with_clip_rect(status_rect),
            status_rect,
            &self.texts.status,
            theme::font_regular(16.0),
            theme::C7,
        );
    }

    fn draw_video_timer(&self, painter: &egui::Painter, stage: Rect) {
        if self.texts.timer().is_empty() {
            return;
        }
        let chip = Rect::from_min_size(stage.min, vec2(70.0, 33.0));
        painter.rect_filled(chip, egui::CornerRadius::ZERO, theme::C16);
        paint::text_center(
            painter,
            chip,
            self.texts.timer(),
            theme::font_semibold(13.0),
            Color32::from_rgb(0x42, 0xD5, 0x8C),
        );
    }

    fn draw_video_background(&self, painter: &egui::Painter, stage: Rect) {
        let avatar = if self.state.avatar.is_empty() {
            self.state.self_avatar.as_str()
        } else {
            self.state.avatar.as_str()
        };
        painter.rect_filled(stage, egui::CornerRadius::ZERO, theme::C2);
        self.draw_avatar_background(painter, stage, avatar);
    }

    fn paint_self_pip(&mut self, ui: &egui::Ui, pip: Rect, split: bool) {
        let painter = ui.painter();
        let radius = if split { 0.0 } else { 8.0 };
        painter.rect_filled(
            pip,
            egui::CornerRadius::same(paint::radius_u8(radius)),
            theme::C2,
        );
        if let Some(texture) = self.texture(true, 0) {
            let [tw, th] = texture.resolution();
            let target = fit_rect(
                pip,
                theme::f32_of(tw),
                theme::f32_of(th),
                !split && !self.state.local.sharing,
            );
            let clipped = painter.with_clip_rect(pip);
            clipped.image(
                texture.id(),
                target,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            self.draw_avatar(
                ui,
                Rect::from_center_size(pip.center(), vec2(44.0, 44.0)),
                &self.state.self_avatar,
                &self.texts.self_initial,
                Color32::from_rgb(0x2A, 0x2F, 0x36),
            );
        }
        let (label_h, label_font, label_bg) = if split {
            (
                34.0,
                theme::font_regular(16.0),
                Color32::from_rgba_premultiplied(0, 0, 0, 191),
            )
        } else {
            (26.0, theme::font_regular(14.0), theme::C15)
        };
        let label = Rect::from_min_size(
            pos2(pip.left(), pip.bottom() - label_h),
            vec2(pip.width(), label_h),
        );
        painter.rect_filled(
            label,
            egui::CornerRadius::same(if split { 0 } else { 4 }),
            label_bg,
        );
        paint::text_left(
            painter,
            label.shrink2(vec2(8.0, 0.0)),
            self.i18n.tr("self"),
            label_font,
            theme::C7,
        );
        if !split {
            painter.rect_stroke(
                pip,
                egui::CornerRadius::same(paint::radius_u8(radius)),
                Stroke::new(1.0, theme::C18),
                StrokeKind::Inside,
            );
        }
    }

    fn draw_self_pip(&mut self, ctx: &egui::Context, ui: &egui::Ui, rect: Rect, split: bool) {
        let stage_height = (rect.height() - 50.0).max(1.0);
        let pip = if split {
            window::rect(
                pos2(rect.left() + rect.width() / 2.0, rect.top()),
                vec2(rect.width() / 2.0, stage_height),
            )
        } else {
            let width = (rect.width() / 6.0).max(170.0);
            let size = window::snap_size(vec2(width, width * 9.0 / 16.0));
            window::rect(
                pos2(rect.right() - size.x - theme::G4, rect.top() + theme::G4),
                size,
            )
        };
        if self.input_flags.local_hidden {
            let show = Rect::from_min_size(
                pos2(rect.right() - 32.0, rect.top() + 18.0),
                vec2(24.0, 24.0),
            );
            if self
                .control(
                    ui,
                    Control {
                        rect: show,
                        id: 0x1101,
                        icon: Icon::Fullscreen,
                        enabled: true,
                        active: false,
                        style: ButtonStyle::bordered(
                            theme::C15,
                            theme::R2,
                            theme::C7,
                            Color32::TRANSPARENT,
                        ),
                    },
                    self.input_enabled(),
                )
                .clicked()
            {
                self.input_flags.local_hidden = false;
            }
            return;
        }
        self.paint_self_pip(ui, pip, split);
        let hide = Rect::from_min_size(pos2(pip.right() - 24.0, pip.top() + 0.0), vec2(24.0, 24.0));
        if self
            .control(
                ui,
                Control {
                    rect: hide,
                    id: 0x1102,
                    icon: if self.input_flags.local_hidden {
                        Icon::Fullscreen
                    } else {
                        Icon::FullscreenOff
                    },
                    enabled: true,
                    active: false,
                    style: ButtonStyle::bordered(
                        theme::C15,
                        theme::R2,
                        theme::C7,
                        Color32::TRANSPARENT,
                    ),
                },
                self.input_enabled(),
            )
            .clicked()
        {
            self.input_flags.local_hidden = true;
        }
        let _ = ctx;
    }

    pub(super) fn draw_group(&mut self, ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
        let painter = ui.painter();
        let stage = Rect::from_min_size(rect.min, vec2(rect.width(), rect.height() - 50.0));
        painter.rect_filled(stage, egui::CornerRadius::ZERO, theme::C0);
        let count = self.state.members.len() + 1;
        if self.group_layout == GroupLayout::Conference {
            let main_index = self.conference_main_index(count);
            let layout = layout::conference_layout(count - 1, stage.width(), stage.height());
            if !layout.valid {
                return;
            }
            self.draw_tile(ctx, ui, layout.main, main_index);
            let mut thumb = 0;
            for index in 0..count {
                if index == main_index {
                    continue;
                }
                let cell = layout::conference_thumb(&layout, thumb);
                self.draw_tile(
                    ctx,
                    ui,
                    Rect::from_min_size(
                        pos2(stage.left() + cell.left(), stage.top() + cell.top()),
                        cell.size(),
                    ),
                    index,
                );
                thumb += 1;
            }
        } else {
            let layout = layout::grid_layout(count, stage.width(), stage.height());
            if !layout.valid || layout.rows == 0 {
                return;
            }
            for index in 0..count {
                let cell = layout::grid_cell(&layout, index);
                self.draw_tile(
                    ctx,
                    ui,
                    Rect::from_min_size(
                        pos2(stage.left() + cell.left(), stage.top() + cell.top()),
                        cell.size(),
                    ),
                    index,
                );
            }
        }
        if !self.flags.compact {
            self.draw_peer_notes(ui.painter(), stage);
        }
    }

    fn conference_main_index(&self, count: usize) -> usize {
        if let Some(pinned) = self.pinned {
            if self.state.self_uid != 0 && pinned == self.state.self_uid {
                return 0;
            }
            if let Some(index) = self.index_for_src(pinned) {
                return index;
            }
        }
        if let Some(talking) = self.talking {
            if let Some(index) = self.index_for_src(talking) {
                return index;
            }
        }
        usize::from(count > 1)
    }

    fn index_for_src(&self, src: u32) -> Option<usize> {
        self.state
            .members
            .iter()
            .position(|member| member.src.parse::<u32>().is_ok_and(|value| value == src))
            .map(|index| index + 1)
    }

    fn draw_tile(&mut self, ctx: &egui::Context, ui: &egui::Ui, rect: Rect, index: usize) {
        let is_self = index == 0;
        let src = self
            .state
            .members
            .get(index.saturating_sub(1))
            .and_then(|member| member.src.parse::<u32>().ok())
            .unwrap_or(0);
        self.paint_tile(ui, rect, index);
        self.handle_tile_click(ui, rect, index, is_self, src);
        if !is_self && src != 0 {
            self.report_tile_width(ctx, rect, src);
        }
    }

    fn paint_tile(&self, ui: &egui::Ui, rect: Rect, index: usize) {
        let is_self = index == 0;
        let member = if is_self {
            None
        } else {
            self.state.members.get(index - 1)
        };
        let src = member
            .and_then(|member| member.src.parse::<u32>().ok())
            .unwrap_or(0);
        let muted = if is_self {
            self.state.audio.muted
        } else {
            member.is_some_and(|m| m.media.muted)
        };
        let cam_off = if is_self {
            !self.state.local.camera_on && !self.state.local.sharing
        } else {
            member.is_some_and(|m| m.media.cam_off)
        };
        let speaking = !is_self && src != 0 && self.talking == Some(src);
        let key = if is_self { self.state.self_uid } else { src };
        let selected = (is_self || src != 0) && self.selected_tile == Some(key);
        let pinned = (is_self || src != 0) && self.pinned == Some(key);
        let painter = ui.painter();
        let name = if is_self {
            self.i18n.tr("self")
        } else {
            self.texts
                .members
                .get(index - 1)
                .map_or(self.i18n.tr("member"), |text| text.name.as_str())
        };
        let texture = if is_self {
            self.texture(true, 0)
        } else {
            self.texture(false, src)
        };
        painter.rect_filled(rect, egui::CornerRadius::same(8), theme::C1);
        let no_video = texture.is_none() || cam_off;
        if no_video {
            let avatar_url = if is_self {
                self.state.self_avatar.as_str()
            } else {
                member.map_or("", |member| member.avatar.as_str())
            };
            self.draw_avatar_background(painter, rect, avatar_url);
        }
        if let Some(texture) = texture {
            if !cam_off {
                let [tw, th] = texture.resolution();
                let cover = (tw >= th) == (rect.width() >= rect.height())
                    || (is_self && self.state.local.sharing);
                let target = fit_rect(rect, theme::f32_of(tw), theme::f32_of(th), cover);
                painter.with_clip_rect(rect).image(
                    texture.id(),
                    target,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        }
        if no_video {
            self.paint_tile_avatar(ui, rect, index, is_self, member);
            self.paint_tile_status(painter, rect, index, is_self);
        }
        self.paint_tile_label(painter, rect, name, muted);
        if selected {
            painter.rect_stroke(
                rect,
                egui::CornerRadius::same(8),
                Stroke::new(2.0, theme::C5),
                StrokeKind::Inside,
            );
        } else if speaking {
            painter.rect_stroke(
                rect,
                egui::CornerRadius::same(8),
                Stroke::new(1.5, theme::C5),
                StrokeKind::Inside,
            );
        }
        if is_self || src != 0 {
            let pin = tile_pin_rect(rect);
            painter.circle_filled(
                pin.center(),
                12.0,
                if pinned { theme::C3 } else { theme::C15 },
            );
            self.icons.paint(
                painter,
                if pinned { Icon::Unpin } else { Icon::Pin },
                pin.shrink(3.0),
                theme::C7,
            );
        }
    }

    fn paint_tile_avatar(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        index: usize,
        is_self: bool,
        member: Option<&crate::ui::state::Member>,
    ) {
        let avatar_size = (rect.height() * 0.35).round().max(1.0);
        let initial = if is_self {
            self.texts.self_initial.as_str()
        } else {
            self.texts
                .members
                .get(index - 1)
                .map_or("", |text| text.initial.as_str())
        };
        let avatar_url = if is_self {
            self.state.self_avatar.as_str()
        } else {
            member.map_or("", |member| member.avatar.as_str())
        };
        let avatar_rect = Rect::from_center_size(rect.center(), vec2(avatar_size, avatar_size));
        self.draw_avatar(ui, avatar_rect, avatar_url, initial, theme::C0);
        ui.painter().circle_stroke(
            avatar_rect.center(),
            avatar_size / 2.0,
            Stroke::new(2.0, theme::C7),
        );
    }

    fn paint_tile_status(&self, painter: &egui::Painter, rect: Rect, index: usize, is_self: bool) {
        if is_self {
            return;
        }
        let Some(text) = self.texts.members.get(index - 1) else {
            return;
        };
        if text.status.is_empty() {
            return;
        }
        let avatar_size = (rect.height() * 0.35).round();
        let top = rect.top()
            + rect.height() / 2.0
            + avatar_size / 2.0
            + (rect.height() * 0.04).clamp(4.0, 8.0);
        let font_size = (avatar_size * 0.22).round().clamp(11.0, 14.0);
        let status = Rect::from_min_size(
            pos2(rect.left() + 8.0, top),
            vec2((rect.width() - 16.0).max(1.0), 18.0),
        );
        paint::text_center(
            &painter.with_clip_rect(status),
            status,
            &text.status,
            theme::font_regular(font_size),
            theme::C8,
        );
    }

    fn paint_tile_label(&self, painter: &egui::Painter, rect: Rect, name: &str, muted: bool) {
        let label = Rect::from_min_size(
            pos2(rect.left(), rect.bottom() - 21.0),
            vec2(rect.width(), 21.0),
        );
        painter.rect_filled(label, egui::CornerRadius::ZERO, theme::C15);
        let text_area = Rect::from_min_max(
            pos2(label.left() + 5.0, label.top()),
            pos2(
                (label.right() - if muted { 23.0 } else { 5.0 }).max(label.left() + 5.0),
                label.bottom(),
            ),
        );
        paint::text_left(
            &painter.with_clip_rect(text_area),
            text_area,
            name,
            theme::t3(),
            theme::C7,
        );
        if muted {
            let hit = tile_mute_rect(rect, name);
            let icon = Rect::from_center_size(hit.center(), vec2(14.0, 14.0));
            self.icons.paint(painter, Icon::MicMuted, icon, theme::C7);
        }
    }

    fn handle_tile_click(
        &mut self,
        ui: &egui::Ui,
        rect: Rect,
        index: usize,
        is_self: bool,
        src: u32,
    ) {
        let response = ui.interact(rect, Id::unique(0x2000 + index as u64), Sense::click());
        let key = if is_self { self.state.self_uid } else { src };
        let name = if is_self {
            self.i18n.tr("self")
        } else {
            self.texts
                .members
                .get(index.saturating_sub(1))
                .map_or(self.i18n.tr("member"), |text| text.name.as_str())
        };
        let is_muted = if is_self {
            self.state.audio.muted
        } else {
            self.state
                .members
                .get(index.saturating_sub(1))
                .is_some_and(|member| member.media.muted)
        };
        if response.secondary_clicked() && !is_self && self.state.flags.host && src != 0 {
            self.open_member_menu(
                src,
                response.interact_pointer_pos().unwrap_or(rect.center()),
            );
            return;
        }
        if !response.clicked() && !response.double_clicked() {
            return;
        }
        let pointer = response.interact_pointer_pos().unwrap_or(rect.center());
        if tile_pin_rect(rect).contains(pointer) {
            if self.pinned == Some(key) {
                self.pinned = None;
            } else {
                self.pinned = Some(key);
                self.group_layout = GroupLayout::Conference;
            }
            self.send(Action::Log("group tile pin"));
            return;
        }
        if is_muted
            && !is_self
            && self.state.flags.host
            && src != 0
            && tile_mute_rect(rect, name).contains(pointer)
        {
            let on = !self
                .state
                .members
                .get(index.saturating_sub(1))
                .is_some_and(|member| member.media.muted);
            let action = json!({"action":"muteMember","userId":src.to_string(),"on":on})
                .to_string()
                .into_bytes();
            self.send_raw(action);
            return;
        }
        if response.double_clicked() {
            self.pinned = Some(key);
            self.group_layout = GroupLayout::Conference;
            self.selected_tile = Some(key);
            self.send(Action::Log("group tile pin"));
        } else {
            self.selected_tile = Some(key);
            self.send(Action::Log("group tile selected"));
        }
    }

    fn report_tile_width(&mut self, ctx: &egui::Context, rect: Rect, src: u32) {
        let width = (rect.width() * ctx.pixels_per_point()).round() as u32;
        let entry = self
            .reported_widths
            .iter_mut()
            .find(|(known, _)| *known == src);
        match entry {
            Some((_, known_width)) if *known_width == width => {}
            Some((_, known_width)) => {
                *known_width = width;
                self.send(Action::Tile { src, width });
            }
            None => {
                self.reported_widths.push((src, width));
                self.send(Action::Tile { src, width });
            }
        }
    }
}

fn tile_pin_rect(tile: Rect) -> Rect {
    Rect::from_min_size(
        pos2(tile.right() - 32.0, tile.top() + 8.0),
        vec2(24.0, 24.0),
    )
}

fn tile_mute_rect(tile: Rect, name: &str) -> Rect {
    let label = Rect::from_min_size(
        pos2(tile.left(), tile.bottom() - 21.0),
        vec2(tile.width(), 21.0),
    );
    let width = theme::f32_of(name.chars().count()) * 7.0;
    let icon_left = (label.left() + 5.0 + width + 4.0).min(label.right() - 19.0);
    Rect::from_center_size(pos2(icon_left + 7.0, label.center().y), vec2(24.0, 24.0))
}
