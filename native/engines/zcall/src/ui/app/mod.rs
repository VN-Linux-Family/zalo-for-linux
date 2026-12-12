//! Call-window coordinator: state, controls and shared painting.
//!
//! Surfaces live in child modules, one per old plugin window
//! (`incoming.rs`, `voice.rs`, `video.rs`). The window is created only when a
//! call exists, in the same process as the engine.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use egui::{pos2, vec2, Color32, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use serde_json::json;

use crate::ui::assets::Assets;
use crate::ui::audio::{Sound, SoundPlayer};
use crate::ui::command::{Action, UiCommand};
use crate::ui::events::{Device, Devices, Event, FrameData, Message, NetworkState, ScreenSource};
use crate::ui::i18n::{I18n, Locale, Params};
use crate::ui::layout;
use crate::ui::paint::{self, ButtonStyle, Icon};
use crate::ui::session::{self, Session};
use crate::ui::size;
use crate::ui::state::{CallState, Params as StateParams, Phase};
use crate::ui::theme;
use crate::ui::window;

mod incoming;
mod video;
mod voice;

const TOAST_TIME: Duration = Duration::from_millis(6000);
const MENU_MIC_ROW_H: f32 = 108.0;
const INCOMING_SHAKE: Duration = Duration::from_hours(24);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WindowPlan {
    Incoming { no_answer: bool },
    Voice,
    Video,
    Compact,
    Settings,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum GroupLayout {
    Grid,
    Conference,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MenuKind {
    Mic,
    Camera,
    All,
    Share,
    ShareWindows,
    Member(u32),
}

struct MenuItem {
    label: String,
    selected: bool,
    header: bool,
    separator: bool,
    icon: Option<Icon>,
    action: Option<Vec<u8>>,
    local: Option<LocalAction>,
}

#[derive(Clone, Debug)]
enum LocalAction {
    SpeakerToggle,
    Settings,
    ShareMonitor,
    ShareList,
    ShareWindow { source: String, request: u32 },
}

struct Menu {
    kind: MenuKind,
    anchor: Rect,
    rect: Rect,
    items: Vec<MenuItem>,
    mic_row_at: Option<usize>,
    row_h: f32,
    scroll: f32,
}

#[derive(Clone, Copy)]
struct MenuText {
    size: f32,
    left: f32,
    compact: bool,
}

struct SettingsDraft {
    camera: String,
    mic: String,
    speaker: String,
    flags: SettingsFlags,
    mic_volume: u8,
    mic_auto: bool,
    pending: Vec<Vec<u8>>,
    combo: Option<DialogCombo>,
}

#[derive(Clone, Copy, Debug, Default)]
struct SettingsFlags {
    camera_on: bool,
    mic_on: bool,
    noise: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct UiFlags {
    compact: bool,
    auto_compact: bool,
    fullscreen: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum ViewLayout {
    #[default]
    Merged,
    Split,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum DeviceKnowledge {
    #[default]
    Unknown,
    Known,
}

#[derive(Clone, Copy, Debug, Default)]
struct CallEnd {
    closing: bool,
    close_sent: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct InputFlags {
    local_hidden: bool,
    push_to_talk: bool,
    end: CallEnd,
}

#[derive(Clone, Copy, Debug, Default)]
struct ConnectionFlags {
    engine_connected: bool,
    notice_mode: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DialogCombo {
    Camera,
    Mic,
    Speaker,
}

enum Dialog {
    Settings(SettingsDraft),
}

struct MemberText {
    name: String,
    initial: String,
    status: String,
}

struct Texts {
    title: String,
    peer_name: String,
    peer_initial: String,
    self_initial: String,
    status: String,
    notice: String,
    network: String,
    members: Vec<MemberText>,
    timer: [u8; 16],
    timer_len: usize,
    timer_second: u64,
    mic_percent: [u8; 4],
    mic_percent_len: usize,
}

impl Default for Texts {
    fn default() -> Self {
        Self {
            title: String::new(),
            peer_name: String::new(),
            peer_initial: String::new(),
            self_initial: String::new(),
            status: String::new(),
            notice: String::new(),
            network: String::new(),
            members: Vec::new(),
            timer: [0; 16],
            timer_len: 0,
            timer_second: u64::MAX,
            mic_percent: [b'0', b'%', 0, 0],
            mic_percent_len: 2,
        }
    }
}

impl Texts {
    fn timer(&self) -> &str {
        std::str::from_utf8(&self.timer[..self.timer_len]).unwrap_or("")
    }

    fn mic_percent(&self) -> &str {
        std::str::from_utf8(&self.mic_percent[..self.mic_percent_len]).unwrap_or("")
    }

    fn set_mic_percent(&mut self, value: u8) {
        let value = value.min(100);
        let index = if value == 100 {
            self.mic_percent[0] = b'1';
            self.mic_percent[1] = b'0';
            self.mic_percent[2] = b'0';
            3
        } else if value >= 10 {
            self.mic_percent[0] = b'0' + value / 10;
            self.mic_percent[1] = b'0' + value % 10;
            2
        } else {
            self.mic_percent[0] = b'0' + value;
            1
        };
        self.mic_percent[index] = b'%';
        self.mic_percent_len = index + 1;
    }
}

struct VideoTexture {
    local: bool,
    src: u32,
    width: usize,
    height: usize,
    sequence: u64,
    texture: egui::TextureHandle,
}

struct Toast {
    text: String,
    until: Option<Instant>,
}

struct AvatarMessage {
    url: String,
    image: Option<egui::ColorImage>,
}

impl Toast {
    fn clear(&mut self) {
        self.text.clear();
        self.until = None;
    }
}

pub struct App {
    i18n: I18n,
    session: Session,
    sound: SoundPlayer,
    assets: Assets,
    ctx: egui::Context,
    icons: crate::ui::assets::IconTextures,
    state: CallState,
    texts: Texts,
    devices: Devices,
    devices_known: DeviceKnowledge,
    network: NetworkState,
    network_until: Option<Instant>,
    avatar_tx: Sender<AvatarMessage>,
    avatar_rx: Receiver<AvatarMessage>,
    avatars: BTreeMap<String, egui::TextureHandle>,
    avatar_backgrounds: BTreeMap<String, egui::TextureHandle>,
    pending_avatars: BTreeSet<String>,
    failed_avatars: BTreeSet<String>,
    screen_notice: Toast,
    toast: Toast,
    menu: Option<Menu>,
    dialog: Option<Dialog>,
    textures: Vec<VideoTexture>,
    flags: UiFlags,
    view_layout: ViewLayout,
    input_flags: InputFlags,
    connection: ConnectionFlags,
    group_layout: GroupLayout,
    pinned: Option<u32>,
    selected_tile: Option<u32>,
    talking: Option<u32>,
    plan: Option<WindowPlan>,
    state_seen: bool,
    next_request: u32,
    screen_request: Option<u32>,
    close_queued: bool,
    started_at: Instant,
    shake_until: Option<Instant>,
    mic_level: u8,
    mic_volume: u8,
    mic_auto: bool,
    last_mic_sent: Instant,
    reported_widths: Vec<(u32, u32)>,
    screen_sources: Vec<ScreenSource>,
    frame_latency_sum_ms: f64,
    frame_latency_max_ms: f64,
    frame_latency_count: u32,
}

impl App {
    pub(super) fn new(
        cc: &eframe::CreationContext<'_>,
        assets: Assets,
        inbox: crate::ui::UiInbox,
        backlog: Vec<crate::ui::Outbound>,
        locale: Locale,
        initial_title: String,
    ) -> Result<Self, String> {
        assets.install_fonts(&cc.egui_ctx)?;
        if let Some(renderer) = super::logging::renderer() {
            crate::zcall_log!("[zcall-ui] glow context ready: {renderer}");
        }
        cc.egui_ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = vec2(0.0, 0.0);
            style.spacing.window_margin = egui::Margin::ZERO;
            style.visuals.window_fill = Color32::TRANSPARENT;
            style.visuals.panel_fill = Color32::TRANSPARENT;
        });
        let ctx = cc.egui_ctx.clone();
        let session = Session::start(inbox, backlog, ctx.clone())?;
        let i18n = I18n::new(locale);
        let (avatar_tx, avatar_rx) = std::sync::mpsc::channel();
        let mut app = Self {
            i18n,
            session,
            sound: SoundPlayer::new(assets.clone()),
            assets,
            ctx,
            icons: crate::ui::assets::IconTextures::default(),
            state: CallState::default(),
            texts: Texts::default(),
            devices: Devices::default(),
            devices_known: DeviceKnowledge::Unknown,
            network: NetworkState::Stable,
            network_until: None,
            avatar_tx,
            avatar_rx,
            avatars: BTreeMap::new(),
            avatar_backgrounds: BTreeMap::new(),
            pending_avatars: BTreeSet::new(),
            failed_avatars: BTreeSet::new(),
            screen_notice: Toast {
                text: String::new(),
                until: None,
            },
            toast: Toast {
                text: String::new(),
                until: None,
            },
            menu: None,
            dialog: None,
            textures: Vec::new(),
            flags: UiFlags::default(),
            view_layout: ViewLayout::default(),
            input_flags: InputFlags::default(),
            connection: ConnectionFlags {
                engine_connected: true,
                // Never draw the incoming notice before a real incoming state.
                notice_mode: false,
            },
            group_layout: GroupLayout::Grid,
            pinned: None,
            selected_tile: None,
            talking: None,
            plan: None,
            state_seen: false,
            next_request: 1,
            screen_request: None,
            close_queued: false,
            started_at: Instant::now(),
            shake_until: None,
            mic_level: 0,
            mic_volume: 100,
            mic_auto: true,
            last_mic_sent: Instant::now(),
            reported_widths: Vec::new(),
            screen_sources: Vec::new(),
            frame_latency_sum_ms: 0.0,
            frame_latency_max_ms: 0.0,
            frame_latency_count: 0,
        };
        app.rebuild_texts();
        app.texts.title = initial_title;
        app.send(Action::ListDevices);
        Ok(app)
    }

    fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_millis() as u64)
    }

    fn pump(&mut self, ctx: &egui::Context) {
        while let Ok(message) = self.avatar_rx.try_recv() {
            self.pending_avatars.remove(&message.url);
            if let Some(image) = message.image {
                if !self.state.is_ended() {
                    let background = blurred_avatar(&image, 24);
                    let background_texture = ctx.load_texture(
                        format!("{}#bg", message.url),
                        background,
                        egui::TextureOptions::LINEAR,
                    );
                    let texture =
                        ctx.load_texture(message.url.clone(), image, egui::TextureOptions::LINEAR);
                    self.avatar_backgrounds
                        .insert(message.url.clone(), background_texture);
                    self.avatars.insert(message.url, texture);
                    ctx.request_repaint();
                }
            } else {
                self.failed_avatars.insert(message.url);
            }
        }
        // A burst of decoded frames must not queue behind older pictures:
        // apply only the newest frame for each stream in this repaint.
        let mut latest_frames: BTreeMap<(bool, u32), FrameData> = BTreeMap::new();
        while let Some(event) = self.session.try_recv() {
            match event {
                Event::Frame(frame) => {
                    latest_frames.insert((frame.local, frame.src), frame);
                }
                other => self.handle_event(ctx, other),
            }
        }
        for frame in latest_frames.into_values() {
            self.apply_frame(ctx, &frame);
        }
        if self.state.local.camera_on
            || self.state.local.sharing
            || self.state.peer.sharing
            || self.texture(false, 0).is_some()
        {
            // Keep the compositor committing while video is live so decoded
            // pictures are presented on the next refresh instead of waiting
            // for an unrelated input event.
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
        self.update_timer();
        self.update_toasts();
        self.handle_keyboard(ctx);
        if ctx.input(|input| input.viewport().close_requested()) && !self.input_flags.end.closing {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.dialog.is_some() {
                self.dialog = None;
                self.plan = None;
            } else if self.state.is_incoming() {
                self.send(Action::Reject);
                self.mark_ending(ctx);
            } else if !self.state.is_ended() {
                self.send(Action::Hangup);
                self.mark_ending(ctx);
            } else {
                self.close_now(ctx);
            }
        }
        if self
            .screen_notice
            .until
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.screen_notice.clear();
        }
        if self
            .toast
            .until
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.toast.clear();
        }
        if self.state.local.sharing
            && !self.flags.compact
            && !ctx.input(|input| input.viewport().focused.unwrap_or(true))
        {
            self.flags.auto_compact = true;
            self.flags.compact = true;
            self.plan = None;
            ctx.request_repaint();
        }
    }

    fn apply_plan(&mut self, ctx: &egui::Context) {
        let desired = if matches!(self.dialog, Some(Dialog::Settings(_))) {
            WindowPlan::Settings
        } else if self.flags.compact {
            WindowPlan::Compact
        } else if self.connection.notice_mode {
            WindowPlan::Incoming {
                no_answer: self.state.status_code == "incomingGroupUnsupported",
            }
        } else if self.state.has_video() {
            WindowPlan::Video
        } else {
            WindowPlan::Voice
        };
        if self.plan == Some(desired) {
            return;
        }
        let screen = screen_size(ctx);
        let (window_size, position) = match desired {
            WindowPlan::Incoming { no_answer } => (
                size::incoming(self.state.flags.video, no_answer),
                layout::incoming_pos(screen),
            ),
            WindowPlan::Voice => {
                let size = size::voice_for_screen(screen);
                (size, layout::centered(size, screen))
            }
            WindowPlan::Video => {
                let size = size::video_for_screen(screen);
                (size, layout::centered(size, screen))
            }
            WindowPlan::Compact => (size::compact(), layout::compact_pos(screen)),
            WindowPlan::Settings => (
                vec2(460.0, 680.0),
                layout::dialog_pos(vec2(460.0, 680.0), screen),
            ),
        };
        if self.flags.fullscreen {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            self.flags.fullscreen = false;
        }
        // Only the video/group surface is resizable; its minimum comes from
        // the Darwin spec. Every other surface is fixed to its specified size.
        let resizable = matches!(desired, WindowPlan::Video);
        // Wayland rejects a minimum equal to the clamped maximum on fixed
        // surfaces, so only the resizable video window carries a minimum.
        let minimum = if resizable {
            size::video_minimum()
        } else {
            egui::Vec2::ZERO
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(minimum));
        ctx.send_viewport_cmd(egui::ViewportCommand::Resizable(resizable));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(window_size));
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(position));
        self.plan = Some(desired);
    }

    fn update_timer(&mut self) {
        if self.state.is_ended() || !self.state.is_connected() {
            self.texts.timer_len = 0;
            self.texts.timer_second = u64::MAX;
            return;
        }
        let Some(since) = self.state.since_ms else {
            self.texts.timer_len = 0;
            return;
        };
        let elapsed = Self::now_ms().saturating_sub(since);
        let second = elapsed / 1000;
        if second != self.texts.timer_second {
            self.texts.timer_second = second;
            self.texts.timer_len = theme::format_elapsed(elapsed, &mut self.texts.timer);
        }
    }

    fn update_toasts(&mut self) {
        if self
            .toast
            .until
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.toast.clear();
        }
        if self
            .screen_notice
            .until
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.screen_notice.clear();
        }
        if self.network == NetworkState::Switching
            && self
                .network_until
                .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.network = NetworkState::Stable;
            self.network_until = None;
            self.rebuild_network_text();
        }
    }

    fn handle_event(&mut self, ctx: &egui::Context, event: Event) {
        match event {
            Event::State(state) => self.apply_state(ctx, *state),
            Event::Frame(frame) => self.apply_frame(ctx, &frame),
            Event::Connected => {
                self.connection.engine_connected = true;
            }
            Event::Disconnected => {
                self.connection.engine_connected = false;
                self.rebuild_texts();
            }
            Event::Message(message) => self.apply_message(ctx, message),
        }
    }

    fn reset_incoming_ui(&mut self) {
        self.connection.notice_mode = true;
        self.flags.compact = false;
        self.flags.fullscreen = false;
        self.view_layout = ViewLayout::Merged;
        self.selected_tile = None;
        self.pinned = None;
        self.input_flags.local_hidden = false;
    }

    fn apply_state(&mut self, ctx: &egui::Context, state: CallState) {
        let previous = self.state.phase;
        let was_sharing = self.state.local.sharing;
        self.state = state;
        self.state_seen = true;
        self.connection.engine_connected = true;
        let wanted = if self.state.is_incoming() {
            crate::ui::assets::IconTextures::incoming()
        } else {
            crate::ui::assets::IconTextures::all()
        };
        if let Err(error) = self.icons.load(&self.assets, &self.ctx, wanted) {
            crate::zcall_log!("[zcall-ui] cannot load call icons: {error}");
        }
        if self.state.is_ended() {
            self.avatars.clear();
            self.avatar_backgrounds.clear();
            self.pending_avatars.clear();
            self.failed_avatars.clear();
        } else {
            let peer_avatar = self.state.avatar.clone();
            let self_avatar = self.state.self_avatar.clone();
            self.request_avatar(&peer_avatar);
            self.request_avatar(&self_avatar);
            let members: Vec<String> = self
                .state
                .members
                .iter()
                .map(|member| member.avatar.clone())
                .collect();
            for url in members {
                self.request_avatar(&url);
            }
        }
        if self.state.phase == Phase::Incoming {
            self.reset_incoming_ui();
            self.shake_until = if self.state.status_code == "incomingGroupUnsupported" {
                None
            } else {
                Some(Instant::now() + INCOMING_SHAKE)
            };
            self.textures.clear();
            self.sound.play(Sound::Ringtone, true);
        } else if self.state.is_ended() {
            self.textures.clear();
            self.input_flags.local_hidden = false;
            self.selected_tile = None;
            self.pinned = None;
            self.mark_ending(ctx);
            self.shake_until = None;
            self.sound.play(Sound::End, false);
        } else {
            self.connection.notice_mode = false;
            self.shake_until = None;
            if !self.input_flags.end.close_sent {
                self.input_flags.end.closing = false;
            }
            self.input_flags.local_hidden = false;
            if previous == Phase::Incoming {
                self.plan = None;
            }
            if !self.state.has_video() || self.state.flags.group {
                self.view_layout = ViewLayout::Merged;
            }
            if self.state.phase == Phase::Outgoing {
                self.sound.play(Sound::Ringback, true);
            } else {
                self.sound.stop();
            }
        }
        if self.state.has_video()
            && !self.state.flags.group
            && (self.state.local.camera_on || self.state.local.sharing)
        {
            self.sound.stop();
        }
        if self.state.mic_volume != self.mic_volume {
            self.mic_volume = self.state.mic_volume;
        }
        self.mic_auto = self.state.audio.mic_auto_gain;
        self.texts.set_mic_percent(self.mic_volume);
        if !self.state.local.sharing && !was_sharing {
            self.screen_notice.clear();
        }
        if self.state.is_connected() {
            self.sound.stop();
        }
        if self.state.is_ended() {
            self.textures.clear();
        } else {
            self.drop_unused_textures();
        }
        if self.state.is_incoming() {
            self.plan = None;
        }
        self.rebuild_texts();
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(self.texts.title.clone()));
        ctx.request_repaint();
    }

    fn apply_message(&mut self, ctx: &egui::Context, message: Message) {
        match message {
            Message::Language(_) | Message::Devices(_) => self.apply_meta_message(message),
            Message::Close { .. } | Message::Hide | Message::Focus => {
                self.apply_call_message(ctx, message);
            }
            Message::AudioFault(_)
            | Message::Speaking { .. }
            | Message::MicLevel(_)
            | Message::MicVolume(_)
            | Message::CameraError(_)
            | Message::CameraReady
            | Message::Network(_)
            | Message::Notice(_) => self.apply_media_message(message),
            _ => self.apply_screen_message(message),
        }
        ctx.request_repaint();
    }

    fn apply_meta_message(&mut self, message: Message) {
        match message {
            Message::Language(locale) => {
                let locale = Locale::parse(&locale);
                if locale != self.i18n.locale() {
                    self.i18n.set_locale(locale);
                    self.rebuild_texts();
                    if self.menu.is_some() {
                        self.rebuild_menu();
                    }
                }
            }
            Message::Devices(devices) => {
                self.devices = devices;
                self.devices_known = DeviceKnowledge::Known;
                if self.menu.is_some() {
                    self.rebuild_menu();
                }
            }
            _ => {}
        }
    }

    fn apply_call_message(&mut self, ctx: &egui::Context, message: Message) {
        match message {
            Message::Close {
                status_code,
                status_params,
            } => {
                self.textures.clear();
                self.avatars.clear();
                self.avatar_backgrounds.clear();
                self.pending_avatars.clear();
                self.state.phase = Phase::Ended;
                self.state.status_code = status_code;
                self.state.status_params = StateParams::from_json(Some(&status_params));
                self.state.since_ms = None;
                self.flags.compact = false;
                self.flags.fullscreen = false;
                self.view_layout = ViewLayout::Merged;
                self.close_now(ctx);
                self.shake_until = None;
                self.sound.play(Sound::End, false);
                self.rebuild_texts();
                ctx.send_viewport_cmd(egui::ViewportCommand::Title(self.texts.title.clone()));
            }
            Message::Hide => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            }
            Message::Focus => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            _ => {}
        }
    }

    fn apply_media_message(&mut self, message: Message) {
        match message {
            Message::AudioFault(kind) => {
                let key = match kind.as_str() {
                    "speaker" => "audioSpeakerFailed",
                    _ => "audioMicFailed",
                };
                self.screen_notice.text = self.i18n.tr(key).to_owned();
                self.screen_notice.until = Some(Instant::now() + TOAST_TIME);
            }
            Message::Speaking { src, on } => {
                if on {
                    self.talking = Some(src);
                } else if self.talking == Some(src) {
                    self.talking = None;
                }
            }
            Message::MicLevel(level) => self.mic_level = level,
            Message::MicVolume(volume) => {
                self.mic_volume = volume;
                self.texts.set_mic_percent(volume);
                if let Some(Dialog::Settings(draft)) = self.dialog.as_mut() {
                    draft.mic_volume = volume;
                }
            }
            Message::CameraError(message) => {
                let lost = self.i18n.tr("cameraLost");
                self.show_toast(lost.to_owned());
                if !message.is_empty() {
                    crate::zcall_debug!("[zcall-ui] camera error: {message}");
                }
                self.drop_local_texture();
            }
            Message::CameraReady => {
                self.show_toast(self.i18n.tr("cameraConnected").to_owned());
                self.send(Action::Keyframe);
            }
            Message::Network(state) => {
                self.network = state;
                self.network_until = if state == NetworkState::Switching {
                    Some(Instant::now() + TOAST_TIME)
                } else {
                    None
                };
                self.rebuild_network_text();
            }
            Message::Notice(code) => {
                self.screen_notice.text = self.i18n.tr(&code).to_owned();
                self.screen_notice.until = Some(Instant::now() + TOAST_TIME);
            }
            _ => {}
        }
    }

    fn apply_screen_message(&mut self, message: Message) {
        match message {
            Message::ScreenSources(sources) => {
                self.screen_sources = sources;
                self.open_share_window_menu();
            }
            Message::ScreenSourceMode(source) => {
                let request = self.next_request;
                self.next_request = self.next_request.wrapping_add(1).max(1);
                let action = json!({
                    "action":"screen","on":true,"source":source,
                    "requestId":request.to_string()
                });
                self.screen_request = Some(request);
                self.session.send(session::raw_action(&action));
            }
            Message::ScreenCaptureAccepted { request_id } => {
                if self.screen_request_matches(&request_id) {
                    self.flags.auto_compact = !self.flags.compact;
                    self.flags.compact = true;
                    self.plan = None;
                }
            }
            Message::ScreenStarted {
                request_id,
                camera_was_on,
            } => {
                if self.screen_request_matches(&request_id) {
                    self.state.local.sharing = true;
                    self.state.local.camera_on = camera_was_on;
                    self.screen_notice.clear();
                    self.sound.stop();
                    self.send(Action::Keyframe);
                    self.rebuild_texts();
                }
            }
            Message::ScreenStopped { request_id }
                if self.screen_request_matches(&request_id) || request_id.is_empty() =>
            {
                self.state.local.sharing = false;
                self.screen_request = None;
                self.screen_notice.clear();
                self.drop_local_texture();
                if self.flags.auto_compact {
                    self.flags.auto_compact = false;
                    self.flags.compact = false;
                    self.plan = None;
                }
                self.rebuild_texts();
            }
            Message::ScreenError {
                request_id,
                message,
            } if self.screen_request_matches(&request_id) => {
                self.state.local.sharing = false;
                self.screen_request = None;
                self.show_toast(message);
                self.drop_local_texture();
                if self.flags.auto_compact {
                    self.flags.auto_compact = false;
                    self.flags.compact = false;
                    self.plan = None;
                }
                self.rebuild_texts();
            }
            _ => {}
        }
    }

    /// The engine finished teardown: let the ended surface paint one frame,
    /// then close. No timers, no artificial delay.
    fn close_now(&mut self, ctx: &egui::Context) {
        if self.input_flags.end.close_sent {
            return;
        }
        self.input_flags.end.close_sent = true;
        self.input_flags.end.closing = true;
        // Paint the final ended surface once, then close at the next frame.
        self.close_queued = true;
        ctx.request_repaint();
    }

    /// Local End/Reject/close: show the ended surface immediately and wait for
    /// the engine's `close` instead of guessing how long teardown takes.
    fn mark_ending(&mut self, ctx: &egui::Context) {
        self.input_flags.end.closing = true;
        if !self.state.is_ended() {
            self.state.phase = Phase::Ended;
            self.state.status_code = "ending".into();
            self.state.status_params = StateParams::default();
            self.state.since_ms = None;
            self.flags.compact = false;
            self.flags.fullscreen = false;
            self.view_layout = ViewLayout::Merged;
            self.shake_until = None;
            self.rebuild_texts();
        }
        self.sound.stop();
        ctx.request_repaint();
    }

    fn request_avatar(&mut self, url: &str) {
        if url.is_empty()
            || self.avatars.contains_key(url)
            || self.pending_avatars.contains(url)
            || self.failed_avatars.contains(url)
        {
            return;
        }
        self.pending_avatars.insert(url.to_owned());
        let sender = self.avatar_tx.clone();
        let url = url.to_owned();
        std::thread::Builder::new()
            .name("zcall-avatar".into())
            .spawn(move || {
                let image = fetch_avatar(&url);
                let _ = sender.send(AvatarMessage { url, image });
            })
            .ok();
    }

    fn draw_avatar(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        url: &str,
        initial: &str,
        background: Color32,
    ) {
        if let Some(texture) = self.avatars.get(url) {
            let source = egui::load::SizedTexture::new(texture.id(), rect.size());
            egui::Image::new(source)
                .corner_radius(egui::CornerRadius::same(paint::radius_u8(
                    rect.width().min(rect.height()) / 2.0,
                )))
                .paint_at(ui, rect);
        } else {
            paint::avatar(ui.painter(), rect, initial, background);
        }
    }

    fn draw_avatar_background(&self, painter: &egui::Painter, rect: Rect, url: &str) {
        if let Some(texture) = self.avatar_backgrounds.get(url) {
            let [width, height] = texture.resolution();
            let target = fit_rect(rect, theme::f32_of(width), theme::f32_of(height), true);
            painter.with_clip_rect(rect).image(
                texture.id(),
                target,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::from_rgb(82, 82, 82),
            );
        }
    }

    fn show_toast(&mut self, text: String) {
        self.toast.text = text;
        self.toast.until = Some(Instant::now() + TOAST_TIME);
    }

    fn screen_request_matches(&self, request_id: &str) -> bool {
        if request_id.is_empty() {
            return true;
        }
        self.screen_request
            .is_some_and(|request| request.to_string() == request_id)
    }

    fn rebuild_texts(&mut self) {
        self.texts.peer_name = if self.state.name.is_empty() {
            "Zalo".to_owned()
        } else {
            self.state.name.clone()
        };
        self.texts.title.clear();
        self.texts.title.push_str("Zalo Call - ");
        self.texts.title.push_str(&self.texts.peer_name);
        self.texts.peer_initial = first_initial(&self.state.name);
        self.texts.self_initial = first_initial(self.i18n.tr("self"));
        self.texts.status = status_text(&self.i18n, &self.state);
        self.texts.notice = if self.state.notice_code.is_empty() {
            String::new()
        } else {
            self.i18n
                .t(&self.state.notice_code, &params(&self.state.notice_params))
        };
        self.rebuild_network_text();
        self.texts.members.clear();
        self.texts.members.reserve(self.state.members.len());
        for member in &self.state.members {
            let key = member_status_key(&member.state);
            let name = if member.name.is_empty() {
                self.i18n.tr("member").to_owned()
            } else {
                member.name.clone()
            };
            self.texts.members.push(MemberText {
                initial: first_initial(&name),
                name,
                status: if key.is_empty() {
                    String::new()
                } else {
                    self.i18n.tr(key).to_owned()
                },
            });
        }
    }

    fn rebuild_network_text(&mut self) {
        self.texts.network = match self.network {
            NetworkState::Stable => String::new(),
            NetworkState::Unstable => self.i18n.tr("unstableConnection").to_owned(),
            NetworkState::Switching => self.i18n.tr("switchingConnection").to_owned(),
        };
    }

    fn handle_keyboard(&mut self, ctx: &egui::Context) {
        let (escape, f11, space, space_down, focused) = ctx.input(|input| {
            (
                input.key_pressed(egui::Key::Escape),
                input.key_pressed(egui::Key::F11),
                input.key_pressed(egui::Key::Space),
                input.key_down(egui::Key::Space),
                input.viewport().focused.unwrap_or(true),
            )
        });
        if !focused {
            if self.input_flags.push_to_talk {
                self.input_flags.push_to_talk = false;
                self.send(Action::Mute { on: true });
                self.state.audio.muted = true;
            }
            return;
        }
        if escape {
            if self.dialog.is_some() {
                self.dialog = None;
            } else if self.menu.is_some() {
                self.menu = None;
            } else if self.flags.fullscreen {
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
                self.flags.fullscreen = false;
                self.plan = None;
            } else if self.state.is_incoming() {
                self.send(Action::Reject);
                self.mark_ending(ctx);
            }
        }
        if f11 && self.state.has_video() && !self.flags.compact {
            self.flags.fullscreen = !self.flags.fullscreen;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.flags.fullscreen));
        }
        if space_down
            && self.state.is_connected()
            && self.state.audio.muted
            && self.menu.is_none()
            && self.dialog.is_none()
            && !self.input_flags.push_to_talk
        {
            self.input_flags.push_to_talk = true;
            self.send(Action::Mute { on: false });
            self.state.audio.muted = false;
        } else if !space_down && self.input_flags.push_to_talk {
            self.input_flags.push_to_talk = false;
            self.send(Action::Mute { on: true });
            self.state.audio.muted = true;
        }
        if space {
            // Space is handled above on press/release; swallowing it here keeps
            // it out of egui's focus navigation.
        }
    }

    fn send(&self, action: Action) {
        self.session.send(UiCommand::Action(action));
    }

    fn send_raw(&self, bytes: Vec<u8>) {
        self.session.send(UiCommand::raw(bytes));
    }

    fn drop_local_texture(&mut self) {
        self.textures.retain(|texture| !texture.local);
    }

    fn drop_unused_textures(&mut self) {
        let state = &self.state;
        self.textures.retain(|texture| {
            if texture.local {
                state.local.camera_on || state.local.sharing
            } else if texture.src == 0 {
                !state.peer.cam_off
            } else {
                state
                    .member_by_src(texture.src)
                    .is_some_and(|member| !member.media.cam_off)
            }
        });
    }

    fn record_frame_latency(&mut self, ctx: &egui::Context, frame: &FrameData) {
        let latency_ms = frame.captured_at.elapsed().as_secs_f64() * 1000.0;
        self.frame_latency_sum_ms += latency_ms;
        self.frame_latency_max_ms = self.frame_latency_max_ms.max(latency_ms);
        self.frame_latency_count = self.frame_latency_count.saturating_add(1);
        if frame.sequence.is_multiple_of(60) && self.frame_latency_count > 0 {
            let average = self.frame_latency_sum_ms / f64::from(self.frame_latency_count);
            let focused = ctx.input(|input| input.focused);
            crate::zcall_debug!(
                "[zcall-ui] frame local={} src={} seq={} latency avg={average:.1}ms max={:.1}ms samples={} focused={focused}",
                frame.local,
                frame.src,
                frame.sequence,
                self.frame_latency_max_ms,
                self.frame_latency_count
            );
            self.frame_latency_sum_ms = 0.0;
            self.frame_latency_max_ms = 0.0;
            self.frame_latency_count = 0;
        }
    }

    fn apply_frame(&mut self, ctx: &egui::Context, frame: &FrameData) {
        if self.state.is_ended() || self.input_flags.end.closing {
            return;
        }
        let size = [frame.width, frame.height];
        let image = egui::ColorImage::from_rgba_unmultiplied(size, &frame.pixels);
        if let Some(existing) = self
            .textures
            .iter_mut()
            .find(|texture| texture.local == frame.local && texture.src == frame.src)
        {
            if frame.sequence != 0 && existing.sequence >= frame.sequence {
                return;
            }
            existing.sequence = frame.sequence;
            if existing.width == frame.width && existing.height == frame.height {
                existing
                    .texture
                    .set_partial([0, 0], image, egui::TextureOptions::LINEAR);
                self.record_frame_latency(ctx, frame);
                return;
            }
            crate::zcall_log!(
                "[zcall-ui] video texture resize local={} src={} {}x{}",
                frame.local,
                frame.src,
                frame.width,
                frame.height
            );
            let name = if frame.local {
                "zcall-self"
            } else {
                "zcall-peer"
            };
            let texture = ctx.load_texture(name, image, egui::TextureOptions::LINEAR);
            *existing = VideoTexture {
                local: frame.local,
                src: frame.src,
                width: frame.width,
                height: frame.height,
                sequence: frame.sequence,
                texture,
            };
            return;
        }
        crate::zcall_log!(
            "[zcall-ui] video texture ready local={} src={} {}x{}",
            frame.local,
            frame.src,
            frame.width,
            frame.height
        );
        let name = if frame.local {
            "zcall-self"
        } else {
            "zcall-peer"
        };
        let texture = ctx.load_texture(name, image, egui::TextureOptions::LINEAR);
        self.textures.push(VideoTexture {
            local: frame.local,
            src: frame.src,
            width: frame.width,
            height: frame.height,
            sequence: frame.sequence,
            texture,
        });
    }

    fn texture(&self, local: bool, src: u32) -> Option<&egui::TextureHandle> {
        self.textures
            .iter()
            .find(|texture| texture.local == local && texture.src == src)
            .map(|texture| &texture.texture)
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.close_queued {
            self.close_queued = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        self.pump(ctx);
        if self.state_seen {
            self.apply_plan(ctx);
        }
        if self
            .plan
            .is_some_and(|plan| matches!(plan, WindowPlan::Incoming { .. }))
            && self
                .shake_until
                .is_some_and(|deadline| Instant::now() < deadline)
        {
            ctx.request_repaint_after(Duration::from_millis(40));
        } else if self.state.is_connected() {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx();
        let rect = ui.max_rect();
        let painter = ui.painter();
        painter.rect_filled(rect, egui::CornerRadius::ZERO, theme::C2);
        if self.state.is_incoming()
            || (self.state.is_ended()
                && self
                    .plan
                    .is_some_and(|plan| matches!(plan, WindowPlan::Incoming { .. })))
        {
            self.draw_incoming(ctx, ui, rect);
        } else {
            self.draw_call(ctx, ui, rect);
        }
        self.draw_menu(ctx, ui, rect);
        self.draw_dialog(ctx, ui, rect);
    }
}

fn screen_size(ctx: &egui::Context) -> Vec2 {
    ctx.input(|input| {
        input
            .viewport()
            .monitor_size
            .unwrap_or_else(|| vec2(1920.0, 1080.0))
    })
}

fn first_initial(name: &str) -> String {
    name.trim()
        .chars()
        .next()
        .map_or_else(String::new, |ch| ch.to_uppercase().collect::<String>())
}

fn params(params: &crate::ui::state::Params) -> Params {
    Params {
        inviter: params.inviter.clone(),
        duration: params.duration,
        count: params.count,
        names: params.names.clone(),
    }
}

fn member_status_key(state: &str) -> &'static str {
    match state {
        "calling" => "calling",
        "ringing" => "ringing",
        "busy" => "busy",
        "declined" => "declined",
        "notPickup" => "notPickup",
        "notRingring" => "notRingring",
        "disconnected" | "memberDisconnected" => "memberDisconnected",
        _ => "",
    }
}

