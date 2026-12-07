//! The egui call window and incoming-call notice.
//!
//! This module runs in the same `zcall` executable, selected by `main` when the
//! helper re-executes itself with `--ui`. No JavaScript, TCP loopback, plugin,
//! or environment-variable UI bridge is involved.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use egui::{pos2, vec2, Color32, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use serde_json::json;

use crate::gui::assets::Assets;
use crate::gui::audio::{Sound, SoundPlayer};
use crate::gui::command::{Action, UiCommand};
use crate::gui::events::{Device, Devices, Event, FrameData, Message, NetworkState, ScreenSource};
use crate::gui::i18n::{I18n, Locale, Params};
use crate::gui::layout;
use crate::gui::paint::{self, ButtonStyle, Icon};
use crate::gui::session::{self, Session};
use crate::gui::state::{CallState, Params as StateParams, Phase};
use crate::gui::theme;

const CLOSE_DELAY: Duration = Duration::from_millis(1500);
const TOAST_TIME: Duration = Duration::from_millis(6000);
const INCOMING_SHAKE: Duration = Duration::from_millis(6000);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WindowPlan {
    Incoming { no_answer: bool },
    Voice,
    Video,
    Compact,
    Settings,
    SharePicker,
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
    Speaker,
    All,
    Share,
    More,
    Member(u32),
}

struct MenuItem {
    label: String,
    selected: bool,
    header: bool,
    separator: bool,
    action: Option<Vec<u8>>,
    local: Option<LocalAction>,
}

#[derive(Clone, Copy, Debug)]
enum LocalAction {
    Fullscreen,
    Layout,
    Settings,
    Compact,
    HideSelf,
    Share,
    ShareMonitor,
    ShareList,
    Invite,
}

