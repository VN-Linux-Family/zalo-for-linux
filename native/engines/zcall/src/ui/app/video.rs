//! Video, group and compact call surfaces.

use super::{
    fit_rect, layout, paint, pos2, theme, vec2, Action, App, ButtonStyle, Color32, Control,
    GroupLayout, Icon, Id, Rect, Sense, Stroke, StrokeKind,
};
use crate::ui::window;

impl App {
    pub(super) fn draw_compact(&mut self, _ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
        self.draw_compact_media(ui, rect);
        let chip = Rect::from_min_size(
            pos2(rect.left() + 10.0, rect.top() + 10.0),
            vec2(64.0, 24.0),
        );
        ui.painter()
            .rect_filled(chip, egui::CornerRadius::same(4), theme::C16);
        paint::text_center(
            ui.painter(),
            chip,
            self.texts.timer(),
            theme::t4(),
            theme::C7,
        );
        self.draw_compact_buttons(ui, rect);
    }

    fn draw_compact_media(&self, ui: &egui::Ui, rect: Rect) {
        let painter = ui.painter();
        paint::gradient(
            painter,
            rect,
            Color32::from_rgb(0x0B, 0x0E, 0x0F),
            Color32::from_rgb(0x26, 0x31, 0x34),
            10,
        );
        if self.state.peer.cam_off || self.texture(false, 0).is_none() {
            self.draw_avatar_background(painter, rect, &self.state.avatar);
        }
        if let Some(texture) = self.texture(false, 0) {
            if !self.state.peer.cam_off {
                let [tw, th] = texture.resolution();
                let target = fit_rect(rect, theme::f32_of(tw), theme::f32_of(th), true);
                painter.with_clip_rect(rect).image(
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
            Rect::from_center_size(rect.center(), vec2(64.0, 64.0)),
            &self.state.avatar,
            &self.texts.peer_initial,
            Color32::from_rgb(0x2A, 0x2F, 0x36),
        );
    }

    fn draw_compact_buttons(&mut self, ui: &egui::Ui, rect: Rect) {
        let input = self.input_enabled();
        let max = Rect::from_min_size(
            pos2(rect.left() + 250.0, rect.top() + 10.0),
            vec2(40.0, 40.0),
        );
        if self
            .control(
                ui,
                Control {
                    rect: max,
                    id: 0x8001,
                    icon: Icon::Fullscreen,
                    enabled: true,
                    active: false,
                    style: ButtonStyle::filled(theme::C15, theme::R3, theme::C7),
                },
                input,
            )
            .clicked()
        {
            self.set_compact(false);
        }
        let share = Rect::from_min_size(
            pos2(rect.left() + 196.0, rect.bottom() - 50.0),
            vec2(40.0, 40.0),
        );
        if self
            .control(
                ui,
                Control {
                    rect: share,
                    id: 0x8002,
                    icon: if self.state.local.sharing {
                        Icon::ShareOff
                    } else {
                        Icon::Share
                    },
                    enabled: self.state.is_connected(),
                    active: self.state.local.sharing,
                    style: ButtonStyle::filled(theme::C15, theme::R3, theme::C7),
                },
                input,
            )
            .clicked()
        {
            if self.state.local.sharing {
                self.send(Action::ScreenStop);
            } else {
                self.open_share_menu(share);
            }
        }
        let end = Rect::from_min_size(
            pos2(rect.left() + 252.0, rect.bottom() - 50.0),
            vec2(40.0, 40.0),
        );
        if self
            .control(
                ui,
                Control {
                    rect: end,
                    id: 0x8003,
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

    pub(super) fn draw_video(&mut self, ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
        let painter = ui.painter();
        let stage = Rect::from_min_size(rect.min, vec2(rect.width(), rect.height() - 50.0));
        painter.rect_filled(stage, egui::CornerRadius::ZERO, theme::C0);
        let connected = self.state.is_connected();
        // Ringing/outgoing with our camera on: our preview fills the stage.
        if !connected && !self.input_flags.local_hidden {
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
                    Color32::from_black_alpha(90),
                );
            }
        }
        let video_shown = self
            .texture(false, 0)
            .filter(|_| !self.state.peer.cam_off)
            .map(|texture| {
                let [tw, th] = texture.resolution();
                let target = fit_rect(stage, theme::f32_of(tw), theme::f32_of(th), false);
                painter.with_clip_rect(stage).image(
                    texture.id(),
                    target,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            })
            .is_some();
        if video_shown {
            let label = Rect::from_min_size(
                pos2(stage.left(), stage.bottom() - 34.0),
                vec2(stage.width(), 34.0),
            );
            painter.rect_filled(label, egui::CornerRadius::ZERO, theme::C15);
            paint::text_left(
                painter,
                label.shrink2(vec2(9.0, 0.0)),
                &self.texts.peer_name,
                theme::font_regular(16.0),
                theme::C7,
            );
        } else {
            let avatar = Rect::from_center_size(
                pos2(stage.center().x, stage.top() + 106.0),
                vec2(84.0, 84.0),
            );
            self.draw_avatar(
                ui,
                avatar,
                &self.state.avatar,
                &self.texts.peer_initial,
                Color32::from_rgb(0x2A, 0x2F, 0x36),
            );
            if !self.texts.status.is_empty() {
                let status_rect = Rect::from_min_size(
                    pos2(stage.left() + 24.0, stage.top() + 171.0),
                    vec2(stage.width() - 48.0, 20.0),
                );
                paint::text_center(
                    &painter.with_clip_rect(status_rect),
                    status_rect,
                    &self.texts.status,
                    theme::t3(),
                    theme::C7,
                );
            }
        }
        if !self.texts.timer().is_empty() {
            let chip = Rect::from_min_size(stage.min, vec2(70.0, 33.0));
            painter.rect_filled(chip, egui::CornerRadius::ZERO, theme::C16);
            paint::text_center(painter, chip, self.texts.timer(), theme::t4(), theme::C7);
        }
        self.draw_peer_notes(painter, stage);
        self.draw_self_pip(ctx, ui, rect);
        let _ = ctx;
    }

    fn paint_self_pip(&mut self, ui: &egui::Ui, pip: Rect) {
        let painter = ui.painter();
        painter.rect_filled(pip, egui::CornerRadius::same(8), theme::C2);
        if let Some(texture) = self.texture(true, 0) {
            let [tw, th] = texture.resolution();
            let target = fit_rect(
                pip,
                theme::f32_of(tw),
                theme::f32_of(th),
                !self.state.local.sharing,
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
        let label = Rect::from_min_size(
            pos2(pip.left(), pip.bottom() - 26.0),
            vec2(pip.width(), 26.0),
        );
        painter.rect_filled(label, egui::CornerRadius::same(4), theme::C15);
        paint::text_left(
            painter,
            label.shrink2(vec2(8.0, 0.0)),
            self.i18n.tr("self"),
            theme::t4(),
            theme::C7,
        );
        painter.rect_stroke(
            pip,
            egui::CornerRadius::same(8),
            Stroke::new(1.0, theme::C18),
            StrokeKind::Inside,
        );
    }

    fn draw_self_pip(&mut self, ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
        let width = (rect.width() / 6.0).max(170.0);
        let size = window::snap_size(vec2(width, width * 9.0 / 16.0));
        let pip = window::rect(pos2(rect.right() - size.x - 16.0, rect.top() + 16.0), size);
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
        self.paint_self_pip(ui, pip);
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
                        theme::R1,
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
        if count == 1 {
            let tile =
                Rect::from_min_size(stage.min + vec2(8.0, 8.0), stage.size() - vec2(16.0, 16.0));
            self.draw_tile(ctx, ui, tile, 0);
            return;
        }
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
    }

    fn conference_main_index(&self, count: usize) -> usize {
        if let Some(pinned) = self.pinned {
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
        let active = self
            .pinned
            .is_some_and(|pinned| (is_self && pinned == self.state.self_uid) || pinned == src)
            || self.talking == Some(src) && src != 0;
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
        if texture.is_none() || cam_off {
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
                let target = fit_rect(rect, theme::f32_of(tw), theme::f32_of(th), false);
                painter.with_clip_rect(rect).image(
                    texture.id(),
                    target,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        }
        if texture.is_none() || cam_off {
            self.paint_tile_avatar(ui, rect, index, is_self, member);
        }
        self.paint_tile_label(painter, rect, index, is_self, name);
        if muted {
            let badge = Rect::from_min_size(
                pos2(rect.left() + 8.0, rect.bottom() - 32.0),
                vec2(24.0, 24.0),
            );
            painter.circle_filled(badge.center(), 12.0, theme::C15);
            self.icons
                .paint(painter, Icon::MicMuted, badge.shrink(5.0), theme::C9);
        }
        if active {
            painter.rect_stroke(
                rect,
                egui::CornerRadius::same(8),
                Stroke::new(2.0, theme::C5),
                StrokeKind::Inside,
            );
        }
        if member.is_some_and(|member| member.screen) {
            let badge = Rect::from_min_size(
                pos2(rect.right() - 32.0, rect.top() + 8.0),
                vec2(24.0, 24.0),
            );
            painter.circle_filled(badge.center(), 12.0, theme::C15);
            self.icons
                .paint(painter, Icon::Share, badge.shrink(5.0), theme::C7);
        }
        let pin = Rect::from_min_size(
            pos2(rect.right() - 32.0, rect.top() + 40.0),
            vec2(24.0, 24.0),
        );
        if self.pinned.is_some_and(|pinned| pinned == src && src != 0) {
            self.icons
                .paint(painter, Icon::Unpin, pin.shrink(4.0), theme::C7);
        } else if !is_self && src != 0 {
            self.icons
                .paint(painter, Icon::Pin, pin.shrink(4.0), theme::C8);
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
        let avatar_size = (rect.height() * 0.35).clamp(28.0, 120.0);
        let avatar_color = if member.is_some_and(|member| !member.avatar.is_empty()) {
            Color32::from_rgb(0x36, 0x3C, 0x45)
        } else {
            Color32::from_rgb(0x2A, 0x2F, 0x36)
        };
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
        self.draw_avatar(ui, avatar_rect, avatar_url, initial, avatar_color);
        ui.painter().circle_stroke(
            avatar_rect.center(),
            avatar_size / 2.0,
            Stroke::new(1.0, theme::C18),
        );
    }

    fn paint_tile_label(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        index: usize,
        is_self: bool,
        name: &str,
    ) {
        let label = Rect::from_min_size(
            pos2(rect.left(), rect.bottom() - 32.0),
            vec2(rect.width(), 32.0),
        );
        painter.rect_filled(label, egui::CornerRadius::same(0), theme::C16);
        let member_status = if is_self {
            ""
        } else {
            self.texts
                .members
                .get(index - 1)
                .map_or("", |text| text.status.as_str())
        };
        let text = if member_status.is_empty() {
            name
        } else {
            member_status
        };
        paint::text_left(
            painter,
            label.shrink2(vec2(8.0, 0.0)),
            text,
            theme::t4(),
            theme::C7,
        );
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
        if response.secondary_clicked() && !is_self && self.state.flags.host && src != 0 {
            self.open_member_menu(
                src,
                response.interact_pointer_pos().unwrap_or(rect.center()),
            );
        } else if response.double_clicked() {
            self.pinned = Some(if is_self { self.state.self_uid } else { src });
            self.group_layout = GroupLayout::Conference;
        } else if response.clicked() && !is_self {
            if self.pinned == Some(src) {
                self.pinned = None;
            } else {
                self.pinned = Some(src);
                self.group_layout = GroupLayout::Conference;
            }
            self.send(Action::Log("group layout conference"));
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