fn status_text(i18n: &I18n, state: &CallState) -> String {
    if state.is_ended() {
        return if state.status_code.is_empty() {
            i18n.tr("ended").to_owned()
        } else {
            i18n.t(&state.status_code, &params(&state.status_params))
        };
    }
    if state.is_connected() && !state.flags.group {
        return String::new();
    }
    if !state.status_code.is_empty() {
        return i18n.t(&state.status_code, &params(&state.status_params));
    }
    let key = match state.phase {
        Phase::Outgoing => "calling",
        Phase::Connecting => "connecting",
        Phase::Incoming => {
            if state.flags.video {
                "incomingVideo"
            } else {
                "incomingVoice"
            }
        }
        _ => "connected",
    };
    i18n.tr(key).to_owned()
}

#[derive(Clone, Copy)]
struct Control {
    rect: Rect,
    id: u64,
    icon: Icon,
    enabled: bool,
    active: bool,
    style: ButtonStyle,
}

impl App {
    fn input_enabled(&self) -> bool {
        self.menu.is_none() && self.dialog.is_none() && !self.input_flags.end.closing
    }

    fn control(&self, ui: &egui::Ui, spec: Control, input: bool) -> egui::Response {
        paint::icon_button(
            ui,
            spec.rect,
            spec.id,
            spec.icon,
            &self.icons,
            paint::ButtonState {
                enabled: spec.enabled,
                active: spec.active,
                style: spec.style,
                input_enabled: input,
            },
        )
    }