struct Menu {
    kind: MenuKind,
    anchor: Pos2,
    rect: Rect,
    items: Vec<MenuItem>,
    mic_row: bool,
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

#[derive(Clone, Copy, Debug, Default)]
struct InputFlags {
    local_hidden: bool,
    closing: bool,
    push_to_talk: bool,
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

struct ShareDraft {
    sources: Vec<ScreenSource>,
    selected: Option<usize>,
    audio: bool,
    page: usize,
    action: Option<Vec<u8>>,
}

enum Dialog {
    Settings(SettingsDraft),
    Share(ShareDraft),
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
    icons: crate::gui::assets::IconTextures,
    state: CallState,
    texts: Texts,
    devices: Devices,
    network: NetworkState,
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
    input_flags: InputFlags,
    connection: ConnectionFlags,
    group_layout: GroupLayout,
    pinned: Option<u32>,
    talking: Option<u32>,
    plan: Option<WindowPlan>,
    next_request: u32,
    screen_request: Option<u32>,
    close_at: Option<Instant>,
    started_at: Instant,
    exit_allowed: Arc<AtomicBool>,
    shake_until: Option<Instant>,
    mic_level: u8,
    mic_volume: u8,
    mic_auto: bool,
    last_mic_sent: Instant,
    reported_widths: Vec<(u32, u32)>,
    screen_sources: Vec<ScreenSource>,
}

impl App {
    pub(super) fn new(
        cc: &eframe::CreationContext<'_>,
        assets: Assets,
        socket: std::path::PathBuf,
        locale: Locale,
    ) -> Result<Self, String> {
        assets.install_fonts(&cc.egui_ctx)?;
        cc.egui_ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = vec2(0.0, 0.0);
            style.spacing.window_margin = egui::Margin::ZERO;
            style.visuals.window_fill = Color32::TRANSPARENT;
            style.visuals.panel_fill = Color32::TRANSPARENT;
        });
        let ctx = cc.egui_ctx.clone();
        let session = Session::start(socket, ctx.clone())?;
        let i18n = I18n::load(locale);
        let (avatar_tx, avatar_rx) = std::sync::mpsc::channel();
        let mut app = Self {
            i18n,
            session,
            sound: SoundPlayer::new(assets.clone()),
            assets,
            ctx,
            icons: crate::gui::assets::IconTextures::default(),
            state: CallState::default(),
            texts: Texts::default(),
            devices: Devices::default(),
            network: NetworkState::Stable,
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
            input_flags: InputFlags::default(),
            connection: ConnectionFlags {
                engine_connected: true,
                notice_mode: true,
            },
            group_layout: GroupLayout::Grid,
            pinned: None,
            talking: None,
            plan: None,
            next_request: 1,
            screen_request: None,
            close_at: None,
            started_at: Instant::now(),
            exit_allowed: Arc::new(AtomicBool::new(false)),
            shake_until: None,
            mic_level: 0,
            mic_volume: 100,
            mic_auto: true,
            last_mic_sent: Instant::now(),
            reported_widths: Vec::new(),
            screen_sources: Vec::new(),
        };
        app.rebuild_texts();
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
        while let Some(event) = self.session.try_recv() {
            self.handle_event(ctx, event);
        }
        self.update_timer();
        self.update_toasts();
        self.handle_keyboard(ctx);
        if ctx.input(|input| input.viewport().close_requested())
            && !self.input_flags.closing
            && self.close_at.is_none()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.dialog.is_some() {
                self.dialog = None;
                self.plan = None;
            } else {
                if self.state.is_incoming() {
                    self.send(Action::Reject);
                } else if !self.state.is_ended() {
                    self.send(Action::Hangup);
                }
                self.close_later(ctx, Duration::from_millis(250));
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
        if self
            .close_at
            .is_some_and(|deadline| Instant::now() >= deadline)
            && !self.input_flags.closing
        {
            self.input_flags.closing = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn apply_plan(&mut self, ctx: &egui::Context) {
        let desired = if matches!(self.dialog, Some(Dialog::Settings(_))) {
            WindowPlan::Settings
        } else if matches!(self.dialog, Some(Dialog::Share(_))) {
            WindowPlan::SharePicker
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
        let (size, position) = match desired {
            WindowPlan::Incoming { no_answer } => (
                layout::incoming_size(self.state.flags.video, no_answer),
                layout::incoming_pos(screen),
            ),
            WindowPlan::Voice => (
                layout::voice_size(screen),
                layout::centered(layout::voice_size(screen), screen),
            ),
            WindowPlan::Video => (
                layout::video_size(screen),
                layout::centered(layout::video_size(screen), screen),
            ),
            WindowPlan::Compact => (layout::compact_size(), layout::compact_pos(screen)),
            WindowPlan::Settings => (
                vec2(460.0, 680.0),
                layout::dialog_pos(vec2(460.0, 680.0), screen),
            ),
            WindowPlan::SharePicker => (
                vec2(470.0, 560.0),
                layout::dialog_pos(vec2(470.0, 560.0), screen),
            ),
        };
        if self.flags.fullscreen {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            self.flags.fullscreen = false;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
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
                self.show_toast(self.i18n.tr("reconnecting").to_owned());
            }
            Event::Message(message) => self.apply_message(ctx, message),
        }
    }

    fn apply_state(&mut self, ctx: &egui::Context, state: CallState) {
        let previous = self.state.phase;
        let was_sharing = self.state.local.sharing;
        self.state = state;
        self.connection.engine_connected = true;
        let wanted = if self.state.is_incoming() {
            crate::gui::assets::IconTextures::incoming()
        } else {
            crate::gui::assets::IconTextures::all()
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
            self.connection.notice_mode = true;
            self.flags.compact = false;
            self.flags.fullscreen = false;
            self.close_at = None;
            self.shake_until = if self.state.status_code == "incomingGroupUnsupported" {
                None
            } else {
                Some(Instant::now() + INCOMING_SHAKE)
            };
            self.input_flags.local_hidden = false;
            self.textures.clear();
            self.sound.play(Sound::Ringtone, true);
        } else if self.state.is_ended() {
            self.textures.clear();
            self.input_flags.local_hidden = false;
            self.close_later(ctx, CLOSE_DELAY);
            self.shake_until = None;
            self.sound.play(Sound::End, false);
        } else {
            self.connection.notice_mode = false;
            self.exit_allowed.store(false, Ordering::Release);
            self.close_at = None;
            self.shake_until = None;
            self.input_flags.local_hidden = false;
            if previous == Phase::Incoming {
                self.plan = None;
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
                self.close_later(ctx, CLOSE_DELAY);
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
                self.open_share_dialog();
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

    fn close_later(&mut self, ctx: &egui::Context, delay: Duration) {
        if self.close_at.is_some() {
            return;
        }
        self.close_at = Some(Instant::now() + delay);
        self.exit_allowed.store(true, Ordering::Release);
        ctx.request_repaint_after(delay + Duration::from_millis(100));
        // The UI is a short-lived process of the engine; a timer guarantees the
        // private pages are returned even if the compositor stops repainting.
        let allowed = Arc::clone(&self.exit_allowed);
        std::thread::Builder::new()
            .name("zcall-ui-exit".into())
            .spawn(move || {
                std::thread::sleep(delay + Duration::from_millis(150));
                if allowed.load(Ordering::Acquire) {
                    std::process::exit(0);
                }
            })
            .ok();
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
                Color32::from_rgb(150, 150, 150),
            );
            painter.rect_filled(
                rect,
                egui::CornerRadius::ZERO,
                Color32::from_black_alpha(70),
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
        self.texts.title.push_str("Zalo Call");
        if !self.texts.peer_name.is_empty() {
            self.texts.title.push_str(" - ");
            self.texts.title.push_str(&self.texts.peer_name);
        }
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
        if let Some(kbps) = self.state.network_kbps {
            let mut buffer = [0u8; 16];
            let len = theme::format_kbps(kbps, &mut buffer);
            std::str::from_utf8(&buffer[..len])
                .unwrap_or("")
                .clone_into(&mut self.texts.network);
            return;
        }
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
                self.close_later(ctx, Duration::from_millis(1200));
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

    fn apply_frame(&mut self, ctx: &egui::Context, frame: &FrameData) {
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
                return;
            }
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
        self.pump(ctx);
        self.apply_plan(ctx);
        if self
            .plan
            .is_some_and(|plan| matches!(plan, WindowPlan::Incoming { .. }))
            && self
                .shake_until
                .is_some_and(|deadline| Instant::now() < deadline)
        {
            ctx.request_repaint_after(Duration::from_millis(40));
        } else if self.state.is_connected() {
            ctx.request_repaint_after(Duration::from_secs(1));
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
        self.draw_toasts(ui, rect);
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

fn params(params: &crate::gui::state::Params) -> Params {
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
        Phase::Incoming => "incoming",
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
        self.menu.is_none() && self.dialog.is_none() && !self.input_flags.closing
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

    fn draw_incoming(&mut self, _ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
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
            self.close_later(ui.ctx(), Duration::from_millis(1200));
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
                    enabled: !self.input_flags.closing,
                    active: false,
                    style: ButtonStyle::filled(theme::C9, theme::R4, theme::C7),
                },
                input,
            )
            .clicked()
        {
            self.send(Action::Reject);
            self.texts.status = self.i18n.tr("declined").to_owned();
            self.close_later(ui.ctx(), Duration::from_millis(1200));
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
                    enabled: !self.input_flags.closing,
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
            self.close_at = None;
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
                        enabled: !self.input_flags.closing,
                        active: false,
                        style: ButtonStyle::filled(theme::C11, theme::R4, theme::C7),
                    },
                    input,
                )
                .clicked()
            {
                self.send(Action::Accept { cam_off: false });
                self.close_at = None;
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

    fn draw_call(&mut self, ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
        if self.flags.compact {
            self.draw_compact(ctx, ui, rect);
            return;
        }
        if self.state.flags.group {
            self.draw_group(ctx, ui, rect);
        } else if self.state.flags.video {
            self.draw_video(ctx, ui, rect);
        } else {
            self.draw_voice(ctx, ui, rect);
            return;
        }
        self.draw_top_controls(ctx, ui, rect);
        self.draw_bar(ctx, ui, rect);
    }

    fn draw_compact(&mut self, _ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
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
                    icon: Icon::Expand,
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
        }
    }

    fn draw_video(&mut self, ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
        let painter = ui.painter();
        let stage = Rect::from_min_size(rect.min, vec2(rect.width(), rect.height() - 50.0));
        painter.rect_filled(stage, egui::CornerRadius::ZERO, theme::C0);
        if self.state.peer.cam_off || self.texture(false, 0).is_none() {
            let background = if self.state.avatar.is_empty() {
                self.state.self_avatar.as_str()
            } else {
                self.state.avatar.as_str()
            };
            self.draw_avatar_background(painter, stage, background);
        }
        let video_shown = self
            .texture(false, 0)
            .filter(|_| !self.state.peer.cam_off)
            .map(|texture| {
                let [tw, th] = texture.resolution();
                let target = fit_rect(stage, theme::f32_of(tw), theme::f32_of(th), true);
                painter.image(
                    texture.id(),
                    target,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            })
            .is_some();
        if !video_shown {
            let avatar = Rect::from_center_size(stage.center(), vec2(120.0, 120.0));
            self.draw_avatar(
                ui,
                avatar,
                &self.state.avatar,
                &self.texts.peer_initial,
                Color32::from_rgb(0x2A, 0x2F, 0x36),
            );
            painter.circle_stroke(avatar.center(), 60.0, Stroke::new(1.0, theme::C18));
            let name_rect = Rect::from_center_size(
                pos2(stage.center().x, stage.center().y + 82.0),
                vec2(400.0, 28.0),
            );
            let clipped = painter.with_clip_rect(name_rect);
            paint::text_center(
                &clipped,
                name_rect,
                &self.texts.peer_name,
                theme::t1(),
                theme::C7,
            );
            if !self.texts.status.is_empty() {
                let status_rect = Rect::from_center_size(
                    pos2(stage.center().x, stage.center().y + 108.0),
                    vec2(400.0, 20.0),
                );
                let clipped = painter.with_clip_rect(status_rect);
                paint::text_center(
                    &clipped,
                    status_rect,
                    &self.texts.status,
                    theme::t3(),
                    theme::C8,
                );
            }
        }
        let chip = Rect::from_min_size(stage.min, vec2(70.0, 33.0));
        painter.rect_filled(chip, egui::CornerRadius::ZERO, theme::C16);
        paint::text_center(painter, chip, self.texts.timer(), theme::t4(), theme::C7);
        self.draw_peer_notes(painter, stage);
        self.draw_self_pip(ctx, ui, rect);
        let _ = ctx;
    }

    fn draw_peer_notes(&self, painter: &egui::Painter, stage: Rect) {
        let notes = [
            (self.state.flags.video && self.state.peer.cam_off && self.state.is_connected())
                .then(|| self.i18n.tr("peerCamOff")),
            (self.state.peer.muted && self.state.is_connected())
                .then(|| self.i18n.tr("peerMicOff")),
            (self.state.peer.sharing && self.state.is_connected())
                .then(|| self.i18n.tr("peerSharing")),
        ];
        let gap = 6.0;
        let mut total = 0.0;
        for note in notes.iter().flatten() {
            total += note_pill_width(note) + gap;
        }
        let mut x = stage.center().x - (total - gap).max(0.0) / 2.0;
        for note in notes.iter().flatten() {
            let width = note_pill_width(note);
            let rect = Rect::from_min_size(pos2(x, stage.top() + 10.0), vec2(width, 26.0));
            painter.rect_filled(
                rect,
                egui::CornerRadius::same(13),
                Color32::from_rgb(0x0A, 0x0A, 0x0A),
            );
            paint::text_center(painter, rect, note, theme::t4(), theme::C7);
            x += width + gap;
        }
        if !self.texts.notice.is_empty() {
            let width = 360.0_f32.min(stage.width() - 32.0);
            let rect = Rect::from_min_size(
                pos2(stage.center().x - width / 2.0, stage.top() + 44.0),
                vec2(width, 32.0),
            );
            painter.rect_filled(
                rect,
                egui::CornerRadius::same(paint::radius_u8(theme::R0)),
                Color32::from_rgba_unmultiplied(176, 32, 32, 220),
            );
            paint::text_center(painter, rect, &self.texts.notice, theme::t4(), theme::C7);
        }
    }

    fn draw_self_pip(&mut self, ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
        let painter = ui.painter();
        let pip = Rect::from_min_size(
            pos2(rect.right() - 186.0, rect.top() + 16.0),
            vec2(170.0, 96.0),
        );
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
                        icon: Icon::Expand,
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
        painter.rect_filled(pip, egui::CornerRadius::same(8), theme::C2);
        if let Some(texture) = self.texture(true, 0) {
            let [tw, th] = texture.resolution();
            let target = fit_rect(pip, theme::f32_of(tw), theme::f32_of(th), false);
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
        let hide = Rect::from_min_size(pos2(pip.right() - 26.0, pip.top() + 4.0), vec2(22.0, 22.0));
        if self
            .control(
                ui,
                Control {
                    rect: hide,
                    id: 0x1102,
                    icon: if self.input_flags.local_hidden {
                        Icon::Expand
                    } else {
                        Icon::Minimize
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

    fn draw_voice(&mut self, ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
        self.draw_voice_header(ui, rect);
        self.draw_voice_buttons(ui, rect);
        self.draw_peer_notes(ui.painter(), rect);
        let _ = ctx;
    }

    fn draw_voice_header(&self, ui: &egui::Ui, rect: Rect) {
        let painter = ui.painter();
        self.draw_avatar_background(painter, rect, &self.state.avatar);
        paint::gradient(
            painter,
            rect,
            Color32::from_rgba_unmultiplied(0x00, 0x75, 0xFF, 220),
            Color32::from_rgba_unmultiplied(0x39, 0x89, 0xFF, 210),
            18,
        );
        painter.circle_filled(
            pos2(rect.left() + 32.0, rect.top() + 28.0),
            90.0,
            Color32::from_rgba_premultiplied(57, 137, 255, 52),
        );
        let avatar = Rect::from_center_size(
            pos2(rect.center().x, rect.top() + 140.0),
            vec2(120.0, 120.0),
        );
        paint::avatar(
            painter,
            avatar,
            &self.texts.peer_initial,
            Color32::from_rgba_premultiplied(255, 255, 255, 40),
        );
        painter.circle_stroke(avatar.center(), 60.0, Stroke::new(1.0, theme::C18));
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
        let chip =
            Rect::from_center_size(pos2(rect.center().x, rect.top() + 344.0), vec2(200.0, 48.0));
        painter.rect_filled(chip, egui::CornerRadius::same(8), theme::C16);
        let quality = if self.texts.network.is_empty() {
            self.i18n.tr("connected")
        } else {
            &self.texts.network
        };
        paint::text_center(painter, chip, quality, theme::t3(), theme::C7);
    }

    fn draw_voice_buttons(&mut self, ui: &egui::Ui, rect: Rect) {
        let y = rect.top() + 420.0;
        let input = self.input_enabled();
        self.draw_voice_media_buttons(ui, rect, y, input);
        self.draw_voice_utility_buttons(ui, rect, input);
        self.draw_labels(ui.painter(), rect, y);
    }

    fn draw_voice_media_buttons(&mut self, ui: &egui::Ui, rect: Rect, y: f32, input: bool) {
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
                    style: ButtonStyle::filled(theme::C17, theme::R3, theme::C7),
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
                    style: ButtonStyle::bordered(theme::C17, theme::R0, theme::C7, theme::C18),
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
                    style: ButtonStyle::filled(theme::C17, theme::R3, theme::C7),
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
                    style: ButtonStyle::bordered(theme::C17, theme::R0, theme::C7, theme::C18),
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

    fn draw_group(&mut self, ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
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
        member: Option<&crate::gui::state::Member>,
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

    fn draw_top_controls(&mut self, _ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
        let input = self.input_enabled();
        if !self.flags.compact && !self.state.local.sharing {
            return;
        }
        let pill = Rect::from_min_size(
            pos2(rect.right() - 116.0, rect.top() + 6.0),
            vec2(80.0, 26.0),
        );
        let label = if self.flags.compact {
            self.i18n.tr("expand")
        } else {
            self.i18n.tr("compact")
        };
        if paint::text_button(
            ui,
            pill,
            0x3002,
            label,
            paint::TextButtonStyle {
                font: theme::t5(),
                background: theme::C15,
                text_color: theme::C7,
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
        let bar = Rect::from_min_size(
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
                    enabled: connected && self.state.has_video(),
                    active: self.state.local.sharing,
                    style: ButtonStyle::transparent(theme::R3),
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
        let invite_rect = button(pos.invite);
        let invite_enabled = connected && (!self.state.flags.group || self.state.flags.host);
        if self
            .control(
                ui,
                Control {
                    rect: invite_rect,
                    id: 0x4002,
                    icon: Icon::Plus,
                    enabled: invite_enabled,
                    active: false,
                    style: ButtonStyle::transparent(theme::R3),
                },
                input,
            )
            .clicked()
        {
            self.send(Action::InviteMembers);
        }
        if self.state.flags.group && layout::show_left_tools(rect.width()) {
            let add_rect = button(pos.add);
            if self
                .control(
                    ui,
                    Control {
                        rect: add_rect,
                        id: 0x4003,
                        icon: Icon::Plus,
                        enabled: invite_enabled,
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
        let painter = ui.painter();
        for x in [pos.speaker.x, pos.mic.x] {
            let pill = Rect::from_min_size(
                pos2(rect.left() + x, rect.top() + pos.speaker.y),
                vec2(77.0, 40.0),
            );
            painter.rect_filled(
                pill,
                egui::CornerRadius::same(paint::radius_u8(theme::R3)),
                Color32::from_rgb(0x1A, 0x1A, 0x1A),
            );
            painter.rect_stroke(
                pill,
                egui::CornerRadius::same(paint::radius_u8(theme::R3)),
                Stroke::new(0.5, Color32::from_rgba_unmultiplied(255, 255, 255, 40)),
                StrokeKind::Inside,
            );
        }
        self.draw_bar_speaker(ui, rect);
        self.draw_bar_mic(ui, rect);
    }

    fn draw_bar_speaker(&mut self, ui: &egui::Ui, rect: Rect) {
        let pos = layout::bar_button_pos(rect.width(), rect.height());
        let size = layout::tool_size(rect.width());
        let input = self.input_enabled();
        let connected = self.state.is_connected();
        let speaker_rect = Rect::from_min_size(
            pos2(rect.left() + pos.speaker.x, rect.top() + pos.speaker.y),
            vec2(size, size),
        );
        if self
            .control(
                ui,
                Control {
                    rect: speaker_rect,
                    id: 0x4004,
                    icon: if self.state.audio.speaker_off {
                        Icon::SpeakerOff
                    } else {
                        Icon::Speaker
                    },
                    enabled: connected,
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
        let speaker_drop = Rect::from_min_size(
            pos2(
                rect.left() + pos.speaker_drop.x,
                rect.top() + pos.speaker_drop.y,
            ),
            vec2(37.0, 37.0),
        );
        if self
            .control(
                ui,
                Control {
                    rect: speaker_drop,
                    id: 0x4005,
                    icon: Icon::Caret,
                    enabled: connected,
                    active: false,
                    style: ButtonStyle::bordered(theme::C17, theme::R0, theme::C7, theme::C18),
                },
                input,
            )
            .clicked()
        {
            self.open_device_menu(MenuKind::Speaker, speaker_drop);
        }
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
        }
    }

    fn draw_bar_mic(&mut self, ui: &egui::Ui, rect: Rect) {
        let pos = layout::bar_button_pos(rect.width(), rect.height());
        let size = layout::tool_size(rect.width());
        let input = self.input_enabled();
        let connected = self.state.is_connected();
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
                    icon: if !connected {
                        Icon::MicDisabled
                    } else if self.state.audio.muted {
                        Icon::MicOff
                    } else {
                        Icon::Mic
                    },
                    enabled: connected,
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
        let mic_drop = Rect::from_min_size(
            pos2(rect.left() + pos.mic_drop.x, rect.top() + pos.mic_drop.y),
            vec2(37.0, 37.0),
        );
        if self
            .control(
                ui,
                Control {
                    rect: mic_drop,
                    id: 0x4008,
                    icon: Icon::Caret,
                    enabled: connected,
                    active: false,
                    style: ButtonStyle::bordered(theme::C17, theme::R0, theme::C7, theme::C18),
                },
                input,
            )
            .clicked()
        {
            self.open_device_menu(MenuKind::Mic, mic_drop);
        }
    }

    fn draw_bar_right(&mut self, ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
        self.draw_bar_display_tools(ctx, ui, rect);
        if self.state.flags.group || self.local_video_visible() {
            self.draw_bar_camera_tools(ui, rect);
        }
    }

    fn local_video_visible(&self) -> bool {
        self.texture(true, 0).is_some()
            || (self.texture(false, 0).is_some() && !self.state.peer.cam_off)
            || self.state.local.camera_on
    }

    fn draw_bar_display_tools(&mut self, ctx: &egui::Context, ui: &egui::Ui, rect: Rect) {
        let pos = layout::bar_button_pos(rect.width(), rect.height());
        let size = layout::tool_size(rect.width());
        let input = self.input_enabled();
        let connected = self.state.is_connected();
        let settings_rect = Rect::from_min_size(
            pos2(rect.left() + pos.settings.x, rect.top() + pos.settings.y),
            vec2(size, size),
        );
        if self
            .control(
                ui,
                Control {
                    rect: settings_rect,
                    id: 0x4009,
                    icon: Icon::Settings,
                    enabled: connected,
                    active: false,
                    style: ButtonStyle::transparent(theme::R3),
                },
                input,
            )
            .clicked()
        {
            self.open_settings();
        }
        let full_rect = Rect::from_min_size(
            pos2(
                rect.left() + pos.fullscreen.x,
                rect.top() + pos.fullscreen.y,
            ),
            vec2(size, size),
        );
        if self
            .control(
                ui,
                Control {
                    rect: full_rect,
                    id: 0x400a,
                    icon: if self.flags.fullscreen {
                        Icon::FullscreenOff
                    } else {
                        Icon::Fullscreen
                    },
                    enabled: connected && !self.flags.compact,
                    active: self.flags.fullscreen,
                    style: ButtonStyle::transparent(theme::R3),
                },
                input,
            )
            .clicked()
        {
            self.flags.fullscreen = !self.flags.fullscreen;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.flags.fullscreen));
        }
        if self.state.flags.group || self.local_video_visible() {
            let layout_rect = Rect::from_min_size(
                pos2(rect.left() + pos.layout.x, rect.top() + pos.layout.y),
                vec2(size, size),
            );
            if self
                .control(
                    ui,
                    Control {
                        rect: layout_rect,
                        id: 0x400b,
                        icon: if self.group_layout == GroupLayout::Grid {
                            Icon::Conference
                        } else {
                            Icon::Grid
                        },
                        enabled: connected,
                        active: self.group_layout == GroupLayout::Conference,
                        style: ButtonStyle::transparent(theme::R3),
                    },
                    input,
                )
                .clicked()
            {
                self.group_layout = if self.group_layout == GroupLayout::Grid {
                    GroupLayout::Conference
                } else {
                    GroupLayout::Grid
                };
                if self.group_layout == GroupLayout::Grid {
                    self.pinned = None;
                }
                self.send(Action::Log("group layout toggle"));
            }
        }
    }

    fn draw_bar_camera_tools(&mut self, ui: &egui::Ui, rect: Rect) {
        let pos = layout::bar_button_pos(rect.width(), rect.height());
        let size = layout::tool_size(rect.width());
        let input = self.input_enabled();
        let connected = self.state.is_connected();
        let cam_rect = Rect::from_min_size(
            pos2(rect.left() + pos.camera.x, rect.top() + pos.camera.y),
            vec2(size, size),
        );
        let cam_caret = Rect::from_min_size(
            pos2(cam_rect.right() - 18.0, cam_rect.bottom() - 18.0),
            vec2(16.0, 16.0),
        );
        let cam_enabled = connected && self.state.has_video() && !self.state.local.sharing;
        if self
            .control(
                ui,
                Control {
                    rect: cam_rect,
                    id: 0x400c,
                    icon: if !cam_enabled {
                        Icon::CameraDisabled
                    } else if self.state.local.camera_on {
                        Icon::Camera
                    } else {
                        Icon::CameraOff
                    },
                    enabled: cam_enabled,
                    active: self.state.local.camera_on && cam_enabled,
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
        if self
            .control(
                ui,
                Control {
                    rect: cam_caret,
                    id: 0x400e,
                    icon: Icon::Caret,
                    enabled: connected && self.state.has_video(),
                    active: false,
                    style: ButtonStyle::transparent(theme::R0),
                },
                input,
            )
            .clicked()
        {
            self.open_device_menu(MenuKind::Camera, cam_caret);
        }
        let more_rect = Rect::from_min_size(
            pos2(rect.left() + pos.more.x, rect.top() + pos.more.y),
            vec2(32.0, 40.0),
        );
        if self
            .control(
                ui,
                Control {
                    rect: more_rect,
                    id: 0x400d,
                    icon: Icon::Caret,
                    enabled: connected,
                    active: false,
                    style: ButtonStyle::transparent(theme::R0),
                },
                input,
            )
            .clicked()
        {
            self.open_more_menu(more_rect);
        }
    }
}

impl App {
    fn set_compact(&mut self, compact: bool) {
        if compact && self.flags.fullscreen {
            self.flags.fullscreen = false;
        }
        self.flags.compact = compact;
        self.plan = None;
    }

    fn open_device_menu(&mut self, kind: MenuKind, anchor: Rect) {
        self.send(Action::ListDevices);
        self.menu = Some(Menu {
            kind,
            anchor: pos2(anchor.center().x, anchor.top()),
            rect: Rect::NOTHING,
            items: Vec::new(),
            mic_row: matches!(kind, MenuKind::Mic | MenuKind::All),
        });
        self.rebuild_menu();
    }

    fn open_share_menu(&mut self, anchor: Rect) {
        self.menu = Some(Menu {
            kind: MenuKind::Share,
            anchor: pos2(anchor.center().x, anchor.top()),
            rect: Rect::NOTHING,
            items: vec![
                MenuItem {
                    label: self.i18n.tr("chooseScreen").to_owned(),
                    selected: false,
                    header: false,
                    separator: false,
                    action: None,
                    local: Some(LocalAction::ShareMonitor),
                },
                MenuItem {
                    label: self.i18n.tr("chooseWindow").to_owned(),
                    selected: false,
                    header: false,
                    separator: false,
                    action: None,
                    local: Some(LocalAction::ShareList),
                },
            ],
            mic_row: false,
        });
    }

    fn open_more_menu(&mut self, anchor: Rect) {
        self.menu = Some(Menu {
            kind: MenuKind::More,
            anchor: pos2(anchor.center().x, anchor.top()),
            rect: Rect::NOTHING,
            items: vec![
                MenuItem {
                    label: if self.flags.fullscreen {
                        self.i18n.tr("leaveFullscreen").to_owned()
                    } else {
                        self.i18n.tr("fullscreen").to_owned()
                    },
                    selected: self.flags.fullscreen,
                    header: false,
                    separator: false,
                    action: None,
                    local: Some(LocalAction::Fullscreen),
                },
                MenuItem {
                    label: self.i18n.tr("layout").to_owned(),
                    selected: self.group_layout == GroupLayout::Conference,
                    header: false,
                    separator: false,
                    action: None,
                    local: Some(LocalAction::Layout),
                },
                MenuItem {
                    label: self.i18n.tr("devices").to_owned(),
                    selected: false,
                    header: false,
                    separator: true,
                    action: None,
                    local: Some(LocalAction::Settings),
                },
                MenuItem {
                    label: if self.state.local.sharing {
                        self.i18n.tr("stopScreen").to_owned()
                    } else {
                        self.i18n.tr("screen").to_owned()
                    },
                    selected: self.state.local.sharing,
                    header: false,
                    separator: false,
                    action: None,
                    local: Some(LocalAction::Share),
                },
                MenuItem {
                    label: self.i18n.tr("addMember").to_owned(),
                    selected: false,
                    header: false,
                    separator: false,
                    action: None,
                    local: Some(LocalAction::Invite),
                },
                MenuItem {
                    label: self.i18n.tr("compact").to_owned(),
                    selected: self.flags.compact,
                    header: false,
                    separator: true,
                    action: None,
                    local: Some(LocalAction::Compact),
                },
                MenuItem {
                    label: if self.input_flags.local_hidden {
                        self.i18n.tr("expand").to_owned()
                    } else {
                        self.i18n.tr("self").to_owned()
                    },
                    selected: self.input_flags.local_hidden,
                    header: false,
                    separator: false,
                    action: None,
                    local: Some(LocalAction::HideSelf),
                },
            ],
            mic_row: false,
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
            anchor,
            rect: Rect::NOTHING,
            items,
            mic_row: false,
        });
    }

    fn rebuild_menu(&mut self) {
        let Some(kind) = self.menu.as_ref().map(|menu| menu.kind) else {
            return;
        };
        let mut items = Vec::new();
        if matches!(kind, MenuKind::Mic | MenuKind::All) {
            items.push(header_item(self.i18n.tr("chooseMic")));
            push_devices(
                &mut items,
                &self.devices.mics,
                "mic",
                &self.devices.preferred_mic,
                &self.devices.default_mic,
                self.i18n.tr("defaultDevice"),
            );
        }
        if matches!(kind, MenuKind::Speaker | MenuKind::All) {
            if !items.is_empty() {
                items.push(separator_item());
            }
            items.push(header_item(self.i18n.tr("chooseSpeaker")));
            push_devices(
                &mut items,
                &self.devices.speakers,
                "speaker",
                &self.devices.preferred_speaker,
                &self.devices.default_speaker,
                self.i18n.tr("defaultDevice"),
            );
        }
        if matches!(kind, MenuKind::Camera | MenuKind::All)
            && (!self.state.local.sharing || self.state.flags.group)
        {
            if !items.is_empty() {
                items.push(separator_item());
            }
            items.push(header_item(self.i18n.tr("chooseCamera")));
            push_devices(
                &mut items,
                &self.devices.cameras,
                "camera",
                &self.devices.preferred_camera,
                "",
                self.i18n.tr("defaultDevice"),
            );
        }
        let has_any = items.iter().any(|item| !item.header && !item.separator);
        if !has_any && !matches!(kind, MenuKind::Share | MenuKind::More) {
            items.push(header_item(self.i18n.tr("noDevices")));
        }
        if let Some(menu) = self.menu.as_mut() {
            menu.items = items;
            menu.rect = Rect::NOTHING;
        }
    }

    fn draw_menu(&mut self, ctx: &egui::Context, ui: &egui::Ui, screen_rect: Rect) {
        let Some(menu) = self.menu.as_ref() else {
            return;
        };
        let kind = menu.kind;
        let anchor = menu.anchor;
        let mic_row = menu.mic_row;
        let width = if matches!(kind, MenuKind::Share) {
            180.0
        } else {
            220.0
        };
        let height = menu_height(menu);
        let (x, y) = match kind {
            MenuKind::Member(_) => (anchor.x, anchor.y),
            _ => (anchor.x - width / 2.0, anchor.y - height - 8.0),
        };
        let rect = Rect::from_min_size(
            layout::menu_pos(pos2(x, y), width, height, screen_rect.size()),
            vec2(width, height),
        );
        if let Some(menu) = self.menu.as_mut() {
            menu.rect = rect;
        }
        paint::shadow(ui.painter(), rect);
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(paint::radius_u8(theme::R0)),
            theme::C7,
        );
        let (clicked, cursor) = self.draw_menu_items(ui, rect);
        if let Some(index) = clicked {
            self.apply_menu_pick(ctx, index, rect);
            return;
        }
        if mic_row {
            self.draw_mic_row(ui, rect, cursor);
        }
        if ctx.input(|input| input.pointer.primary_pressed())
            && ctx
                .input(|input| input.pointer.interact_pos())
                .is_some_and(|pos| !rect.contains(pos))
        {
            self.menu = None;
        }
    }

    fn draw_menu_items(&self, ui: &egui::Ui, rect: Rect) -> (Option<usize>, f32) {
        let painter = ui.painter();
        let mut cursor = rect.top() + 6.0;
        let mut clicked = None;
        let Some(menu) = self.menu.as_ref() else {
            return (None, cursor);
        };
        for (index, item) in menu.items.iter().enumerate() {
            let row_height = menu_item_height(item);
            let row = Rect::from_min_size(
                pos2(rect.left() + theme::G0, cursor),
                vec2(rect.width() - theme::G1, row_height),
            );
            if item.separator {
                painter.line_segment(
                    [
                        pos2(row.left() + 4.0, row.center().y),
                        pos2(row.right() - 4.0, row.center().y),
                    ],
                    Stroke::new(1.0, theme::C13),
                );
            } else if item.header {
                paint::text_left(
                    &painter.with_clip_rect(row),
                    row.shrink2(vec2(8.0, 0.0)),
                    &item.label,
                    theme::t5(),
                    theme::C8,
                );
            } else {
                let response = ui.interact(row, Id::unique(0x5000 + index as u64), Sense::click());
                if response.hovered() {
                    painter.rect_filled(
                        row,
                        egui::CornerRadius::same(paint::radius_u8(theme::R0)),
                        theme::C6,
                    );
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if response.clicked() {
                    clicked = Some(index);
                }
                let mut text_rect = row;
                if item.selected {
                    self.icons.paint(
                        painter,
                        Icon::Check,
                        Rect::from_min_size(
                            pos2(row.left() + 6.0, row.center().y - 8.0),
                            vec2(16.0, 16.0),
                        ),
                        theme::C3,
                    );
                    text_rect.set_left(row.left() + 26.0);
                } else {
                    text_rect.set_left(row.left() + 10.0);
                }
                paint::text_left(
                    &painter.with_clip_rect(text_rect),
                    text_rect,
                    &item.label,
                    theme::t3(),
                    theme::DARK_TEXT,
                );
            }
            cursor += row_height;
        }
        (clicked, cursor)
    }

    fn apply_menu_pick(&mut self, ctx: &egui::Context, index: usize, rect: Rect) {
        let (action, local) = if let Some(menu) = self.menu.as_mut() {
            menu.items
                .get_mut(index)
                .map_or((None, None), |item| (item.action.take(), item.local))
        } else {
            (None, None)
        };
        if let Some(action) = action {
            self.menu = None;
            self.send_raw(action);
            return;
        }
        if let Some(local) = local {
            let anchor = self.menu.as_ref().map_or(rect.center(), |menu| menu.anchor);
            self.menu = None;
            self.handle_local(ctx, local, anchor);
            return;
        }
        self.menu = None;
    }

    fn draw_mic_row(&mut self, ui: &egui::Ui, menu: Rect, top: f32) {
        let row = Rect::from_min_size(
            pos2(menu.left() + theme::G3, top),
            vec2(menu.width() - 20.0, 92.0),
        );
        ui.painter().line_segment(
            [pos2(row.left(), row.top()), pos2(row.right(), row.top())],
            Stroke::new(1.0, theme::C13),
        );
        self.draw_mic_slider(ui, row);
        self.draw_mic_auto_toggle(ui, row);
    }

    fn draw_mic_slider(&mut self, ui: &egui::Ui, row: Rect) {
        let painter = ui.painter();
        let title = Rect::from_min_size(
            pos2(row.left() + 2.0, row.top() + 6.0),
            vec2(row.width() - 74.0, 18.0),
        );
        paint::text_left(
            painter,
            title,
            self.i18n.tr("micVolume"),
            theme::t5(),
            theme::DARK_TEXT,
        );
        let percent =
            Rect::from_min_size(pos2(row.right() - 70.0, row.top() + 6.0), vec2(68.0, 18.0));
        paint::text_right(
            painter,
            percent,
            self.texts.mic_percent(),
            theme::t4(),
            theme::DARK_TEXT_2,
        );
        let slider = Rect::from_min_size(
            pos2(row.left() + 2.0, row.top() + 31.0),
            vec2(row.width() - 4.0, 18.0),
        );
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
            if self.last_mic_sent.elapsed() >= Duration::from_millis(120) || !response.dragged() {
                self.last_mic_sent = Instant::now();
                self.send(Action::MicVolume { value });
            }
        }
        let track = Rect::from_center_size(slider.center(), vec2(slider.width(), 4.0));
        painter.rect_filled(track, egui::CornerRadius::same(2), theme::C13);
        let active = Rect::from_min_size(
            track.min,
            vec2(track.width() * f32::from(self.mic_volume) / 100.0, 4.0),
        );
        painter.rect_filled(
            active,
            egui::CornerRadius::same(2),
            if self.mic_volume > 80 {
                theme::C12
            } else {
                theme::C11
            },
        );
        painter.circle_filled(
            pos2(
                track.left() + track.width() * f32::from(self.mic_volume) / 100.0,
                track.center().y,
            ),
            7.0,
            theme::C3,
        );
        let meter = Rect::from_min_size(
            pos2(row.left() + 2.0, row.top() + 51.0),
            vec2(row.width() - 4.0, 3.0),
        );
        painter.rect_filled(meter, egui::CornerRadius::same(1), theme::C13);
        let level = f32::from(self.mic_level).min(60.0) / 60.0;
        painter.rect_filled(
            Rect::from_min_size(meter.min, vec2(meter.width() * level, 3.0)),
            egui::CornerRadius::same(1),
            if self.mic_level <= 9 {
                theme::C9
            } else {
                theme::C11
            },
        );
    }

    fn draw_mic_auto_toggle(&mut self, ui: &egui::Ui, row: Rect) {
        let painter = ui.painter();
        let auto_row = Rect::from_min_size(
            pos2(row.left() + 2.0, row.top() + 58.0),
            vec2(row.width() - 4.0, 24.0),
        );
        paint::text_left(
            painter,
            auto_row,
            self.i18n.tr("micAutoGain"),
            theme::t4(),
            theme::DARK_TEXT,
        );
        let toggle = Rect::from_min_size(
            pos2(auto_row.right() - 34.0, auto_row.center().y - 8.0),
            vec2(32.0, 16.0),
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
            egui::CornerRadius::same(8),
            if self.mic_auto { theme::C3 } else { theme::C13 },
        );
        painter.circle_filled(
            pos2(
                if self.mic_auto {
                    toggle.right() - 8.0
                } else {
                    toggle.left() + 8.0
                },
                toggle.center().y,
            ),
            6.0,
            theme::C7,
        );
    }

    fn handle_local(&mut self, ctx: &egui::Context, action: LocalAction, anchor: Pos2) {
        match action {
            LocalAction::Fullscreen => {
                if self.state.has_video() && !self.flags.compact {
                    self.flags.fullscreen = !self.flags.fullscreen;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.flags.fullscreen));
                }
            }
            LocalAction::Layout => {
                if self.state.flags.group {
                    self.group_layout = if self.group_layout == GroupLayout::Grid {
                        GroupLayout::Conference
                    } else {
                        GroupLayout::Grid
                    };
                    if self.group_layout == GroupLayout::Grid {
                        self.pinned = None;
                    }
                    self.send(Action::Log("group layout menu"));
                }
            }
            LocalAction::Settings => self.open_settings(),
            LocalAction::Compact => self.set_compact(!self.flags.compact),
            LocalAction::HideSelf => self.input_flags.local_hidden = !self.input_flags.local_hidden,
            LocalAction::Share => {
                if self.state.local.sharing {
                    self.send(Action::ScreenStop);
                } else {
                    self.open_share_menu(Rect::from_center_size(anchor, vec2(1.0, 1.0)));
                }
            }
            LocalAction::ShareMonitor => {
                let request = self.next_request;
                self.next_request = self.next_request.wrapping_add(1).max(1);
                self.screen_request = Some(request);
                self.send(Action::ScreenStartMonitor { request });
            }
            LocalAction::ShareList => self.send(Action::ListScreenSources),
            LocalAction::Invite => self.send(Action::InviteMembers),
        }
    }

    fn open_settings(&mut self) {
        if let Err(error) = self.icons.load(
            &self.assets,
            &self.ctx,
            crate::gui::assets::IconTextures::all(),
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

    fn open_share_dialog(&mut self) {
        self.menu = None;
        self.dialog = Some(Dialog::Share(ShareDraft {
            sources: std::mem::take(&mut self.screen_sources),
            selected: None,
            audio: false,
            page: 0,
            action: None,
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
            Dialog::Share(_) => self.draw_share(ctx, ui, screen_rect),
        }
    }

    fn draw_settings(&mut self, _ctx: &egui::Context, ui: &egui::Ui, screen: Rect) {
        let size = vec2(460.0, 680.0);
        let rect = Rect::from_min_size(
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
                Icon::Caret,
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

    fn draw_share(&mut self, _ctx: &egui::Context, ui: &egui::Ui, screen: Rect) {
        let rect = share_dialog_rect(screen);
        self.draw_share_header(ui, rect);
        self.draw_share_list(ui, rect);
        self.draw_share_footer(ui, rect);
    }

    fn draw_share_header(&mut self, ui: &egui::Ui, rect: Rect) {
        let painter = ui.painter();
        paint::shadow(painter, rect);
        painter.rect_filled(
            rect,
            egui::CornerRadius::same(paint::radius_u8(theme::R1)),
            theme::C7,
        );
        let title = Rect::from_min_size(rect.min, vec2(rect.width(), 56.0));
        paint::text_center(
            painter,
            title,
            self.i18n.tr("screen"),
            theme::t2(),
            theme::DARK_TEXT_2,
        );
        painter.line_segment(
            [
                pos2(rect.left(), rect.top() + 56.0),
                pos2(rect.right(), rect.top() + 56.0),
            ],
            Stroke::new(1.0, theme::C13),
        );
        let close = Rect::from_min_size(
            pos2(rect.right() - 40.0, rect.top() + 16.0),
            vec2(24.0, 24.0),
        );
        self.icons
            .paint(painter, Icon::Close, close.shrink(4.0), theme::DARK_TEXT_2);
        if ui
            .interact(close, Id::unique(0x7601u64), Sense::click())
            .clicked()
        {
            self.dialog = None;
            self.plan = None;
        }
    }

    fn draw_share_list(&mut self, ui: &egui::Ui, rect: Rect) {
        let Some(Dialog::Share(draft)) = self.dialog.as_mut() else {
            return;
        };
        if draft.sources.is_empty() {
            let empty = Rect::from_min_size(
                pos2(rect.left() + 16.0, rect.top() + 72.0),
                vec2(438.0, 360.0),
            );
            paint::text_center(
                ui.painter(),
                empty,
                self.i18n.tr("noWindows"),
                theme::t3(),
                theme::C8,
            );
        }
        let page_start = draft.page * 6;
        for index in 0..draft.sources.len().saturating_sub(page_start).min(6) {
            let source_index = page_start + index;
            let item = Rect::from_min_size(
                pos2(
                    rect.left() + 16.0 + theme::f32_of(index % 2) * 220.0,
                    rect.top() + 72.0 + theme::f32_of(index / 2) * 130.0,
                ),
                vec2(210.0, 124.0),
            );
            let selected = draft.selected == Some(source_index);
            ui.painter().rect_filled(
                item,
                egui::CornerRadius::same(paint::radius_u8(theme::R1)),
                theme::C7,
            );
            ui.painter().rect_stroke(
                item,
                egui::CornerRadius::same(paint::radius_u8(theme::R1)),
                Stroke::new(
                    if selected { 2.0 } else { 1.0 },
                    if selected { theme::C5 } else { theme::C13 },
                ),
                StrokeKind::Inside,
            );
            let preview = Rect::from_min_size(
                pos2(item.left() + 10.0, item.top() + 10.0),
                vec2(190.0, 90.0),
            );
            ui.painter().rect_filled(
                preview,
                egui::CornerRadius::same(paint::radius_u8(theme::R0)),
                theme::C2,
            );
            self.icons
                .paint(ui.painter(), Icon::Window, preview.shrink(28.0), theme::C8);
            let label = Rect::from_min_size(
                pos2(item.left() + 10.0, item.top() + 100.0),
                vec2(190.0, 20.0),
            );
            paint::text_left(
                &ui.painter().with_clip_rect(label),
                label,
                &draft.sources[source_index].label,
                theme::t4(),
                theme::DARK_TEXT,
            );
            if ui
                .interact(item, Id::unique(0x7700u64 + index as u64), Sense::click())
                .clicked()
            {
                draft.selected = Some(source_index);
                let request = self.next_request;
                self.next_request = self.next_request.wrapping_add(1).max(1);
                draft.action = Some(session::screen_window_action(
                    &draft.sources[source_index].id,
                    request,
                ));
            }
        }
        self.draw_share_pager(ui, rect);
    }

    fn draw_share_pager(&mut self, ui: &egui::Ui, rect: Rect) {
        let Some(Dialog::Share(draft)) = self.dialog.as_mut() else {
            return;
        };
        let prev = Rect::from_min_size(
            pos2(rect.left() + theme::G4, rect.top() + 440.0),
            vec2(32.0, 32.0),
        );
        let next = Rect::from_min_size(
            pos2(rect.left() + theme::G4 + 40.0, rect.top() + 440.0),
            vec2(32.0, 32.0),
        );
        ui.painter()
            .rect_filled(prev, egui::CornerRadius::same(16), theme::C14);
        ui.painter()
            .rect_filled(next, egui::CornerRadius::same(16), theme::C14);
        self.icons
            .paint(ui.painter(), Icon::Caret, prev.shrink(10.0), theme::C8);
        self.icons
            .paint(ui.painter(), Icon::Caret, next.shrink(10.0), theme::C8);
        if ui
            .interact(prev, Id::unique(0x7801u64), Sense::click())
            .clicked()
            && draft.page > 0
        {
            draft.page -= 1;
        }
        if ui
            .interact(next, Id::unique(0x7802u64), Sense::click())
            .clicked()
            && (draft.page + 1) * 6 < draft.sources.len()
        {
            draft.page += 1;
        }
    }

    fn draw_share_footer(&mut self, ui: &egui::Ui, rect: Rect) {
        let Some(Dialog::Share(draft)) = self.dialog.as_mut() else {
            return;
        };
        let check = Rect::from_min_size(
            pos2(rect.left() + 16.0, rect.top() + 492.0),
            vec2(16.0, 16.0),
        );
        ui.painter().rect_stroke(
            check,
            egui::CornerRadius::same(paint::radius_u8(theme::R0)),
            Stroke::new(1.0, theme::C5),
            StrokeKind::Inside,
        );
        if draft.audio {
            ui.painter()
                .rect_filled(check.shrink(3.0), egui::CornerRadius::same(2), theme::C3);
        }
        if ui
            .interact(check.expand(6.0), Id::unique(0x7803u64), Sense::click())
            .clicked()
        {
            draft.audio = !draft.audio;
        }
        let cancel = Rect::from_min_size(
            pos2(rect.left() + 226.0, rect.top() + 500.0),
            vec2(96.0, 36.0),
        );
        let share = Rect::from_min_size(
            pos2(rect.left() + 334.0, rect.top() + 500.0),
            vec2(120.0, 36.0),
        );
        if paint::text_button(
            ui,
            cancel,
            0x7804,
            self.i18n.tr("close"),
            paint::TextButtonStyle {
                font: theme::t6(),
                background: theme::C14,
                text_color: theme::DARK_TEXT,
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
            share,
            0x7805,
            self.i18n.tr("screen"),
            paint::TextButtonStyle {
                font: theme::t6(),
                background: theme::C3,
                text_color: theme::C7,
            },
            draft.action.is_some(),
            true,
        )
        .clicked()
        {
            let action = draft.action.take();
            self.dialog = None;
            self.plan = None;
            if let Some(action) = action {
                self.send_raw(action);
            }
        }
    }

    fn draw_toasts(&self, ui: &egui::Ui, screen: Rect) {
        let mut y = screen.bottom() - 96.0;
        if !self.screen_notice.text.is_empty() {
            let width = 360.0_f32.min(screen.width() - 32.0);
            let rect =
                Rect::from_min_size(pos2(screen.center().x - width / 2.0, y), vec2(width, 44.0));
            ui.painter().rect_filled(
                rect,
                egui::CornerRadius::same(paint::radius_u8(theme::R0)),
                theme::C16,
            );
            paint::text_center(
                ui.painter(),
                rect,
                &self.screen_notice.text,
                theme::t3(),
                theme::C7,
            );
            y -= 52.0;
        }
        if !self.toast.text.is_empty() {
            let width = 360.0_f32.min(screen.width() - 32.0);
            let rect =
                Rect::from_min_size(pos2(screen.center().x - width / 2.0, y), vec2(width, 44.0));
            ui.painter().rect_filled(
                rect,
                egui::CornerRadius::same(paint::radius_u8(theme::R0)),
                theme::C16,
            );
            paint::text_center(ui.painter(), rect, &self.toast.text, theme::t3(), theme::C7);
        }
        if !self.texts.network.is_empty() {
            let width = 280.0_f32.min(screen.width() - 32.0);
            let rect = Rect::from_min_size(
                pos2(screen.center().x - width / 2.0, screen.top() + 8.0),
                vec2(width, 32.0),
            );
            ui.painter().rect_filled(
                rect,
                egui::CornerRadius::same(paint::radius_u8(theme::R0)),
                theme::C21,
            );
            paint::text_center(
                ui.painter(),
                rect,
                &self.texts.network,
                theme::t4(),
                theme::C9,
            );
        }
    }
}

fn menu_height(menu: &Menu) -> f32 {
    12.0 + menu.items.iter().map(menu_item_height).sum::<f32>()
        + if menu.mic_row { 92.0 } else { 0.0 }
}

fn menu_item_height(item: &MenuItem) -> f32 {
    if item.separator {
        9.0
    } else if item.header {
        24.0
    } else {
        30.0
    }
}

fn header_item(label: &str) -> MenuItem {
    MenuItem {
        label: label.to_owned(),
        selected: false,
        header: true,
        separator: false,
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
) {
    if devices.is_empty() {
        items.push(header_item("\u{2014}"));
        return;
    }
    for device in devices {
        items.push(MenuItem {
            label: if device.label.is_empty() {
                device.id.clone()
            } else {
                device.label.clone()
            },
            selected: !preferred.is_empty() && preferred == device.id,
            header: false,
            separator: false,
            action: Some(session::device_action(kind, &device.id, &device.label)),
            local: None,
        });
    }
    if kind != "camera" {
        items.push(MenuItem {
            label: default_label.to_owned(),
            selected: preferred.is_empty() || preferred == default_id && default_id.is_empty(),
            header: false,
            separator: false,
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

fn note_pill_width(text: &str) -> f32 {
    20.0 + theme::f32_of(text.chars().count()) * 7.2
}

fn share_dialog_rect(screen: Rect) -> Rect {
    let size = vec2(470.0, 560.0);
    Rect::from_min_size(
        pos2(
            screen.left() + (screen.width() - size.x) / 2.0,
            screen.top() + (screen.height() - size.y) / 2.0,
        ),
        size,
    )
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