    fn draw_call(&mut self, ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
        if self.flags.compact {
            self.draw_compact(ctx, ui, rect);
            self.draw_top_controls(ctx, ui, rect);
            return;
        }
        if self.state.flags.group {
            self.draw_group(ctx, ui, rect);
        } else if self.state.flags.video {
            self.draw_video(ctx, ui, rect);
        } else {
            self.draw_voice(ctx, ui, rect);
        }
        self.draw_top_controls(ctx, ui, rect);
        self.draw_bar(ctx, ui, rect);
    }

    fn draw_peer_notes(&self, painter: &egui::Painter, stage: Rect) {
        let mut chips: Vec<(&str, bool)> = Vec::with_capacity(8);
        if self.state.local.sharing {
            chips.push((self.i18n.tr("sharing"), false));
        }
        if self.state.flags.video && self.state.peer.cam_off && self.state.is_connected() {
            chips.push((self.i18n.tr("peerCamOff"), false));
        }
        if self.state.peer.muted && self.state.is_connected() {
            chips.push((self.i18n.tr("peerMicOff"), false));
        }
        if self.state.peer.sharing && self.state.is_connected() {
            chips.push((self.i18n.tr("peerSharing"), false));
        }
        if !self.texts.notice.is_empty() {
            chips.push((&self.texts.notice, true));
        }
        if !self.screen_notice.text.is_empty() {
            chips.push((&self.screen_notice.text, true));
        }
        if !self.toast.text.is_empty() {
            chips.push((&self.toast.text, true));
        }
        if !self.connection.engine_connected {
            chips.push((self.i18n.tr("reconnecting"), true));
        }
        if !self.texts.network.is_empty() {
            chips.push((&self.texts.network, true));
        }
        if chips.is_empty() {
            return;
        }
        let gap = 6.0;
        let max_width = (stage.width() - 160.0).max(120.0);
        let widths: Vec<(f32, bool)> = chips
            .iter()
            .map(|(text, warning)| {
                let base = if *warning { 24.0 } else { 20.0 };
                let width = base + theme::f32_of(text.chars().count()) * 7.2;
                (width.min(max_width), *warning)
            })
            .collect();
        let mut rows: Vec<Vec<usize>> = Vec::new();
        let mut row = Vec::new();
        let mut row_width = 0.0_f32;
        for (index, (width, _)) in widths.iter().enumerate() {
            let extra = if row.is_empty() { *width } else { gap + *width };
            if !row.is_empty() && row_width + extra > max_width {
                rows.push(std::mem::take(&mut row));
                row_width = 0.0;
            }
            row_width += if row.is_empty() { *width } else { gap + *width };
            row.push(index);
        }
        if !row.is_empty() {
            rows.push(row);
        }
        let mut y = stage.top() + 10.0;
        for row in rows {
            let total = row.iter().map(|index| widths[*index].0).sum::<f32>()
                + gap * theme::f32_of(row.len().saturating_sub(1));
            let mut x = stage.center().x - total / 2.0;
            for index in row {
                let (width, warning) = widths[index];
                let rect = window::rect(pos2(x, y), vec2(width, 26.0));
                painter.rect_filled(
                    rect,
                    egui::CornerRadius::same(13),
                    if warning { theme::C21 } else { theme::C16 },
                );
                if warning {
                    painter.rect_filled(
                        Rect::from_min_size(rect.min, vec2(4.0, rect.height())),
                        egui::CornerRadius::same(2),
                        theme::C12,
                    );
                }
                paint::text_center(
                    &painter.with_clip_rect(rect.shrink2(vec2(10.0, 0.0))),
                    rect,
                    chips[index].0,
                    theme::t4(),
                    if warning { theme::C9 } else { theme::C7 },
                );
                x += width + gap;
            }
            y += 32.0;
        }
    }

    fn draw_top_controls(&mut self, _ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
        let input = self.input_enabled();
        if !self.flags.compact && !self.state.local.sharing {
            return;
        }
        let label = if self.flags.compact {
            self.i18n.tr("expand")
        } else {
            self.i18n.tr("compact")
        };
        let width = 20.0 + theme::f32_of(label.chars().count()) * 6.6;
        let pill = Rect::from_min_size(
            pos2(rect.right() - 6.0 - width, rect.top() + 6.0),
            vec2(width, 26.0),
        );
        if paint::text_button(
            ui,
            pill,
            0x3002,
            label,
            paint::TextButtonStyle {
                font: theme::t5(),
                background: Color32::from_rgba_premultiplied(0, 0, 0, 178),
                text_color: theme::C7,
                radius: 13.0,
            },
            true,
            input,
        )
        .clicked()
        {
            self.set_compact(!self.flags.compact);
        }
    }

    fn draw_bar(&mut self, ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
        let bar = window::rect(
            pos2(rect.left(), rect.top() + layout::bar_y(rect.size())),
            vec2(rect.width(), 50.0),
        );
        ui.painter()
            .rect_filled(bar, egui::CornerRadius::ZERO, theme::C1);
        self.draw_bar_left(ui, rect);
        self.draw_bar_center(ui, rect);
        self.draw_bar_right(ctx, ui, rect);
    }

    fn draw_bar_left(&mut self, ui: &egui::Ui, rect: Rect) {
        let pos = layout::bar_button_pos(rect.width(), rect.height());
        let size = layout::tool_size(rect.width());
        let input = self.input_enabled();
        let connected = self.state.is_connected();
        let origin = rect.min;
        let button = |position: Pos2| {
            Rect::from_min_size(
                pos2(origin.x + position.x, origin.y + position.y),
                vec2(size, size),
            )
        };
        if self.state.has_video() && connected {
            let share_rect = button(pos.share);
            if self
                .control(
                    ui,
                    Control {
                        rect: share_rect,
                        id: 0x4001,
                        icon: if self.state.local.sharing {
                            Icon::ShareOff
                        } else {
                            Icon::Share
                        },
                        enabled: connected,
                        active: self.state.local.sharing,
                        style: ButtonStyle::transparent(theme::R1),
                    },
                    input,
                )
                .clicked()
            {
                if self.state.local.sharing {
                    self.send(Action::ScreenStop);
                } else {
                    self.open_share_menu(share_rect);
                }
            }
        }
        if self.state.flags.group && connected && self.state.flags.host {
            let invite_rect = button(pos.invite);
            if self
                .control(
                    ui,
                    Control {
                        rect: invite_rect,
                        id: 0x4002,
                        icon: Icon::Plus,
                        enabled: true,
                        active: false,
                        style: ButtonStyle::transparent(theme::R3),
                    },
                    input,
                )
                .clicked()
            {
                self.send(Action::InviteMembers);
            }
        }
    }

    fn draw_bar_center(&mut self, ui: &egui::Ui, rect: Rect) {
        let pos = layout::bar_button_pos(rect.width(), rect.height());
        let size = layout::tool_size(rect.width());
        let painter = ui.painter();
        for x in [pos.camera.x, pos.mic.x] {
            let pill = Rect::from_min_size(
                pos2(rect.left() + x, rect.top() + pos.camera.y),
                vec2(80.0, size),
            );
            painter.rect_filled(
                pill,
                egui::CornerRadius::same(paint::radius_u8(theme::R3)),
                theme::C0,
            );
            painter.rect_stroke(
                pill,
                egui::CornerRadius::same(paint::radius_u8(theme::R3)),
                Stroke::new(1.0, theme::C18),
                StrokeKind::Inside,
            );
        }
        self.draw_bar_camera(ui, rect);
        self.draw_bar_end(ui, rect);
        self.draw_bar_mic(ui, rect);
    }

    fn draw_bar_end(&mut self, ui: &egui::Ui, rect: Rect) {
        let pos = layout::bar_button_pos(rect.width(), rect.height());
        let size = layout::tool_size(rect.width());
        let input = self.input_enabled();
        let end_rect = Rect::from_min_size(
            pos2(rect.left() + pos.end.x, rect.top() + pos.end.y),
            vec2(size, size),
        );
        if self
            .control(
                ui,
                Control {
                    rect: end_rect,
                    id: 0x4006,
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

    fn draw_bar_camera(&mut self, ui: &egui::Ui, rect: Rect) {
        let pos = layout::bar_button_pos(rect.width(), rect.height());
        let size = layout::tool_size(rect.width());
        let input = self.input_enabled();
        let sharing = self.state.local.sharing && !self.state.flags.group;
        let usable = self.state.has_video() && !self.state.is_ended() && !sharing;
        let missing =
            self.devices_known == DeviceKnowledge::Known && self.devices.cameras.is_empty();
        let (camera_icon, camera_color) = if missing {
            (Icon::CameraDisabled, theme::C8)
        } else if !usable {
            (Icon::CameraDisabled, theme::C7)
        } else if self.state.local.camera_on {
            (Icon::Camera, theme::C7)
        } else {
            (Icon::CameraOff, theme::C9)
        };
        let camera_rect = Rect::from_min_size(
            pos2(rect.left() + pos.camera.x, rect.top() + pos.camera.y),
            vec2(size, size),
        );
        if self
            .control(
                ui,
                Control {
                    rect: camera_rect,
                    id: 0x4004,
                    icon: camera_icon,
                    enabled: usable || missing,
                    active: false,
                    style: ButtonStyle {
                        background: None,
                        radius: theme::R3,
                        icon: camera_color,
                        border: None,
                    },
                },
                input,
            )
            .clicked()
        {
            if missing {
                self.open_device_menu(MenuKind::Camera, camera_rect);
            } else {
                self.send(Action::Camera {
                    on: !self.state.local.camera_on,
                });
            }
        }
        if missing {
            paint::warning_badge(ui.painter(), camera_rect);
        } else if usable && !self.state.local.camera_on {
            paint::state_dot(ui.painter(), camera_rect, theme::C9);
        }
        let camera_drop = Rect::from_min_size(
            pos2(
                rect.left() + pos.camera_drop.x,
                rect.top() + pos.camera_drop.y,
            ),
            vec2(size, size),
        );
        if self
            .control(
                ui,
                Control {
                    rect: camera_drop,
                    id: 0x4005,
                    icon: if usable {
                        Icon::Caret
                    } else {
                        Icon::CaretDisabled
                    },
                    enabled: usable,
                    active: false,
                    style: ButtonStyle::bordered(theme::C17, theme::R4, theme::C7, theme::C18),
                },
                input,
            )
            .clicked()
        {
            self.open_device_menu(MenuKind::Camera, camera_drop);
        }
    }

    fn draw_bar_mic(&mut self, ui: &egui::Ui, rect: Rect) {
        let pos = layout::bar_button_pos(rect.width(), rect.height());
        let size = layout::tool_size(rect.width());
        let input = self.input_enabled();
        let connected = self.state.is_connected();
        let missing = self.devices_known == DeviceKnowledge::Known && self.devices.mics.is_empty();
        let (mic_icon, mic_color) = if missing {
            (Icon::MicDisabled, theme::C8)
        } else if !connected {
            (Icon::MicDisabled, theme::C7)
        } else if self.state.audio.muted {
            (Icon::MicOff, theme::C9)
        } else {
            (Icon::Mic, theme::C7)
        };
        let mic_rect = Rect::from_min_size(
            pos2(rect.left() + pos.mic.x, rect.top() + pos.mic.y),
            vec2(size, size),
        );
        if self
            .control(
                ui,
                Control {
                    rect: mic_rect,
                    id: 0x4007,
                    icon: mic_icon,
                    enabled: connected || missing,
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
            if missing {
                self.open_device_menu(MenuKind::Mic, mic_rect);
            } else {
                self.send(Action::Mute {
                    on: !self.state.audio.muted,
                });
            }
        }
        if missing {
            paint::warning_badge(ui.painter(), mic_rect);
        } else if connected && self.state.audio.muted {
            paint::state_dot(ui.painter(), mic_rect, theme::C9);
        }
        if self.input_flags.push_to_talk {
            ui.painter().rect_stroke(
                mic_rect,
                egui::CornerRadius::same(paint::radius_u8(theme::R3)),
                Stroke::new(2.0, theme::C5),
                StrokeKind::Inside,
            );
        }
        let mic_drop = Rect::from_min_size(
            pos2(rect.left() + pos.mic_drop.x, rect.top() + pos.mic_drop.y),
            vec2(size, size),
        );
        if self
            .control(
                ui,
                Control {
                    rect: mic_drop,
                    id: 0x4008,
                    icon: if connected {
                        Icon::Caret
                    } else {
                        Icon::CaretDisabled
                    },
                    enabled: connected,
                    active: false,
                    style: ButtonStyle::bordered(theme::C17, theme::R4, theme::C7, theme::C18),
                },
                input,
            )
            .clicked()
        {
            self.open_device_menu(MenuKind::Mic, mic_drop);
        }
    }

    fn draw_bar_right(&mut self, ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
        let pos = layout::bar_button_pos(rect.width(), rect.height());
        let size = layout::tool_size(rect.width());
        let input = self.input_enabled();
        let connected = self.state.is_connected();
        let peer_video = self.texture(false, 0).is_some() && !self.state.peer.cam_off;
        let show_layout = connected && (self.state.flags.group || peer_video);
        let full = Rect::from_min_size(
            pos2(
                rect.left()
                    + if show_layout {
                        pos.fullscreen.x
                    } else {
                        pos.fullscreen_alone.x
                    },
                rect.top() + pos.fullscreen.y,
            ),
            vec2(size, size),
        );
        if self.state.has_video() && !self.flags.compact {
            self.draw_bar_fullscreen(ctx, ui, full, input);
        }
        if show_layout {
            let layout_rect = Rect::from_min_size(
                pos2(rect.left() + pos.layout.x, rect.top() + pos.layout.y),
                vec2(size, size),
            );
            self.draw_bar_layout_toggle(ui, layout_rect, input, connected);
        }
        let settings = Rect::from_min_size(
            pos2(rect.left() + pos.settings.x, rect.top() + pos.settings.y),
            vec2(size, size),
        );
        if self
            .control(
                ui,
                Control {
                    rect: settings,
                    id: 0x400d,
                    icon: Icon::Settings,
                    enabled: !self.state.is_ended(),
                    active: false,
                    style: ButtonStyle::transparent(theme::R1),
                },
                input,
            )
            .clicked()
        {
            self.open_device_menu(MenuKind::All, settings);
        }
    }

    fn draw_bar_fullscreen(&mut self, ctx: &egui::Context, ui: &egui::Ui, rect: Rect, input: bool) {
        if self
            .control(
                ui,
                Control {
                    rect,
                    id: 0x400b,
                    icon: if self.flags.fullscreen {
                        Icon::FullscreenOff
                    } else {
                        Icon::Fullscreen
                    },
                    enabled: !self.state.is_ended(),
                    active: false,
                    style: ButtonStyle::transparent(theme::R1),
                },
                input,
            )
            .clicked()
        {
            self.toggle_fullscreen(ctx);
        }
    }

    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.flags.fullscreen = !self.flags.fullscreen;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.flags.fullscreen));
    }

    fn draw_bar_layout_toggle(&mut self, ui: &egui::Ui, rect: Rect, input: bool, connected: bool) {
        let icon = if self.state.flags.group && self.group_layout == GroupLayout::Grid {
            Icon::Conference
        } else {
            Icon::Grid
        };
        let active = if self.state.flags.group {
            self.group_layout == GroupLayout::Conference
        } else {
            self.view_layout == ViewLayout::Split
        };
        if !self
            .control(
                ui,
                Control {
                    rect,
                    id: 0x400c,
                    icon,
                    enabled: connected,
                    active,
                    style: ButtonStyle::transparent(theme::R1),
                },
                input,
            )
            .clicked()
        {
            return;
        }
        if self.state.flags.group {
            self.group_layout = if self.group_layout == GroupLayout::Grid {
                GroupLayout::Conference
            } else {
                GroupLayout::Grid
            };
            if self.group_layout == GroupLayout::Grid {
                self.pinned = None;
            }
            self.send(Action::Log("group layout toggle"));
        } else if self.view_layout == ViewLayout::Split {
            self.view_layout = ViewLayout::Merged;
        } else {
            self.view_layout = ViewLayout::Split;
        }
    }

    fn set_compact(&mut self, compact: bool) {
        if compact && self.flags.fullscreen {
            self.flags.fullscreen = false;
        }
        self.flags.compact = compact;
        self.menu = None;
        self.plan = None;
    }

    fn open_device_menu(&mut self, kind: MenuKind, anchor: Rect) {
        self.send(Action::ListDevices);
        self.menu = Some(Menu {
            kind,
            anchor,
            rect: Rect::NOTHING,
            items: Vec::new(),
            mic_row_at: None,
            row_h: if self.flags.compact { 26.0 } else { 35.0 },
            scroll: 0.0,
        });
        self.rebuild_menu();
    }

    fn open_share_menu(&mut self, anchor: Rect) {
        self.menu = Some(Menu {
            kind: MenuKind::Share,
            anchor,
            rect: Rect::NOTHING,
            items: vec![
                MenuItem {
                    label: self.i18n.tr("chooseScreen").to_owned(),
                    selected: false,
                    header: false,
                    separator: false,
                    icon: None,
                    action: None,
                    local: Some(LocalAction::ShareMonitor),
                },
                MenuItem {
                    label: self.i18n.tr("chooseWindow").to_owned(),
                    selected: false,
                    header: false,
                    separator: false,
                    icon: None,
                    action: None,
                    local: Some(LocalAction::ShareList),
                },
            ],
            mic_row_at: None,
            row_h: 30.0,
            scroll: 0.0,
        });
    }

    fn open_share_window_menu(&mut self) {
        let mut items = Vec::with_capacity(self.screen_sources.len().max(1));
        if self.screen_sources.is_empty() {
            items.push(header_item(self.i18n.tr("noWindows")));
        }
        for source in &self.screen_sources {
            let request = self.next_request;
            self.next_request = self.next_request.wrapping_add(1).max(1);
            items.push(MenuItem {
                label: source.label.clone(),
                selected: false,
                header: false,
                separator: false,
                icon: None,
                action: None,
                local: Some(LocalAction::ShareWindow {
                    source: source.id.clone(),
                    request,
                }),
            });
        }
        self.menu = Some(Menu {
            kind: MenuKind::ShareWindows,
            anchor: Rect::NOTHING,
            rect: Rect::NOTHING,
            items,
            mic_row_at: None,
            row_h: 30.0,
            scroll: 0.0,
        });
    }

    fn open_member_menu(&mut self, src: u32, anchor: Pos2) {
        let member = self
            .state
            .members
            .iter()
            .find(|member| member.src.parse::<u32>().ok() == Some(src))
            .cloned();
        let mut items = Vec::with_capacity(4);
        if let Some(member) = member {
            items.push(MenuItem {
                label: if member.name.is_empty() {
                    self.i18n.tr("member").to_owned()
                } else {
                    member.name
                },
                selected: false,
                header: true,
                separator: false,
                icon: None,
                action: None,
                local: None,
            });
            let mute_label = if member.media.muted {
                self.i18n.tr("unmuteMember")
            } else {
                self.i18n.tr("muteMember")
            };
            items.push(MenuItem {
                label: mute_label.to_owned(),
                selected: false,
                header: false,
                separator: false,
                icon: None,
                action: Some(
                    json!({"action":"muteMember","userId":src.to_string(),"on":!member.media.muted})
                        .to_string()
                        .into_bytes(),
                ),
                local: None,
            });
            if member.media.sharing {
                items.push(MenuItem {
                    label: self.i18n.tr("stopShare").to_owned(),
                    selected: false,
                    header: false,
                    separator: false,
                    icon: None,
                    action: Some(
                        json!({"action":"stopShare","userId":member.owner_uid.max(src).to_string()})
                            .to_string()
                            .into_bytes(),
                    ),
                    local: None,
                });
            }
            items.push(MenuItem {
                label: self.i18n.tr("removeMember").to_owned(),
                selected: false,
                header: false,
                separator: false,
                icon: None,
                action: Some(
                    json!({"action":"removeMember","userId":src.to_string()})
                        .to_string()
                        .into_bytes(),
                ),
                local: None,
            });
        }
        self.menu = Some(Menu {
            kind: MenuKind::Member(src),
            anchor: Rect::from_min_size(anchor, egui::Vec2::ZERO),
            rect: Rect::NOTHING,
            items,
            mic_row_at: None,
            row_h: if self.flags.compact { 26.0 } else { 30.0 },
            scroll: 0.0,
        });
    }

    fn rebuild_menu(&mut self) {
        let Some(kind) = self.menu.as_ref().map(|menu| menu.kind) else {
            return;
        };
        if !matches!(kind, MenuKind::Mic | MenuKind::Camera | MenuKind::All) {
            return;
        }
        let mut items = Vec::new();
        if matches!(kind, MenuKind::Mic | MenuKind::All) {
            items.push(header_item_with_icon(
                self.i18n.tr("chooseMic"),
                Icon::MenuMic,
            ));
            push_devices(
                &mut items,
                &self.devices.mics,
                "mic",
                &self.devices.preferred_mic,
                &self.devices.default_mic,
                self.i18n.tr("defaultDevice"),
                self.i18n.tr("noDevices"),
            );
        }
        let mic_row_at = if matches!(kind, MenuKind::Mic | MenuKind::All) {
            Some(items.len())
        } else {
            None
        };
        if matches!(kind, MenuKind::Mic | MenuKind::All) {
            if !items.is_empty() {
                items.push(separator_item());
            }
            items.push(header_item_with_icon(
                self.i18n.tr("chooseSpeaker"),
                Icon::MenuSpeaker,
            ));
            push_devices(
                &mut items,
                &self.devices.speakers,
                "speaker",
                &self.devices.preferred_speaker,
                &self.devices.default_speaker,
                self.i18n.tr("defaultDevice"),
                self.i18n.tr("noDevices"),
            );
            items.push(MenuItem {
                label: if self.state.audio.speaker_off {
                    self.i18n.tr("unmuteSpeaker").to_owned()
                } else {
                    self.i18n.tr("muteSpeaker").to_owned()
                },
                selected: self.state.audio.speaker_off,
                header: false,
                separator: false,
                icon: None,
                action: None,
                local: Some(LocalAction::SpeakerToggle),
            });
        }
        if matches!(kind, MenuKind::Camera | MenuKind::All)
            && (!self.state.local.sharing || self.state.flags.group)
        {
            if !items.is_empty() {
                items.push(separator_item());
            }
            items.push(header_item_with_icon(
                self.i18n.tr("chooseCamera"),
                Icon::MenuCamera,
            ));
            push_devices(
                &mut items,
                &self.devices.cameras,
                "camera",
                &self.devices.preferred_camera,
                "",
                self.i18n.tr("defaultDevice"),
                self.i18n.tr("noDevices"),
            );
        }
        if matches!(kind, MenuKind::All) {
            items.push(separator_item());
            items.push(MenuItem {
                label: self.i18n.tr("deviceSettings").to_owned(),
                selected: false,
                header: false,
                separator: false,
                icon: None,
                action: None,
                local: Some(LocalAction::Settings),
            });
        }
        if let Some(menu) = self.menu.as_mut() {
            menu.items = items;
            menu.mic_row_at = mic_row_at;
            menu.rect = Rect::NOTHING;
        }
    }

    fn draw_menu(&mut self, ctx: &egui::Context, ui: &egui::Ui, screen_rect: Rect) {
        let Some(menu) = self.menu.as_ref() else {
            return;
        };
        let kind = menu.kind;
        let compact = self.flags.compact;
        let width = menu_width(kind, screen_rect, compact);
        let content_height = menu_height(menu);
        let cap = if compact {
            screen_rect.height() - 62.0
        } else {
            screen_rect.height() - 90.0
        };
        let height = content_height.min(cap.max(1.0));
        let rect = menu_rect(kind, menu.anchor, width, height, screen_rect, compact);
        let scroll_max = (content_height - height).max(0.0);
        if scroll_max > 0.0
            && ctx
                .input(|input| input.pointer.hover_pos())
                .is_some_and(|pos| rect.contains(pos))
        {
            let wheel = ctx.input(|input| input.smooth_scroll_delta.y);
            if wheel != 0.0 {
                if let Some(menu) = self.menu.as_mut() {
                    menu.scroll = (menu.scroll - wheel).clamp(0.0, scroll_max);
                }
            }
        }
        let scroll = self.menu.as_ref().map_or(0.0, |menu| menu.scroll);
        if let Some(menu) = self.menu.as_mut() {
            menu.rect = rect;
        }
        paint::shadow(ui.painter(), rect);
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(6), theme::C7);
        let (clicked, _cursor, mic_row_y) = self.draw_menu_items(ui, rect, scroll);
        if let Some(index) = clicked {
            self.apply_menu_pick(index);
            return;
        }
        if let Some(y) = mic_row_y {
            if y < rect.bottom() && y + MENU_MIC_ROW_H > rect.top() {
                self.draw_mic_row(ui, rect, y);
            }
        }
        draw_menu_scrollbar(ui, rect, scroll, scroll_max, height, content_height);
        if ctx.input(|input| input.pointer.primary_pressed())
            && ctx
                .input(|input| input.pointer.interact_pos())
                .is_some_and(|pos| !rect.contains(pos))
        {
            self.menu = None;
        }
    }

    fn draw_menu_items(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        scroll: f32,
    ) -> (Option<usize>, f32, Option<f32>) {
        let painter = ui.painter().with_clip_rect(rect);
        let Some(menu) = self.menu.as_ref() else {
            return (None, rect.top(), None);
        };
        let compact = menu.row_h < 30.0;
        let padding = if compact { 6.0 } else { theme::G2 };
        let text = MenuText {
            size: if compact { 13.0 } else { 14.0 },
            left: if compact {
                36.0
            } else if matches!(
                menu.kind,
                MenuKind::Share | MenuKind::ShareWindows | MenuKind::Member(_)
            ) {
                16.0
            } else {
                45.0
            },
            compact,
        };
        let mut cursor = rect.top() + padding - scroll;
        let mut clicked = None;
        let mut mic_row_y = None;
        for (index, item) in menu.items.iter().enumerate() {
            if menu.mic_row_at == Some(index) {
                mic_row_y = Some(cursor);
                cursor += MENU_MIC_ROW_H;
            }
            let row_height = menu_item_height(item, menu.row_h);
            let row =
                Rect::from_min_size(pos2(rect.left(), cursor), vec2(rect.width(), row_height));
            if row.bottom() < rect.top() || row.top() > rect.bottom() {
                cursor += row_height;
                continue;
            }
            if item.separator {
                painter.line_segment(
                    [
                        pos2(row.left() + 4.0, row.center().y),
                        pos2(row.right() - 4.0, row.center().y),
                    ],
                    Stroke::new(1.0, theme::MENU_LINE),
                );
            } else if item.header {
                self.paint_menu_header(&painter, row, item, text);
            } else if self.paint_menu_item(ui, &painter, row, item, index, text) {
                clicked = Some(index);
            }
            cursor += row_height;
        }
        if menu.mic_row_at == Some(menu.items.len()) {
            mic_row_y = Some(cursor);
            cursor += MENU_MIC_ROW_H;
        }
        (clicked, cursor, mic_row_y)
    }

    fn paint_menu_header(
        &self,
        painter: &egui::Painter,
        row: Rect,
        item: &MenuItem,
        text: MenuText,
    ) {
        let mut text_rect = row;
        text_rect.set_left(row.left() + text.left);
        if let Some(icon) = item.icon {
            let icon_left = if text.compact { 10.0 } else { 16.0 };
            let icon_size = if text.compact { 18.0 } else { 20.0 };
            self.icons.paint(
                painter,
                icon,
                Rect::from_min_size(
                    pos2(row.left() + icon_left, row.center().y - icon_size / 2.0),
                    vec2(icon_size, icon_size),
                ),
                theme::C7,
            );
        }
        paint::text_left(
            &painter.with_clip_rect(text_rect),
            text_rect,
            &item.label,
            theme::font_regular(text.size),
            theme::MENU_MUTED,
        );
    }

    fn paint_menu_item(
        &self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        row: Rect,
        item: &MenuItem,
        index: usize,
        text: MenuText,
    ) -> bool {
        let response = ui.interact(row, Id::unique(0x5000 + index as u64), Sense::click());
        if item.selected {
            painter.rect_filled(row, egui::CornerRadius::ZERO, theme::C6);
            painter.rect_filled(
                Rect::from_min_size(row.min, vec2(3.0, row.height())),
                egui::CornerRadius::ZERO,
                theme::C3,
            );
        } else if response.hovered() {
            painter.rect_filled(row, egui::CornerRadius::ZERO, theme::MENU_HOVER);
        }
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if item.selected {
            let (check_left, check_top, check_size) = if text.compact {
                (12.0, 7.0, 12.0)
            } else {
                (18.0, 8.0, 14.0)
            };
            self.icons.paint(
                painter,
                Icon::Check,
                Rect::from_min_size(
                    pos2(row.left() + check_left, row.top() + check_top),
                    vec2(check_size, check_size),
                ),
                theme::C3,
            );
        }
        let mut text_rect = row;
        text_rect.set_left(row.left() + text.left);
        paint::text_left(
            &painter.with_clip_rect(text_rect),
            text_rect,
            &item.label,
            theme::font_regular(text.size),
            theme::MENU_TEXT,
        );
        response.clicked()
    }

    fn apply_menu_pick(&mut self, index: usize) {
        let (action, local) = if let Some(menu) = self.menu.as_mut() {
            menu.items
                .get_mut(index)
                .map_or((None, None), |item| (item.action.take(), item.local.take()))
        } else {
            (None, None)
        };
        if let Some(action) = action {
            self.menu = None;
            self.send_raw(action);
            return;
        }
        if let Some(local) = local {
            self.menu = None;
            self.handle_local(local);
            return;
        }
        self.menu = None;
    }

    fn draw_mic_row(&mut self, ui: &egui::Ui, menu: Rect, top: f32) {
        let compact = self.flags.compact;
        let left_pad = if compact { 36.0 } else { 45.0 };
        let right_pad = if compact { 12.0 } else { 16.0 };
        let row = Rect::from_min_size(
            pos2(menu.left() + left_pad, top),
            vec2(
                (menu.width() - left_pad - right_pad).max(1.0),
                MENU_MIC_ROW_H,
            ),
        );
        self.draw_mic_title(ui, row, menu);
        self.draw_mic_slider(ui, row, menu);
        self.draw_mic_auto_toggle(ui, row, menu);
        if !compact {
            let hint =
                Rect::from_min_size(pos2(row.left(), row.top() + 86.0), vec2(row.width(), 16.0));
            paint::text_left(
                &ui.painter().with_clip_rect(menu),
                hint,
                self.i18n.tr("micHint"),
                theme::t4(),
                theme::MENU_MUTED,
            );
        }
    }

    fn draw_mic_title(&self, ui: &egui::Ui, row: Rect, clip: Rect) {
        let painter = ui.painter().with_clip_rect(clip);
        let title = Rect::from_min_size(pos2(row.left(), row.top() + 6.0), vec2(row.width(), 20.0));
        paint::text_left(
            &painter,
            title,
            self.i18n.tr("micVolume"),
            theme::t4(),
            theme::MENU_MUTED,
        );
        let percent =
            Rect::from_min_size(pos2(row.right() - 38.0, row.top() + 6.0), vec2(38.0, 20.0));
        paint::text_right(
            &painter,
            percent,
            self.texts.mic_percent(),
            theme::t4(),
            theme::MENU_TEXT,
        );
        let label = if self.mic_auto {
            self.i18n.tr("micModeAuto")
        } else {
            self.i18n.tr("micModeManual")
        };
        let badge_width = 12.0 + theme::f32_of(label.chars().count()) * 6.0;
        let badge = Rect::from_min_size(
            pos2(percent.left() - 6.0 - badge_width, row.top() + 8.0),
            vec2(badge_width, 16.0),
        );
        painter.rect_filled(
            badge,
            egui::CornerRadius::same(paint::radius_u8(9.0)),
            if self.mic_auto {
                theme::MENU_AUTO_BG
            } else {
                theme::C17
            },
        );
        paint::text_center(
            &painter,
            badge,
            label,
            theme::font_regular(11.0),
            if self.mic_auto {
                theme::MENU_AUTO_TEXT
            } else {
                theme::MENU_MUTED
            },
        );
    }

    fn draw_mic_slider(&mut self, ui: &egui::Ui, row: Rect, clip: Rect) {
        let painter = ui.painter().with_clip_rect(clip);
        let slider =
            Rect::from_min_size(pos2(row.left(), row.top() + 30.0), vec2(row.width(), 16.0));
        let response = ui.interact(slider, Id::unique(0x6001u64), Sense::click_and_drag());
        let value = if response.dragged() || response.clicked() {
            let x = response
                .interact_pointer_pos()
                .map_or(slider.left(), |pos| pos.x);
            ((x - slider.left()) / slider.width() * 100.0)
                .round()
                .clamp(0.0, 100.0) as u8
        } else {
            self.mic_volume
        };
        if value != self.mic_volume {
            self.mic_volume = value;
            self.texts.set_mic_percent(value);
            if self.last_mic_sent.elapsed() >= Duration::from_millis(120) || !response.dragged() {
                self.last_mic_sent = Instant::now();
                self.send(Action::MicVolume { value });
            }
        }
        let track = Rect::from_center_size(slider.center(), vec2(slider.width(), 4.0));
        painter.rect_filled(track, egui::CornerRadius::same(2), theme::MENU_LINE);
        let active = Rect::from_min_size(
            track.min,
            vec2(track.width() * f32::from(self.mic_volume) / 100.0, 4.0),
        );
        painter.rect_filled(active, egui::CornerRadius::same(2), theme::C3);
        painter.circle_filled(
            pos2(
                track.left() + track.width() * f32::from(self.mic_volume) / 100.0,
                track.center().y,
            ),
            7.0,
            theme::C3,
        );
        let meter = Rect::from_min_size(pos2(row.left(), row.top() + 50.0), vec2(row.width(), 6.0));
        painter.rect_filled(meter, egui::CornerRadius::same(3), theme::MENU_LINE);
        let level = 1.0 - f32::from(self.mic_level.min(60)) / 60.0;
        painter.rect_filled(
            Rect::from_min_size(meter.min, vec2(meter.width() * level, 6.0)),
            egui::CornerRadius::same(3),
            if self.mic_level <= 9 {
                theme::C9
            } else {
                theme::C11
            },
        );
    }

    fn draw_mic_auto_toggle(&mut self, ui: &egui::Ui, row: Rect, clip: Rect) {
        let painter = ui.painter().with_clip_rect(clip);
        let auto_row =
            Rect::from_min_size(pos2(row.left(), row.top() + 64.0), vec2(row.width(), 18.0));
        paint::text_left(
            &painter,
            auto_row,
            self.i18n.tr("micAutoGain"),
            theme::t4(),
            theme::MENU_TEXT,
        );
        let toggle = Rect::from_min_size(
            pos2(auto_row.right() - 32.0, auto_row.center().y - 9.0),
            vec2(32.0, 18.0),
        );
        if ui
            .interact(toggle, Id::unique(0x6002u64), Sense::click())
            .clicked()
        {
            self.mic_auto = !self.mic_auto;
            self.send(Action::MicAutoGain { on: self.mic_auto });
        }
        painter.rect_filled(
            toggle,
            egui::CornerRadius::same(9),
            if self.mic_auto {
                theme::C3
            } else {
                theme::MENU_TRACK
            },
        );
        painter.circle_filled(
            pos2(
                if self.mic_auto {
                    toggle.right() - 9.0
                } else {
                    toggle.left() + 9.0
                },
                toggle.center().y,
            ),
            7.0,
            theme::C7,
        );
    }

    fn handle_local(&mut self, action: LocalAction) {
        match action {
            LocalAction::SpeakerToggle => self.send(Action::Speaker {
                off: !self.state.audio.speaker_off,
            }),
            LocalAction::Settings => self.open_settings(),
            LocalAction::ShareMonitor => {
                let request = self.next_request;
                self.next_request = self.next_request.wrapping_add(1).max(1);
                self.screen_request = Some(request);
                self.send(Action::ScreenStartMonitor { request });
            }
            LocalAction::ShareList => self.send(Action::ListScreenSources),
            LocalAction::ShareWindow { source, request } => {
                self.screen_request = Some(request);
                self.send_raw(session::screen_window_action(&source, request));
            }
        }
    }

    fn open_settings(&mut self) {
        if let Err(error) = self.icons.load(
            &self.assets,
            &self.ctx,
            crate::ui::assets::IconTextures::all(),
        ) {
            crate::zcall_log!("[zcall-ui] cannot load settings icons: {error}");
        }
        self.send(Action::ListDevices);
        self.menu = None;
        self.dialog = Some(Dialog::Settings(SettingsDraft {
            camera: self.devices.preferred_camera.clone(),
            mic: self.devices.preferred_mic.clone(),
            speaker: self.devices.preferred_speaker.clone(),
            flags: SettingsFlags {
                camera_on: self.state.local.camera_on,
                mic_on: !self.state.audio.muted,
                noise: false,
            },
            mic_volume: self.mic_volume,
            mic_auto: self.mic_auto,
            pending: Vec::new(),
            combo: None,
        }));
        self.plan = None;
    }

    fn draw_dialog(&mut self, ctx: &egui::Context, ui: &egui::Ui, screen_rect: Rect) {
        let Some(dialog) = self.dialog.as_ref() else {
            return;
        };
        let painter = ui.painter();
        painter.rect_filled(screen_rect, egui::CornerRadius::ZERO, theme::C2);
        match dialog {
            Dialog::Settings(_) => self.draw_settings(ctx, ui, screen_rect),
        }
    }

    fn draw_settings(&mut self, _ctx: &egui::Context, ui: &egui::Ui, screen: Rect) {
        let size = vec2(460.0, 680.0);
        let rect = window::rect(
            pos2(
                screen.left() + (screen.width() - size.x) / 2.0,
                screen.top() + (screen.height() - size.y) / 2.0,
            ),
            size,
        );
        paint::shadow(ui.painter(), rect);
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(paint::radius_u8(theme::R1)),
            theme::C7,
        );
        let title = Rect::from_min_size(rect.min, vec2(rect.width(), 60.0));
        paint::text_center(
            ui.painter(),
            title,
            self.i18n.tr("devices"),
            theme::t2(),
            theme::DARK_TEXT_2,
        );
        let close = Rect::from_min_size(
            pos2(rect.right() - 36.0, rect.top() + 18.0),
            vec2(24.0, 24.0),
        );
        self.icons.paint(
            ui.painter(),
            Icon::Close,
            close.shrink(4.0),
            theme::DARK_TEXT_2,
        );
        if ui
            .interact(close, Id::unique(0x7001u64), Sense::click())
            .clicked()
        {
            self.dialog = None;
            self.plan = None;
            return;
        }
        self.draw_settings_preview(ui, rect);
        self.draw_settings_combos(ui, rect);
        self.draw_settings_footer(ui, rect);
    }

    fn draw_settings_preview(&mut self, ui: &egui::Ui, rect: Rect) {
        let Some(Dialog::Settings(draft)) = self.dialog.as_mut() else {
            return;
        };
        let painter = ui.painter();
        let preview = Rect::from_min_size(
            pos2(rect.left() + theme::G5, rect.top() + 80.0),
            vec2(412.0, 232.0),
        );
        painter.rect_filled(
            preview,
            egui::CornerRadius::same(paint::radius_u8(theme::R1)),
            theme::C2,
        );
        painter.rect_stroke(
            preview,
            egui::CornerRadius::same(paint::radius_u8(theme::R1)),
            Stroke::new(1.0, theme::C13),
            StrokeKind::Inside,
        );
        self.icons.paint(
            painter,
            if draft.flags.camera_on {
                Icon::Camera
            } else {
                Icon::CameraOff
            },
            Rect::from_center_size(preview.center(), vec2(48.0, 48.0)),
            theme::C8,
        );
        let cam = Rect::from_min_size(
            pos2(rect.left() + 32.0, rect.top() + 320.0),
            vec2(40.0, 40.0),
        );
        let mic = Rect::from_min_size(
            pos2(rect.left() + 80.0, rect.top() + 320.0),
            vec2(40.0, 40.0),
        );
        let test = Rect::from_min_size(
            pos2(rect.left() + 128.0, rect.top() + 320.0),
            vec2(40.0, 40.0),
        );
        if ui
            .interact(cam, Id::unique(0x7002u64), Sense::click())
            .clicked()
        {
            draft.flags.camera_on = !draft.flags.camera_on;
        }
        if ui
            .interact(mic, Id::unique(0x7003u64), Sense::click())
            .clicked()
        {
            draft.flags.mic_on = !draft.flags.mic_on;
        }
        if ui
            .interact(test, Id::unique(0x7004u64), Sense::click())
            .clicked()
        {
            self.session
                .send(UiCommand::Action(Action::Log("device test tone")));
        }
        for (button, icon, active) in [
            (
                cam,
                if draft.flags.camera_on {
                    Icon::Camera
                } else {
                    Icon::CameraOff
                },
                draft.flags.camera_on,
            ),
            (
                mic,
                if draft.flags.mic_on {
                    Icon::Mic
                } else {
                    Icon::MicOff
                },
                draft.flags.mic_on,
            ),
        ] {
            painter.rect_filled(
                button,
                egui::CornerRadius::same(paint::radius_u8(theme::R3)),
                if active { theme::C3 } else { theme::C6 },
            );
            self.icons.paint(
                painter,
                icon,
                button.shrink(10.0),
                if active { theme::C7 } else { theme::C3 },
            );
        }
        painter.rect_filled(
            test,
            egui::CornerRadius::same(paint::radius_u8(theme::R3)),
            theme::C22,
        );
        self.icons
            .paint(painter, Icon::Speaker, test.shrink(10.0), theme::C3);
    }

    fn draw_settings_combos(&mut self, ui: &egui::Ui, rect: Rect) {
        let Some(Dialog::Settings(draft)) = self.dialog.as_ref() else {
            return;
        };
        let label_cam = self.devices.camera_label(&draft.camera);
        let label_mic = self.devices.mic_label(&draft.mic);
        let label_speaker = self.devices.speaker_label(&draft.speaker);
        let combos = [
            (
                DialogCombo::Camera,
                396.0,
                label_cam,
                self.devices.cameras.len(),
                draft.combo,
            ),
            (
                DialogCombo::Mic,
                444.0,
                label_mic,
                self.devices.mics.len(),
                draft.combo,
            ),
            (
                DialogCombo::Speaker,
                492.0,
                label_speaker,
                self.devices.speakers.len(),
                draft.combo,
            ),
        ];
        let mut clicked = None;
        for (index, (combo, top, label, count, open)) in combos.into_iter().enumerate() {
            let field = Rect::from_min_size(
                pos2(rect.left() + 24.0, rect.top() + top),
                vec2(412.0, 35.0),
            );
            ui.painter().rect_filled(
                field,
                egui::CornerRadius::same(paint::radius_u8(theme::R0)),
                theme::C7,
            );
            ui.painter().rect_stroke(
                field,
                egui::CornerRadius::same(paint::radius_u8(theme::R0)),
                Stroke::new(1.0, theme::C13),
                StrokeKind::Inside,
            );
            let shown = if label.is_empty() {
                if count == 0 {
                    self.i18n.tr("noDevices")
                } else {
                    self.i18n.tr("defaultDevice")
                }
            } else {
                label
            };
            paint::text_left(
                &ui.painter().with_clip_rect(field.shrink2(vec2(12.0, 0.0))),
                field.shrink2(vec2(12.0, 0.0)),
                shown,
                theme::t3(),
                theme::DARK_TEXT,
            );
            self.icons.paint(
                ui.painter(),
                if count == 0 {
                    Icon::CaretDisabled
                } else {
                    Icon::Caret
                },
                Rect::from_min_size(
                    pos2(field.right() - 24.0, field.center().y - 6.0),
                    vec2(12.0, 12.0),
                ),
                theme::C8,
            );
            if ui
                .interact(field, Id::unique(0x7100u64 + index as u64), Sense::click())
                .clicked()
            {
                clicked = Some(if open == Some(combo) {
                    None
                } else {
                    Some(combo)
                });
            }
        }
        if let Some(combo) = clicked {
            if let Some(Dialog::Settings(draft)) = self.dialog.as_mut() {
                draft.combo = combo;
            }
        }
        self.draw_settings_combo_list(ui, rect);
    }

    fn draw_settings_combo_list(&mut self, ui: &egui::Ui, rect: Rect) {
        let Some(Dialog::Settings(draft)) = self.dialog.as_mut() else {
            return;
        };
        let Some(combo) = draft.combo else {
            return;
        };
        let top = match combo {
            DialogCombo::Camera => 396.0,
            DialogCombo::Mic => 444.0,
            DialogCombo::Speaker => 492.0,
        };
        let items: &[Device] = match combo {
            DialogCombo::Camera => &self.devices.cameras,
            DialogCombo::Mic => &self.devices.mics,
            DialogCombo::Speaker => &self.devices.speakers,
        };
        let list_height = theme::f32_of(items.len().min(5)) * 30.0 + 8.0;
        let list = Rect::from_min_size(
            pos2(rect.left() + 24.0, rect.top() + top + 37.0),
            vec2(412.0, list_height),
        );
        ui.painter().rect_filled(
            list,
            egui::CornerRadius::same(paint::radius_u8(theme::R0)),
            theme::C7,
        );
        ui.painter().rect_stroke(
            list,
            egui::CornerRadius::same(paint::radius_u8(theme::R0)),
            Stroke::new(1.0, theme::C13),
            StrokeKind::Inside,
        );
        for (index, device) in items.iter().take(5).enumerate() {
            let row = Rect::from_min_size(
                pos2(
                    list.left() + 4.0,
                    list.top() + 4.0 + theme::f32_of(index) * 30.0,
                ),
                vec2(list.width() - 8.0, 30.0),
            );
            if ui
                .interact(
                    row,
                    Id::unique(0x7200u64 + index as u64 + top as u64 * 10),
                    Sense::click(),
                )
                .clicked()
            {
                let kind = match combo {
                    DialogCombo::Camera => "camera",
                    DialogCombo::Mic => "mic",
                    DialogCombo::Speaker => "speaker",
                };
                match combo {
                    DialogCombo::Camera => draft.camera.clone_from(&device.id),
                    DialogCombo::Mic => draft.mic.clone_from(&device.id),
                    DialogCombo::Speaker => draft.speaker.clone_from(&device.id),
                }
                draft
                    .pending
                    .push(session::device_action(kind, &device.id, &device.label));
                draft.combo = None;
            }
            paint::text_left(
                &ui.painter().with_clip_rect(row),
                row,
                &device.label,
                theme::t3(),
                theme::DARK_TEXT,
            );
        }
    }

    fn draw_settings_footer(&mut self, ui: &egui::Ui, rect: Rect) {
        let Some(Dialog::Settings(draft)) = self.dialog.as_mut() else {
            return;
        };
        let mic_slider = Rect::from_min_size(
            pos2(rect.left() + 24.0, rect.top() + 540.0),
            vec2(300.0, 20.0),
        );
        let vol_slider = Rect::from_min_size(
            pos2(rect.left() + 24.0, rect.top() + 568.0),
            vec2(300.0, 20.0),
        );
        for (slider, id, value) in [
            (mic_slider, 0x7301u64, draft.mic_volume),
            (vol_slider, 0x7302u64, self.mic_volume),
        ] {
            if let Some(new) = Self::draw_setting_slider(ui, slider, id, value) {
                if id == 0x7301u64 {
                    draft.mic_volume = new;
                } else {
                    self.mic_volume = new;
                    self.texts.set_mic_percent(new);
                }
            }
        }
        let noise = Rect::from_min_size(
            pos2(rect.left() + 24.0, rect.top() + 596.0),
            vec2(16.0, 16.0),
        );
        ui.painter().rect_stroke(
            noise,
            egui::CornerRadius::same(paint::radius_u8(theme::R0)),
            Stroke::new(1.0, theme::C5),
            StrokeKind::Inside,
        );
        if draft.flags.noise {
            ui.painter()
                .rect_filled(noise.shrink(3.0), egui::CornerRadius::same(2), theme::C3);
        }
        if ui
            .interact(noise.expand(6.0), Id::unique(0x7401u64), Sense::click())
            .clicked()
        {
            draft.flags.noise = !draft.flags.noise;
        }
        let cancel = Rect::from_min_size(
            pos2(rect.left() + 180.0, rect.top() + 608.0),
            vec2(100.0, 40.0),
        );
        let accept = Rect::from_min_size(
            pos2(rect.left() + 292.0, rect.top() + 608.0),
            vec2(140.0, 40.0),
        );
        if paint::text_button(
            ui,
            cancel,
            0x7501,
            self.i18n.tr("close"),
            paint::TextButtonStyle {
                font: theme::t6(),
                background: theme::C14,
                text_color: theme::DARK_TEXT,
                radius: theme::R3,
            },
            true,
            true,
        )
        .clicked()
        {
            self.dialog = None;
            self.plan = None;
            return;
        }
        if paint::text_button(
            ui,
            accept,
            0x7502,
            self.i18n.tr("answer"),
            paint::TextButtonStyle {
                font: theme::t6(),
                background: theme::C3,
                text_color: theme::C7,
                radius: theme::R3,
            },
            true,
            true,
        )
        .clicked()
        {
            let pending = std::mem::take(&mut draft.pending);
            let volume = draft.mic_volume;
            let auto = draft.mic_auto;
            self.dialog = None;
            self.plan = None;
            for action in pending {
                self.send_raw(action);
            }
            self.send(Action::MicVolume { value: volume });
            self.send(Action::MicAutoGain { on: auto });
        }
    }

    fn draw_setting_slider(ui: &egui::Ui, slider: Rect, id: u64, value: u8) -> Option<u8> {
        let painter = ui.painter();
        let track = Rect::from_center_size(slider.center(), vec2(slider.width(), 4.0));
        painter.rect_filled(track, egui::CornerRadius::same(2), theme::C13);
        painter.rect_filled(
            Rect::from_min_size(
                track.min,
                vec2(track.width() * f32::from(value) / 100.0, 4.0),
            ),
            egui::CornerRadius::same(2),
            theme::C3,
        );
        painter.circle_filled(
            pos2(
                track.left() + track.width() * f32::from(value) / 100.0,
                track.center().y,
            ),
            8.0,
            theme::C3,
        );
        let response = ui.interact(slider.expand(8.0), Id::unique(id), Sense::click_and_drag());
        if response.dragged() || response.clicked() {
            let x = response
                .interact_pointer_pos()
                .map_or(slider.left(), |pos| pos.x);
            return Some(((x - slider.left()) / slider.width() * 100.0).clamp(0.0, 100.0) as u8);
        }
        None
    }
}

fn menu_width(kind: MenuKind, screen: Rect, compact: bool) -> f32 {
    match kind {
        MenuKind::Share => 180.0,
        MenuKind::ShareWindows => 240.0,
        MenuKind::Member(_) => 220.0,
        _ if compact => (screen.width() - 12.0).max(1.0),
        _ => (screen.width() - 16.0).clamp(1.0, 320.0),
    }
}

fn menu_rect(
    kind: MenuKind,
    anchor: Rect,
    width: f32,
    height: f32,
    screen: Rect,
    compact: bool,
) -> Rect {
    let (x, y) = match kind {
        MenuKind::Member(_) => (
            window::clamp(anchor.left(), screen.left() + 8.0, screen.right() - 228.0),
            window::clamp(anchor.top(), screen.top() + 8.0, screen.bottom() - 140.0),
        ),
        MenuKind::Share | MenuKind::ShareWindows => {
            (screen.left() + 8.0, screen.bottom() - 70.0 - height)
        }
        _ if compact => (screen.left() + 6.0, screen.bottom() - 56.0 - height),
        _ => {
            let x = window::clamp(
                anchor.center().x - width / 2.0,
                screen.left() + 8.0,
                screen.right() - 8.0 - width,
            );
            let mut y = anchor.top() - height - 8.0;
            if y < screen.top() + 8.0 {
                y = anchor.bottom() + 8.0;
            }
            (
                x,
                window::clamp(y, screen.top() + 8.0, screen.bottom() - 8.0 - height),
            )
        }
    };
    window::rect(pos2(x, y), vec2(width, height))
}

fn draw_menu_scrollbar(
    ui: &egui::Ui,
    rect: Rect,
    scroll: f32,
    scroll_max: f32,
    height: f32,
    content_height: f32,
) {
    if scroll_max <= 0.0 {
        return;
    }
    let track = Rect::from_min_size(
        pos2(rect.right() - 7.0, rect.top() + 4.0),
        vec2(4.0, rect.height() - 8.0),
    );
    ui.painter()
        .rect_filled(track, egui::CornerRadius::same(2), theme::MENU_LINE);
    let thumb_h = (track.height() * height / content_height).max(20.0);
    let thumb_y = track.top() + (track.height() - thumb_h) * (scroll / scroll_max);
    ui.painter().rect_filled(
        Rect::from_min_size(pos2(track.left(), thumb_y), vec2(4.0, thumb_h)),
        egui::CornerRadius::same(2),
        theme::C8,
    );
}

fn menu_height(menu: &Menu) -> f32 {
    let padding = if menu.row_h < 30.0 {
        12.0
    } else {
        theme::G2 * 2.0
    };
    padding
        + menu
            .items
            .iter()
            .map(|item| menu_item_height(item, menu.row_h))
            .sum::<f32>()
        + if menu.mic_row_at.is_some() {
            MENU_MIC_ROW_H
        } else {
            0.0
        }
}

fn menu_item_height(item: &MenuItem, row_h: f32) -> f32 {
    if item.separator {
        9.0
    } else {
        row_h
    }
}

fn header_item(label: &str) -> MenuItem {
    MenuItem {
        label: label.to_owned(),
        selected: false,
        header: true,
        separator: false,
        icon: None,
        action: None,
        local: None,
    }
}

fn header_item_with_icon(label: &str, icon: Icon) -> MenuItem {
    MenuItem {
        label: label.to_owned(),
        selected: false,
        header: true,
        separator: false,
        icon: Some(icon),
        action: None,
        local: None,
    }
}

fn separator_item() -> MenuItem {
    MenuItem {
        label: String::new(),
        selected: false,
        header: false,
        separator: true,
        icon: None,
        action: None,
        local: None,
    }
}

fn push_devices(
    items: &mut Vec<MenuItem>,
    devices: &[Device],
    kind: &str,
    preferred: &str,
    default_id: &str,
    default_label: &str,
    no_devices: &str,
) {
    if devices.is_empty() {
        items.push(header_item(no_devices));
        if kind != "camera" {
            items.push(MenuItem {
                label: default_label.to_owned(),
                selected: true,
                header: false,
                separator: false,
                icon: None,
                action: Some(session::device_action(kind, "", default_label)),
                local: None,
            });
        }
        return;
    }
    let current = if devices.iter().any(|device| device.id == preferred) {
        preferred
    } else {
        ""
    };
    for device in devices {
        items.push(MenuItem {
            label: if device.label.is_empty() {
                device.id.clone()
            } else {
                device.label.clone()
            },
            selected: current == device.id,
            header: false,
            separator: false,
            icon: None,
            action: Some(session::device_action(kind, &device.id, &device.label)),
            local: None,
        });
    }
    if kind != "camera" {
        items.push(MenuItem {
            label: default_label.to_owned(),
            selected: current.is_empty() && (default_id.is_empty() || preferred.is_empty()),
            header: false,
            separator: false,
            icon: None,
            action: Some(session::device_action(kind, "", default_label)),
            local: None,
        });
    }
}

fn blurred_avatar(image: &egui::ColorImage, target: usize) -> egui::ColorImage {
    let target = target.max(1);
    let mut pixels = vec![egui::Color32::TRANSPARENT; target * target];
    let size = image.resolution();
    let source = image.pixels();
    for y in 0..target {
        for x in 0..target {
            let x0 = x * size[0] / target;
            let y0 = y * size[1] / target;
            let x1 = ((x + 1) * size[0] / target).max(x0 + 1);
            let y1 = ((y + 1) * size[1] / target).max(y0 + 1);
            let mut r = 0u32;
            let mut g = 0u32;
            let mut b = 0u32;
            let mut count = 0u32;
            for yy in y0..y1.min(size[1]) {
                for xx in x0..x1.min(size[0]) {
                    let pixel = source[yy * size[0] + xx];
                    r += u32::from(pixel.r());
                    g += u32::from(pixel.g());
                    b += u32::from(pixel.b());
                    count += 1;
                }
            }
            pixels[y * target + x] = egui::Color32::from_rgb(
                u8::try_from(r.checked_div(count).unwrap_or(0)).unwrap_or(0),
                u8::try_from(g.checked_div(count).unwrap_or(0)).unwrap_or(0),
                u8::try_from(b.checked_div(count).unwrap_or(0)).unwrap_or(0),
            );
        }
    }
    egui::ColorImage::new([target, target], pixels)
}

fn fetch_avatar(url: &str) -> Option<egui::ColorImage> {
    let bytes = if let Some(path) = url.strip_prefix("file://") {
        std::fs::read(path).ok()?
    } else {
        let url = if url.starts_with("//") {
            format!("https:{url}")
        } else {
            url.to_owned()
        };
        let mut response = ureq::get(&url)
            .header("User-Agent", "Mozilla/5.0 Zalo-Linux zcall")
            .call()
            .ok()?;
        response.body_mut().read_to_vec().ok()?
    };
    if bytes.len() > 8 * 1024 * 1024 {
        return None;
    }
    let image = image::load_from_memory(&bytes).ok()?;
    let rgba = image.to_rgba8();
    let longest = rgba.width().max(rgba.height());
    let scale = 160.0 / f32::from(u16::try_from(longest).unwrap_or(u16::MAX));
    let rgba = if longest > 160 {
        image::imageops::resize(
            &rgba,
            (f32::from(u16::try_from(rgba.width()).unwrap_or(u16::MAX)) * scale).round() as u32,
            (f32::from(u16::try_from(rgba.height()).unwrap_or(u16::MAX)) * scale).round() as u32,
            image::imageops::FilterType::Triangle,
        )
    } else {
        rgba
    };
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    ))
}

fn fit_rect(outer: Rect, source_w: f32, source_h: f32, cover: bool) -> Rect {
    if source_w <= 0.0 || source_h <= 0.0 {
        return outer;
    }
    let source_ratio = source_w / source_h;
    let outer_ratio = outer.width() / outer.height().max(1.0);
    let use_width = if cover {
        source_ratio < outer_ratio
    } else {
        source_ratio >= outer_ratio
    };
    if use_width {
        let height = outer.width() / source_ratio;
        Rect::from_center_size(outer.center(), vec2(outer.width(), height))
    } else {
        let width = outer.height() * source_ratio;
        Rect::from_center_size(outer.center(), vec2(width, outer.height()))
    }
}
