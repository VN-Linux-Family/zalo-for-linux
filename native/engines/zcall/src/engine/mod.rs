//! Zalo call-v2 signaling state machine.
//!
//! The patched Zalo main process owns the two call-v2 Unix sockets; this module
//! owns protocol state and media lifecycle. Host communication is injected
//! through `UiTransport`.

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::OpenOptions;
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::camera::{CameraCapture, CameraStats, EncodedCameraFrame};
use crate::media::{GroupMediaEvent, MediaKind, MediaRole, MediaSessionParams, ZrtcMediaBackend};
use crate::screen::{EncodedScreenFrame, ScreenCapture};
use crate::ui::{UiAction, UiTransport};

const CALL_SETUP_TIMEOUT: Duration = Duration::from_secs(15);
const RING_TIMEOUT: Duration = Duration::from_secs(45);
const GROUP_MEDIA_IDLE_MS: u64 = 10_000;
const GROUP_PING_MAX_MISSES: u8 = 3;
const SCREEN_FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(10);
const GROUP_SHARE_ALLOCATION_TIMEOUT: Duration = Duration::from_secs(10);
const CODEC: &str =
    "[{\"dynamicFptime\":0,\"frmPtime\":20,\"name\":\"opus/16000/1\",\"payload\":112}]\n";
const EMPTY_CODEC: &str = "[]\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroupPingDecision {
    Wait,
    Miss,
    End,
}

fn group_ping_missed(
    misses: u8,
    pending_since: Option<Instant>,
    interval: Duration,
    now: Instant,
    media_idle_ms: u64,
) -> GroupPingDecision {
    let Some(pending_since) = pending_since else {
        return GroupPingDecision::Wait;
    };
    if now.saturating_duration_since(pending_since) < interval * 2 {
        return GroupPingDecision::Wait;
    }
    if misses.saturating_add(1) >= GROUP_PING_MAX_MISSES && media_idle_ms >= GROUP_MEDIA_IDLE_MS {
        GroupPingDecision::End
    } else {
        GroupPingDecision::Miss
    }
}

fn screen_watchdog_expired(ready_since: Option<Instant>, first_frame: bool, now: Instant) -> bool {
    !first_frame
        && ready_since
            .is_some_and(|since| now.saturating_duration_since(since) >= SCREEN_FIRST_FRAME_TIMEOUT)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallPhase {
    Idle,
    Outgoing,
    Ringing,
    Incoming,
    Connecting,
    InCall,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CallRole {
    Caller,
    Callee,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroupRole {
    Caller,
    Callee,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroupPhase {
    Calling,
    Incoming,
    Connecting,
    Connected,
    Leaving,
    Failed,
    Ended,
}

#[derive(Debug, Clone)]
struct GroupMember {
    name: String,
    avatar: String,
    state: String,
    muted: bool,
    cam_off: bool,
}

#[derive(Default)]
struct GroupAudioFlags {
    muted: bool,
    speaker_off: bool,
}

#[derive(Default)]
struct GroupCameraFlags {
    on: bool,
    was_on: bool,
}

#[derive(Default)]
struct GroupCallFlags {
    answered: bool,
    sharing_screen: bool,
    share_signal_pending: bool,
}

#[derive(Debug, Default)]
struct CallAudioFlags {
    muted: bool,
    speaker_off: bool,
}

#[derive(Debug, Default)]
struct CallCameraFlags {
    on: bool,
    was_on: bool,
    sharing_screen: bool,
}

#[derive(Debug, Default)]
struct PeerMediaFlags {
    muted: bool,
    camera_off: bool,
    sharing: bool,
}

#[derive(Default)]
struct EngineOptions {
    send_udp: bool,
    group_enabled: bool,
}

#[derive(Default)]
struct ScreenLifecycle {
    restart_pending: bool,
    stop_ack_pending: bool,
    first_frame_reported: bool,
    ready_since: Option<Instant>,
}

struct GroupCall {
    role: GroupRole,
    phase: GroupPhase,
    call_id: u32,
    host_call: u32,
    group_id: u32,
    group_id_str: String,
    local_uid: u32,
    call_type: u8,
    sess_id: String,
    servers: Vec<Value>,
    config: Value,
    title: String,
    avatar: String,
    max_users: u32,
    invited: Vec<String>,
    members: HashMap<String, GroupMember>,
    invite_by_uid: HashMap<u32, GroupMember>,
    member_id_aliases: HashMap<String, String>,
    pending_member_ids: VecDeque<String>,
    pending_sfu_uids: VecDeque<u32>,
    observed_sfu_uids: HashSet<u32>,
    deadline: Option<Instant>,
    started_at: Option<Instant>,
    next_ping_at: Option<Instant>,
    ping_pending_since: Option<Instant>,
    ping_misses: u8,
    camera_state_reassert_at: Option<Instant>,
    ping_interval: Duration,
    audio: GroupAudioFlags,
    camera: GroupCameraFlags,
    flags: GroupCallFlags,
    share_screen_id: u32,
    share_owner: u32,
    share_name: String,
    share_avatar: String,
    share_last_frame_at: Option<Instant>,
    /// When the local share was announced (12044 status 1) and the room has
    /// not yet answered with a share UID.
    share_requested_at: Option<Instant>,
    disconnected_since: HashMap<String, Instant>,
}

impl GroupCall {
    fn connected(&self) -> bool {
        self.phase == GroupPhase::Connected
    }

    /// The SFU host is the member whose user id the server put in hostCall.
    fn is_host(&self) -> bool {
        self.local_uid != 0 && self.local_uid == self.host_call
    }

    /// Group ids are decimal strings in Zalo and can exceed u32. Keep the
    /// original text for every room API; `group_id` is only for local tests
    /// and comparisons.
    fn id_text(&self) -> String {
        if self.group_id_str.is_empty() {
            self.group_id.to_string()
        } else {
            self.group_id_str.clone()
        }
    }
}

#[derive(Debug)]
struct Call {
    role: CallRole,
    phase: CallPhase,
    id: u32,
    peer_id: String,
    peer_uid: u32,
    local_uid: u32,
    peer_name: String,
    avatar: String,
    kind: u8,
    session_id: String,
    server: Option<Value>,
    servers: Vec<Value>,
    p2p_candidates: Vec<SocketAddr>,
    media_config: Value,
    deadline: Option<Instant>,
    started_at: Option<Instant>,
    audio: CallAudioFlags,
    camera: CallCameraFlags,
    camera_state_reassert_at: Option<Instant>,
    peer_media: PeerMediaFlags,
}

pub struct EngineCore {
    phase: CallPhase,
    options: EngineOptions,
    local: Value,
    config: crate::config::CallConfig,
    call: Option<Call>,
    group: Option<GroupCall>,
    media: Option<ZrtcMediaBackend>,
    camera: Option<CameraCapture>,
    camera_start_rx: Option<Receiver<(u64, Result<CameraCapture, String>)>>,
    camera_start_generation: Arc<AtomicU64>,
    observed_camera_backend: Option<crate::devices::CameraBackend>,
    observed_audio_backend: Option<crate::devices::AudioBackend>,
    screen: Option<ScreenCapture>,
    screen_lifecycle: ScreenLifecycle,
    screen_restart_source: Option<String>,
    screen_request_id: Option<String>,
    screen_restart_request_id: Option<String>,
    ui: Option<Box<dyn UiTransport>>,
    outgoing_frames: Vec<Value>,
    last_ended_call: Option<u32>,
    group_notice_until: Option<Instant>,
    flags: EngineFlags,
    camera_tx_frames: u64,
    camera_ui_frames: u64,
    camera_rtp_packets: u64,
    camera_stats_at: Instant,
    camera_stats_base: CameraStats,
    camera_last_error: Option<String>,
    camera_restart_after: Option<Instant>,
    last_camera_keyframe_request: Option<Instant>,
    last_screen_keyframe_request: Option<Instant>,
    last_group_camera_keyframe: Option<Instant>,
    pending_group_share_frame: Option<EncodedScreenFrame>,
    audio_faults: AudioFaults,
    device_inventory_signature: String,
    next_device_poll: Option<Instant>,
    last_state_summary: Option<Instant>,
}

#[derive(Default)]
struct AudioFaults {
    mic: bool,
    speaker: bool,
}

#[derive(Debug, Default)]
struct CameraRecoveryFlags {
    send_fail_logged: bool,
    error_reported: bool,
}

#[derive(Debug)]
struct EngineFlags {
    exit_requested: bool,
    preview_camera_out: bool,
    camera: CameraRecoveryFlags,
}

impl Default for EngineFlags {
    fn default() -> Self {
        Self {
            exit_requested: false,
            preview_camera_out: true,
            camera: CameraRecoveryFlags::default(),
        }
    }
}

fn build_outgoing_group(data: &Value) -> (GroupCall, u32, String, String, u32, Vec<String>) {
    let info = data.get("groupInfo").unwrap_or(&Value::Null);
    let partners = data
        .get("partner")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let invited = partners
        .iter()
        .map(|partner| value_string(partner.get("id")))
        .filter(|id| !id.is_empty())
        .collect::<Vec<_>>();
    let mut members = HashMap::new();
    for (index, partner) in partners.iter().enumerate() {
        let key = value_string(partner.get("id"));
        let key = if key.is_empty() {
            (index + 1).to_string()
        } else {
            key
        };
        members.insert(
            key,
            GroupMember {
                name: string_at(partner, "name").unwrap_or_default(),
                avatar: string_at(partner, "avatar").unwrap_or_default(),
                state: "calling".into(),
                muted: false,
                cam_off: true,
            },
        );
    }
    let title = string_at(info, "name")
        .or_else(|| string_at(info, "groupName"))
        .unwrap_or_else(|| "Cuộc gọi nhóm".to_string());
    let avatar = string_at(info, "avatar").unwrap_or_default();
    let group_id = value_string(info.get("id"));
    let call_type = u8::from(number_at(data, "type") == Some(6));
    let max_users = number_at(info, "maxUsers").filter(|n| *n > 0).unwrap_or(8) as u32;
    let call_id = new_call_id();
    let group = GroupCall {
        role: GroupRole::Caller,
        phase: GroupPhase::Calling,
        call_id,
        host_call: 0,
        group_id: 0,
        group_id_str: group_id.clone(),
        local_uid: 0,
        call_type,
        sess_id: String::new(),
        servers: Vec::new(),
        config: json!({}),
        title: title.clone(),
        avatar: avatar.clone(),
        max_users,
        invited: invited.clone(),
        members,
        invite_by_uid: HashMap::new(),
        member_id_aliases: HashMap::new(),
        pending_member_ids: VecDeque::new(),
        pending_sfu_uids: VecDeque::new(),
        observed_sfu_uids: HashSet::new(),
        deadline: Some(Instant::now() + Duration::from_secs(60)),
        started_at: None,
        next_ping_at: None,
        ping_pending_since: None,
        ping_misses: 0,
        camera_state_reassert_at: None,
        ping_interval: Duration::from_secs(10),
        audio: GroupAudioFlags::default(),
        camera: GroupCameraFlags {
            // Host requested a video group call (type 6) or an audio group
            // call (type 5). Keep the camera off for the audio form and let
            // the user turn it on from the room controls.
            on: call_type == 1,
            ..GroupCameraFlags::default()
        },
        flags: GroupCallFlags::default(),
        share_screen_id: 0,
        share_owner: 0,
        share_name: String::new(),
        share_avatar: String::new(),
        share_last_frame_at: None,
        share_requested_at: None,
        disconnected_since: HashMap::new(),
    };
    (group, call_id, group_id, title, max_users, invited)
}

struct GroupRequestAnswer {
    host_call: u32,
    call_id: u32,
    group_id: u32,
    group_id_str: String,
    ping_interval: Duration,
    sess_id: String,
    servers: Vec<Value>,
    config: Value,
    to_id: Value,
    noise: Value,
}

struct AcceptedGroupAnswer {
    call_id: u32,
    host_call: u32,
    call_type: u8,
    title: String,
    avatar: String,
    max_users: u32,
    invited: Vec<String>,
    group_id_str: String,
    sess_id: String,
    server: Value,
}

fn parse_group_request_answer(data: &Value) -> Result<GroupRequestAnswer, String> {
    let mut response = parse_json_value(data.get("data"));
    merge_object(&mut response, &parse_json_value(data.get("params")));
    let setting = parse_json_value(response.get("callSetting"));
    let status = number_at(&response, "status")
        .or_else(|| number_at(data, "status"))
        .unwrap_or(0);
    let host_call = number_at(data, "hostCall")
        .or_else(|| number_at(&response, "hostCall"))
        .unwrap_or(0)
        .max(0) as u32;
    let call_id = number_at(&response, "callId")
        .or_else(|| number_at(data, "callId"))
        .unwrap_or(0)
        .max(0) as u32;
    let group_id = number_at(&response, "groupId").unwrap_or(0).max(0) as u32;
    let group_id_str = value_string(response.get("groupId")).trim().to_owned();
    let group_id_str = if group_id_str.is_empty() || group_id_str == "0" {
        let from_data = value_string(data.get("groupId")).trim().to_owned();
        if from_data == "0" {
            String::new()
        } else {
            from_data
        }
    } else {
        group_id_str
    };
    let interval = number_at(&response, "interval").unwrap_or(10_000).max(1) as u64;
    let ping_interval = if interval < 1000 {
        Duration::from_millis(interval * 1000)
    } else {
        Duration::from_millis(interval)
    };
    let sess_id = string_at(&setting, "session")
        .or_else(|| string_at(&response, "session"))
        .unwrap_or_default();
    let servers = setting
        .get("servers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let config = parse_json_value(setting.get("zrtcConfig"));
    let group_key = config
        .get("srtpKey")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let key_fp = crate::crypto::srtp::sha1(&[group_key.as_bytes()]);
    let key_fp = hex::encode(&key_fp[..6]);
    let config_fields = config.as_object().map_or_else(
        || "not-object".into(),
        |object| {
            let mut fields = object.keys().cloned().collect::<Vec<_>>();
            fields.sort_unstable();
            fields.join(",")
        },
    );
    EngineCore::log(&format!(
        "group-config-boundary status={status} config_kind={} config_fields={} key_type={} key_bytes={} key_fp={key_fp}",
        if setting.get("zrtcConfig").is_some_and(Value::is_string) {
            "json-string"
        } else if setting.get("zrtcConfig").is_some_and(Value::is_object) {
            "object"
        } else {
            "missing-or-other"
        },
        config_fields,
        config.get("srtpKey").map_or("missing", |value| match value {
            Value::String(_) => "string",
            Value::Null => "null",
            Value::Bool(_) => "bool",
            Value::Number(_) => "number",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        }),
        group_key.len()
    ));

    if status != 0 || host_call == 0 || sess_id.is_empty() || servers.is_empty() {
        return Err(string_at(&response, "msg").unwrap_or_else(|| {
            format!("group call request refused or incomplete (status={status})")
        }));
    }
    Ok(GroupRequestAnswer {
        host_call,
        call_id,
        group_id,
        group_id_str,
        ping_interval,
        sess_id,
        servers,
        config,
        to_id: parse_json_any_value(response.get("toId")),
        noise: parse_json_any_value(response.get("noise")),
    })
}

struct GroupControlActor {
    user_tag: String,
    from_tag: String,
    invited_zalo_id: Option<String>,
    explicit_sfu_uid: Option<u32>,
    who_key: String,
    who_uid: u32,
    who_is_zero: bool,
    who_is_local: bool,
}

fn resolve_group_control_actor(group: &GroupCall, data: &Value) -> GroupControlActor {
    let user_id = value_string(data.get("userId"));
    let from_id = value_string(data.get("fromId"));
    let user_tag = EngineCore::group_debug_field(group, &user_id);
    let from_tag = EngineCore::group_debug_field(group, &from_id);
    let is_known_member_id = |candidate: &str| {
        !candidate.is_empty()
            && (group.invited.iter().any(|id| id == candidate)
                || group.members.contains_key(candidate)
                || group.member_id_aliases.contains_key(candidate))
    };
    let invited_zalo_id = if group.invited.iter().any(|id| id == &from_id) {
        Some(from_id.clone())
    } else if group.invited.iter().any(|id| id == &user_id) {
        Some(user_id.clone())
    } else {
        None
    };
    let explicit_sfu_uid = if invited_zalo_id.is_some() {
        [user_id.as_str(), from_id.as_str()]
            .into_iter()
            .filter(|candidate| !group.invited.iter().any(|id| id == candidate))
            .find_map(|candidate| candidate.parse::<u32>().ok())
            .filter(|uid| *uid != 0 && *uid != group.local_uid && *uid != group.share_screen_id)
    } else {
        None
    };
    let who_raw = invited_zalo_id
        .clone()
        .or_else(|| {
            if is_known_member_id(&user_id) {
                Some(user_id.clone())
            } else if is_known_member_id(&from_id) {
                Some(from_id.clone())
            } else if !user_id.is_empty() && user_id != "0" {
                Some(user_id.clone())
            } else if !from_id.is_empty() {
                Some(from_id.clone())
            } else {
                None
            }
        })
        .unwrap_or_default();
    let who_uid = who_raw.parse::<u32>().unwrap_or(0);
    let who_is_zero = who_raw.is_empty() || who_raw == "0";
    let who_is_local = who_uid != 0 && who_uid == group.local_uid;
    let raw_who_key = if who_uid != 0 {
        who_uid.to_string()
    } else {
        who_raw
    };
    let who_key = group
        .member_id_aliases
        .get(&raw_who_key)
        .cloned()
        .unwrap_or(raw_who_key);
    GroupControlActor {
        user_tag,
        from_tag,
        invited_zalo_id,
        explicit_sfu_uid,
        who_key,
        who_uid,
        who_is_zero,
        who_is_local,
    }
}

impl EngineCore {
    #[must_use]
    pub fn new(send_udp: bool, group_enabled: bool, ui: Option<Box<dyn UiTransport>>) -> Self {
        let media = match ZrtcMediaBackend::new() {
            Ok(value) => {
                let prefs = crate::devices::load_prefs();
                if !prefs.mic.is_empty() {
                    value.set_device("mic", &prefs.mic);
                }
                if !prefs.speaker.is_empty() {
                    value.set_device("speaker", &prefs.speaker);
                }
                crate::zcall_log!(
                    "[zcall-engine] media backend ready: mic={:?}, speaker={:?}, camera={:?}, camera_backend={:?}, audio_backend={:?}",
                    prefs.mic,
                    prefs.speaker,
                    prefs
                        .camera
                        .as_ref()
                        .map_or_else(|| "none".to_string(), |camera| camera.id.clone()),
                    prefs.camera_backend,
                    prefs.audio_backend
                );
                Some(value)
            }
            Err(err) => {
                crate::zcall_log!("[zcall-engine] media socket unavailable: {err}");
                None
            }
        };
        crate::zcall_log!(
            "[zcall-engine] engine created: send_udp={}, group_enabled={}, ui_present={}, media_present={}",
            send_udp,
            group_enabled,
            ui.is_some(),
            media.is_some()
        );
        Self {
            phase: CallPhase::Idle,
            options: EngineOptions {
                send_udp,
                group_enabled,
            },
            local: json!({}),
            config: crate::config::CallConfig::empty(),
            call: None,
            group: None,
            media,
            camera: None,
            camera_start_rx: None,
            camera_start_generation: Arc::new(AtomicU64::new(0)),
            observed_camera_backend: None,
            observed_audio_backend: None,
            screen: None,
            screen_lifecycle: ScreenLifecycle::default(),
            screen_restart_source: None,
            screen_request_id: None,
            screen_restart_request_id: None,
            ui,
            outgoing_frames: Vec::new(),
            last_ended_call: None,
            group_notice_until: None,
            flags: EngineFlags::default(),
            camera_tx_frames: 0,
            camera_ui_frames: 0,
            camera_rtp_packets: 0,
            camera_stats_at: Instant::now(),
            camera_stats_base: CameraStats::default(),
            camera_last_error: None,
            camera_restart_after: None,
            last_camera_keyframe_request: None,
            last_screen_keyframe_request: None,
            last_group_camera_keyframe: None,
            pending_group_share_frame: None,
            audio_faults: AudioFaults::default(),
            device_inventory_signature: String::new(),
            next_device_poll: None,
            last_state_summary: None,
        }
    }

    #[must_use]
    pub const fn exit_requested(&self) -> bool {
        self.flags.exit_requested
    }

    pub fn start(&mut self) {
        self.emit(json!({"type":"update","command":"native-ready","data":{}}));
        Self::log(&format!(
            "engine ready: send_udp={}, group_enabled={}, ui_present={}, media_present={}, preview_camera={}",
            self.options.send_udp,
            self.options.group_enabled,
            self.ui.is_some(),
            self.media.is_some(),
            self.flags.preview_camera_out
        ));
    }

    pub fn poll_outgoing_frames(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.outgoing_frames)
    }

    pub fn poll_ui_actions(&mut self) {
        let mut actions = Vec::new();
        if let Some(ui) = self.ui.as_ref() {
            while let Some(action) = ui.try_recv_action() {
                actions.push(action);
            }
        }
        for action in actions {
            Self::log(&format!(
                "UI action received: action={}, on={:?}, request_id_present={}, source_present={}, call_phase={:?}, call_type={:?}, group_phase={:?}, screen_worker_present={}, screen_worker_stopping={}, screen_worker_finished={}, restart_pending={}",
                action.action,
                action.on,
                action.request_id.is_some(),
                action.source.is_some(),
                self.call.as_ref().map(|call| call.phase),
                self.call.as_ref().map(|call| call.kind),
                self.group.as_ref().map(|group| group.phase),
                self.screen.is_some(),
                self.screen.as_ref().is_some_and(ScreenCapture::is_stopping),
                self.screen.as_ref().is_some_and(ScreenCapture::is_finished),
                self.screen_lifecycle.restart_pending
            ));
            self.on_ui_action(&action);
        }
        self.tick();
    }

    pub fn tick(&mut self) {
        if self.tick_media_health(Instant::now()) {
            return;
        }
        self.tick_screen_status();
        self.tick_screen_completion();
        self.tick_media_controls();
        self.tick_screen_frames();
        self.tick_screen_watchdog();
        self.tick_camera_start();
        self.tick_camera_frames();
        self.tick_camera_stats();
        self.tick_remote_video_frames();
        self.tick_device_inventory(Instant::now());
        self.tick_deadlines();
        self.tick_group_disconnects();
        self.tick_group_share_timeout();
        self.tick_state_summary();
    }

    fn tick_state_summary(&mut self) {
        if self.call.is_none() && self.group.is_none() {
            return;
        }
        if self
            .last_state_summary
            .is_some_and(|last| last.elapsed() < Duration::from_secs(5))
        {
            return;
        }
        self.last_state_summary = Some(Instant::now());
        let (mic, speaker) = self
            .media
            .as_ref()
            .map_or((None, None), ZrtcMediaBackend::selected_devices);
        Self::log(&format!(
            "state summary: call={:?}, call_phase={:?}, call_type={:?}, peer_cam_off={:?}, peer_muted={:?}, camera_on={:?}, camera_sharing={:?}, camera_backend={:?}, mic={mic:?}, mic_muted={:?}, speaker={speaker:?}, speaker_off={:?}, screen_running={}, screen_stopping={}, group={:?}, group_phase={:?}, group_members={}, group_host={:?}, group_camera={:?}, group_muted={:?}, group_sharing={:?}, media_running={}",
            self.call.as_ref().map(|call| call.id),
            self.call.as_ref().map(|call| call.phase),
            self.call.as_ref().map(|call| call.kind),
            self.call.as_ref().map(|call| call.peer_media.camera_off),
            self.call.as_ref().map(|call| call.peer_media.muted),
            self.call.as_ref().map(|call| call.camera.on),
            self.call.as_ref().map(|call| call.camera.sharing_screen),
            self.camera.as_ref().map(CameraCapture::backend_name),
            self.call.as_ref().map(|call| call.audio.muted),
            self.call.as_ref().map(|call| call.audio.speaker_off),
            self.screen.is_some(),
            self.screen.as_ref().is_some_and(ScreenCapture::is_stopping),
            self.group.as_ref().map(|group| group.call_id),
            self.group.as_ref().map(|group| group.phase),
            self.group.as_ref().map_or(0, |group| group.members.len()),
            self.group.as_ref().map(GroupCall::is_host),
            self.group.as_ref().map(|group| group.camera.on),
            self.group.as_ref().map(|group| group.audio.muted),
            self.group.as_ref().map(|group| group.flags.sharing_screen),
            self.media.as_ref().is_some_and(ZrtcMediaBackend::is_running)
        ));
    }

    /// Zalo's native helper tells the host when the OS device inventory
    /// changes, so the host refreshes its settings and the call menu. Poll at
    /// a low rate; the media workers recover the live streams themselves.
    fn tick_device_inventory(&mut self, now: Instant) {
        if self.local.get("id").is_none() {
            return;
        }
        if self.next_device_poll.is_some_and(|deadline| now < deadline) {
            return;
        }
        self.next_device_poll = Some(now + Duration::from_secs(5));
        let devices = crate::devices::zalo_device_list();
        let signature = serde_json::to_string(&devices).unwrap_or_default();
        if signature.is_empty() || signature == self.device_inventory_signature {
            return;
        }
        let had_inventory = [
            "otherAudInputDevice",
            "otherAudOutputDevice",
            "otherVidDevice",
        ]
        .iter()
        .any(|key| {
            devices[*key]
                .as_array()
                .is_some_and(|items| !items.is_empty())
        });
        if !had_inventory {
            // A stopped PulseAudio/PipeWire daemon reports zero devices. Keep
            // Zalo's saved selection instead of replacing it with an empty list.
            self.device_inventory_signature = signature;
            return;
        }
        if !self.device_inventory_signature.is_empty() {
            Self::log(&format!(
                "native device inventory changed; notifying Zalo ({} bytes of JSON)",
                signature.len()
            ));
            self.emit(json!({
                "type":"update","command":"listDevice","data":devices
            }));
        }
        self.device_inventory_signature = signature;
    }

    fn tick_media_health(&mut self, now: Instant) -> bool {
        let camera_reassert = self.call.as_ref().and_then(|call| {
            call.camera_state_reassert_at
                .filter(|deadline| now >= *deadline)
                .map(|_| call.camera.on || call.camera.sharing_screen)
        });
        if let Some(camera_on) = camera_reassert {
            if let Some(call) = self.call.as_mut() {
                call.camera_state_reassert_at = None;
            }
            self.camera_state(camera_on);
        }

        let group_events = self
            .media
            .as_ref()
            .map_or_default(ZrtcMediaBackend::drain_group_events);
        for event in group_events {
            self.on_group_media_event(event);
        }

        let media_timed_out = self
            .call
            .as_ref()
            .is_some_and(|call| call.phase == CallPhase::InCall)
            && self
                .media
                .as_ref()
                .is_some_and(ZrtcMediaBackend::media_timed_out);
        if media_timed_out {
            let stats = self.media.as_ref().map_or_default(ZrtcMediaBackend::stats);
            Self::log(&format!(
                "peer media timed out after 20 seconds; ending call (rx_audio={}, tx_audio={})",
                stats.0, stats.1
            ));
            self.hangup("media-timeout");
            return true;
        }
        false
    }

    fn tick_screen_status(&mut self) {
        let screen_status = self.screen.as_ref().and_then(ScreenCapture::try_status);
        if let Some(status) = screen_status {
            match status {
                Ok(()) => {
                    let stopping = self.screen.as_ref().is_some_and(ScreenCapture::is_stopping);
                    if !stopping && self.screen_lifecycle.ready_since.is_none() {
                        self.screen_lifecycle.ready_since = Some(Instant::now());
                    }
                    let active_call = self
                        .call
                        .as_ref()
                        .is_some_and(|call| call.phase == CallPhase::InCall);
                    let active_group = self
                        .group
                        .as_ref()
                        .is_some_and(|group| group.phase == GroupPhase::Connected);
                    if stopping {
                        // A ready notification can race with the user's Stop
                        // action. Never signal a share after cancellation.
                    } else if active_group {
                        self.activate_screen_share();
                    } else if !active_call {
                        self.stop_screen_capture();
                    }
                }
                Err(error) if crate::screen::is_cancelled_error(&error) => {
                    // Dismissing the system chooser is a normal stop. Preserve a
                    // newer start queued while this cancellation was in flight;
                    // stop_screen_capture normally clears retry state.
                    let restart_pending = self.screen_lifecycle.restart_pending;
                    let restart_source = self.screen_restart_source.take();
                    let restart_request_id = self.screen_restart_request_id.take();
                    // `stop_screen_capture` marks the stop itself; read the
                    // user's request first or a dismissed chooser looks like a
                    // user stop and the window never learns the share ended.
                    let stop_was_requested =
                        std::mem::take(&mut self.screen_lifecycle.stop_ack_pending);
                    self.stop_screen_capture();
                    // Cancel kills the stream and any share it already
                    // announced: the peer must never keep a dead screen tile.
                    self.end_call_screen_share();
                    if restart_pending {
                        self.screen_lifecycle.restart_pending = true;
                        self.screen_restart_source = restart_source;
                        self.screen_restart_request_id = restart_request_id;
                    }
                    let request_id = self.screen_request_id.clone();
                    if !stop_was_requested {
                        self.ui_message(&json!({"type":"screenStopped","requestId":request_id}));
                    }
                    Self::log("screen chooser cancelled; capture worker is closing");
                }
                Err(error) => {
                    // A terminal error may be queued by PipeWire while an old
                    // stream is being torn down. It must not erase a newer
                    // screen-start request waiting for this worker to exit.
                    let restart_pending = self.screen_lifecycle.restart_pending;
                    let restart_source = self.screen_restart_source.take();
                    let restart_request_id = self.screen_restart_request_id.take();
                    let request_id = self.screen_request_id.clone();
                    // `stop_screen_capture` sets stop_ack_pending itself; read
                    // the user's stop request before calling it, otherwise a
                    // genuine terminal error is mistaken for a user stop and
                    // the 1:1 sharing flag is never cleared.
                    let stop_was_requested =
                        std::mem::take(&mut self.screen_lifecycle.stop_ack_pending);
                    self.stop_screen_capture();
                    if restart_pending || stop_was_requested {
                        if restart_pending {
                            self.screen_lifecycle.restart_pending = true;
                            self.screen_restart_source = restart_source;
                            self.screen_restart_request_id = restart_request_id;
                        }
                        Self::log(&format!(
                            "previous screen worker ended while stopping/retrying; preserving terminal state: {error}"
                        ));
                    } else {
                        self.end_call_screen_share();
                        self.ui_message(
                            &json!({"type":"screenError","message":error,"requestId":request_id}),
                        );
                    }
                }
            }
        }
    }

    fn tick_screen_watchdog(&mut self) {
        let Some(screen) = self.screen.as_ref() else {
            return;
        };
        if screen.is_stopping() {
            return;
        }
        let active_call = self
            .call
            .as_ref()
            .is_some_and(|call| call.phase == CallPhase::InCall);
        let active_group = self
            .group
            .as_ref()
            .is_some_and(|group| group.phase == GroupPhase::Connected);
        if !active_call && !active_group {
            return;
        }
        if !screen_watchdog_expired(
            self.screen_lifecycle.ready_since,
            self.screen_lifecycle.first_frame_reported,
            Instant::now(),
        ) {
            return;
        }
        let request_id = self.screen_request_id.clone();
        Self::log("screen capture produced no frame within 10 seconds; stopping share");
        self.stop_screen_capture();
        self.end_call_screen_share();
        self.ui_message(&json!({
            "type":"screenError",
            "message":"Screen capture produced no frames",
            "requestId":request_id
        }));
    }

    fn tick_screen_completion(&mut self) {
        crate::zcall_trace!("[zcall-engine] screen completion tick");
        // A stopped capture is retained until its worker has actually exited.
        // This prevents a rapid retry from opening a second portal while the
        // previous request is still being cancelled.
        if self.screen.as_ref().is_some_and(ScreenCapture::is_finished) {
            self.screen.take();
            self.screen_lifecycle.stop_ack_pending = false;
            if self.screen_lifecycle.restart_pending {
                let source = self.screen_restart_source.take();
                let request_id = self.screen_restart_request_id.take();
                self.screen_lifecycle.restart_pending = false;
                self.start_screen_capture(source.as_deref(), request_id.as_deref());
            } else {
                self.screen_request_id = None;
            }
        }
    }

    fn tick_media_controls(&mut self) {
        let rate_profile_changed = self
            .media
            .as_ref()
            .and_then(ZrtcMediaBackend::take_video_profile_change);
        if let Some(profile) = rate_profile_changed {
            if self.camera.is_some() {
                Self::log(&format!(
                    "adaptive video profile -> rung {}: {}x{} {}fps {}kbps",
                    profile.rung,
                    profile.width,
                    profile.height,
                    profile.fps,
                    profile.bitrate / 1000
                ));
                self.stop_camera_capture_with_reason("screen-share");
                if !Self::start_camera_capture(self) {
                    // A group camera is an independent SFU stream. A failed
                    // profile restart must clear that bit too, otherwise the
                    // room keeps advertising a camera that is no longer
                    // capturing.
                    if let Some(call) = self.call.as_mut() {
                        call.camera.on = false;
                    }
                    if let Some(group) = self.group.as_mut() {
                        group.camera.on = false;
                    }
                    if let Some(media) = self.media.as_ref() {
                        if let Err(error) = media.set_group_camera(false) {
                            Self::log(&format!("group camera off failed: {error}"));
                        }
                    }
                    self.camera_state(false);
                    if self.group.is_some() {
                        self.group_update_status();
                        self.group_broadcast(12098);
                    }
                }
            }
        }

        if let Some(media) = self.media.as_ref() {
            if let Some(level) = media.take_mic_level_update() {
                self.ui_message(&json!({"type":"micLevel","level":level}));
            }
            if let Some(volume) = media.take_mic_volume_update() {
                self.ui_message(&json!({"type":"micVolume","volume":volume}));
                if let Some(call) = self.call.as_ref() {
                    let mut state =
                        self.ui_state_value(self.ui_phase(), self.ui_status_code(), call);
                    state["micVolume"] = json!(volume);
                    self.ui_message(&state);
                }
            }
        }

        let local_keyframe_requested = self
            .media
            .as_ref()
            .is_some_and(ZrtcMediaBackend::take_local_keyframe_request);
        if local_keyframe_requested {
            // In 1:1 screen share the share replaces the camera stream, so a
            // PLI for our SSRC belongs to the screen encoder. In a group call
            // the share has its own SSRC and is handled through
            // ShareKeyframeRequested; a PLI for the local UID belongs to the
            // still-running camera stream.
            let call_sharing = self
                .call
                .as_ref()
                .is_some_and(|call| call.camera.sharing_screen);
            if call_sharing {
                if let Some(screen) = self.screen.as_ref() {
                    screen.request_keyframe();
                }
            } else if self.camera.is_some() {
                // A peer that cannot decrypt yet asks repeatedly; reinitializing
                // OpenH264 on every PLI would stall the camera, so throttle.
                self.request_local_camera_keyframe_throttled();
            }
        }

        let network_screen_fps = self
            .media
            .as_ref()
            .and_then(ZrtcMediaBackend::video_profile)
            .map_or(30, |profile| match profile.fps {
                0..=15 => 15,
                16..=20 => 24,
                _ => 30,
            });
        if let Some(screen) = self.screen.as_ref().filter(|screen| !screen.is_stopping()) {
            if screen.set_target_fps(network_screen_fps) {
                Self::log(&format!(
                    "adaptive screen-share target -> {network_screen_fps} FPS (network profile)"
                ));
            }
        }
    }

    /// A peer that cannot decrypt yet asks repeatedly; reinitializing `OpenH264`
    /// on every PLI would stall the camera, so throttle camera IDRs to 2/s.
    fn request_local_camera_keyframe_throttled(&mut self) {
        let now = Instant::now();
        let allowed = self
            .last_camera_keyframe_request
            .is_none_or(|last| now.duration_since(last) >= Duration::from_millis(500));
        if !allowed {
            return;
        }
        self.last_camera_keyframe_request = Some(now);
        self.request_local_camera_keyframe();
    }

    fn retry_pending_group_share(&mut self) {
        let Some(frame) = self.pending_group_share_frame.take() else {
            return;
        };
        let Some(media) = self.media.as_ref() else {
            return;
        };
        match media.send_group_share_frame(frame.key, &frame.data, frame.width, frame.height) {
            Ok(packets) if packets > 0 => {
                Self::log(&format!(
                    "first screen H.264 frame transport: key={}, size={} bytes, {}x{}, packets={packets}, group_share=true",
                    frame.key,
                    frame.data.len(),
                    frame.width,
                    frame.height
                ));
                self.screen_lifecycle.first_frame_reported = true;
            }
            Ok(_) => {
                self.pending_group_share_frame = Some(frame);
            }
            Err(error) => {
                Self::log(&format!(
                    "first screen H.264 frame transport failed: key={}, size={} bytes, group_share=true: {error}",
                    frame.key,
                    frame.data.len()
                ));
                self.screen_lifecycle.first_frame_reported = true;
                let request_id = self.screen_request_id.clone();
                self.stop_screen_capture();
                self.ui_message(&json!({
                    "type":"screenError",
                    "message":error,
                    "requestId":request_id
                }));
            }
        }
    }

    fn tick_screen_frames(&mut self) {
        self.tick_screen_pending_share();
        let mut screen_frames = Vec::new();
        if let Some(screen) = self.screen.as_ref().filter(|screen| !screen.is_stopping()) {
            while let Some(frame) = screen.try_recv() {
                screen_frames.push(frame);
            }
        }
        for frame in screen_frames {
            if !self.forward_screen_frame(&frame) {
                break;
            }
        }
    }

    fn tick_screen_pending_share(&mut self) {
        let group_share_pending = self
            .group
            .as_ref()
            .is_some_and(|group| group.flags.sharing_screen)
            && !self.screen_lifecycle.first_frame_reported;
        if !group_share_pending {
            return;
        }
        let allowed = self
            .last_screen_keyframe_request
            .is_none_or(|last| last.elapsed() >= Duration::from_millis(300));
        if allowed {
            self.last_screen_keyframe_request = Some(Instant::now());
            if let Some(screen) = self.screen.as_ref() {
                screen.request_keyframe();
            }
        }
        self.retry_pending_group_share();
    }

    /// Returns false when a transport error stopped the share.
    fn forward_screen_frame(&mut self, frame: &EncodedScreenFrame) -> bool {
        let group_share = self
            .group
            .as_ref()
            .is_some_and(|group| group.flags.sharing_screen);
        let group_share_src = group_share
            .then(|| {
                self.group
                    .as_ref()
                    .map(|group| group.share_screen_id)
                    .filter(|uid| *uid != 0)
            })
            .flatten();
        if let Some(media) = self.media.as_ref() {
            let result = if group_share {
                media.send_group_share_frame(frame.key, &frame.data, frame.width, frame.height)
            } else {
                media.send_video_frame(frame.key, &frame.data)
            };
            if group_share
                && !self.screen_lifecycle.first_frame_reported
                && matches!(&result, Ok(packets) if *packets == 0)
                && frame.key
                && self.pending_group_share_frame.is_none()
            {
                self.pending_group_share_frame = Some(EncodedScreenFrame {
                    data: frame.data.clone(),
                    key: frame.key,
                    width: frame.width,
                    height: frame.height,
                });
            }
            match &result {
                Ok(packets) if !self.screen_lifecycle.first_frame_reported && *packets > 0 => {
                    Self::log(&format!(
                        "first screen H.264 frame transport: key={}, size={} bytes, {}x{}, packets={}, group_share={group_share}",
                        frame.key, frame.data.len(), frame.width, frame.height, packets
                    ));
                    self.screen_lifecycle.first_frame_reported = true;
                }
                Err(error) => {
                    // A failed transport is a cut signal: stop encoding at once
                    // instead of streaming into a dead media session.
                    Self::log(&format!(
                        "screen H.264 send failed (first_frame={}, group_share={group_share}, key={}, size={} bytes): {error}",
                        !self.screen_lifecycle.first_frame_reported,
                        frame.key,
                        frame.data.len()
                    ));
                    self.screen_lifecycle.first_frame_reported = true;
                    let request_id = self.screen_request_id.clone();
                    self.stop_screen_capture();
                    self.end_call_screen_share();
                    self.ui_message(&json!({
                        "type":"screenError",
                        "message":error,
                        "requestId":request_id
                    }));
                    return false;
                }
                Ok(_) => {}
            }
            if !group_share
                && frame.key
                && matches!(&result, Ok(packets) if *packets > 0)
                && self.call.as_ref().is_some_and(|call| {
                    call.phase == CallPhase::InCall && !call.camera.sharing_screen
                })
            {
                // Do not interrupt the camera on encoder readiness alone.
                // Switch only after at least one screen frame was sent.
                Self::log("first screen frame sent; activating 1:1 screen share");
                self.activate_screen_share();
            }
        }
        if let Some(ui) = self.ui.as_ref() {
            let fallback = if frame.width > 640 || frame.height > 480 {
                "avc1.42E028"
            } else {
                "avc1.42E01E"
            };
            let codec =
                crate::video::avc_codec_string(&frame.data).unwrap_or_else(|| fallback.to_owned());
            // Before the SFU assigns a share UID, do not mix screen frames
            // into the self camera preview. Once assigned, the screen is
            // its own member tile and the self tile stays camera-only.
            if !group_share || group_share_src.is_some() {
                ui.send_local_video_frame(frame.key, &codec, &frame.data, group_share_src);
            }
        }
        true
    }

    fn tick_camera_start(&mut self) {
        let result = self
            .camera_start_rx
            .as_ref()
            .and_then(|receiver| match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Disconnected) => Some((
                    self.camera_start_generation.load(Ordering::Acquire),
                    Err("Camera startup worker exited without a result".to_owned()),
                )),
                Err(TryRecvError::Empty) => None,
            });
        let Some((generation, result)) = result else {
            return;
        };
        self.camera_start_rx = None;
        if generation != self.camera_start_generation.load(Ordering::Acquire) {
            if let Ok(capture) = result {
                thread::spawn(move || drop(capture));
            }
            let camera_requested = self
                .call
                .as_ref()
                .is_some_and(|call| call.camera.on && !call.camera.sharing_screen)
                || self.group.as_ref().is_some_and(|group| group.camera.on);
            if camera_requested {
                Self::start_camera_capture(self);
            }
            return;
        }
        match result {
            Ok(capture) => {
                self.camera = Some(capture);
                self.camera_stats_base = self
                    .camera
                    .as_ref()
                    .map_or_else(CameraStats::default, CameraCapture::stats);
                self.camera_stats_at = Instant::now();
                self.camera_ui_frames = 0;
                self.camera_rtp_packets = 0;
                self.camera_last_error = None;
                Self::log("native camera capture started asynchronously");
                if let Some(media) = self.media.as_ref() {
                    media.note_debug_event("camera-capture started");
                }
                if let Some(camera) = self.camera.as_ref() {
                    camera.request_keyframe();
                }
                if self.flags.camera.error_reported {
                    self.flags.camera.error_reported = false;
                    self.ui_message(&json!({"type":"cameraReady"}));
                }
                if self
                    .group
                    .as_ref()
                    .is_some_and(|group| group.phase == GroupPhase::Connected && group.camera.on)
                {
                    if let Some(media) = self.media.as_ref() {
                        if let Err(error) = media.refresh_group_camera() {
                            Self::log(&format!("group camera refresh failed: {error}"));
                        }
                        if let Err(error) = media.send_group_video_quality_config() {
                            Self::log(&format!("group video quality config failed: {error}"));
                        }
                    }
                    // A camera that finishes after the initial 12098 snapshot
                    // must announce videoState again once frames are ready.
                    self.group_broadcast(12098);
                    self.group_update_status();
                    if let Some(media) = self.media.as_ref() {
                        media.note_debug_event("group camera-ready broadcast");
                    }
                }
            }
            Err(error) => {
                self.camera_last_error = Some(error.clone());
                Self::log(&format!("camera capture unavailable: {error}"));
                self.flags.camera.error_reported = true;
                if let Some(media) = self.media.as_ref() {
                    media.note_debug_event("camera-capture failed");
                }
                if let Some(call) = self.call.as_mut() {
                    call.camera.on = false;
                }
                if let Some(group) = self.group.as_mut() {
                    group.camera.on = false;
                }
                if let Some(media) = self.media.as_ref() {
                    if let Err(error) = media.set_group_camera(false) {
                        Self::log(&format!("group camera off failed: {error}"));
                    }
                }
                self.ui_message(&json!({"type":"cameraError","message":error}));
                self.camera_state(false);
                self.sync_ui_state();
                if self.group.is_some() {
                    self.group_update_status();
                    self.group_broadcast(12098);
                }
            }
        }
    }

    fn tick_camera_frames(&mut self) {
        self.restart_camera_if_requested();
        self.refresh_group_camera_keyframe();
        let mut camera_frames = Vec::new();
        if let Some(camera) = self.camera.as_ref() {
            while let Some(frame) = camera.try_recv() {
                camera_frames.push(frame);
            }
        }
        let media_running = self
            .media
            .as_ref()
            .is_some_and(ZrtcMediaBackend::is_running);
        for frame in camera_frames {
            self.forward_camera_frame(&frame, media_running);
        }
        self.finish_camera_stream_if_ended();
    }

    fn tick_camera_stats(&mut self) {
        let Some(camera) = self.camera.as_ref() else {
            return;
        };
        let now = Instant::now();
        let elapsed = now.duration_since(self.camera_stats_at);
        if elapsed < Duration::from_secs(3) {
            return;
        }
        let seconds = elapsed.as_secs_f64().max(0.001);
        let stats = camera.stats();
        let captured = stats
            .captured_frames
            .saturating_sub(self.camera_stats_base.captured_frames);
        let encoded = stats
            .encoded_frames
            .saturating_sub(self.camera_stats_base.encoded_frames);
        let ui_frames = self.camera_ui_frames;
        let last_error = stats
            .last_error
            .clone()
            .or_else(|| self.camera_last_error.clone());
        crate::zcall_log!(
            "[zcall-camera] stats: call={:?}, capture_fps={:.1}, encode_fps={:.1}, ui_preview_fps={:.1}, rtp_video_packets_sent={}, dropped_frames={}, last_camera_error={:?}, backend={}",
            self.call.as_ref().map(|call| call.id),
            rate_per_second(captured, seconds),
            rate_per_second(encoded, seconds),
            rate_per_second(ui_frames, seconds),
            self.camera_rtp_packets,
            stats.dropped_frames,
            last_error,
            camera.backend_name()
        );
        self.camera_stats_base = stats;
        self.camera_stats_at = now;
        self.camera_ui_frames = 0;
    }

    fn restart_camera_if_requested(&mut self) {
        if self
            .camera_restart_after
            .is_none_or(|deadline| Instant::now() < deadline)
        {
            return;
        }
        self.camera_restart_after = None;
        let wanted = self.call.as_ref().is_some_and(|call| {
            call.phase == CallPhase::InCall
                && call.kind == 3
                && call.camera.on
                && !call.camera.sharing_screen
        }) || self
            .group
            .as_ref()
            .is_some_and(|group| group.phase == GroupPhase::Connected && group.camera.on);
        if !wanted || self.camera.is_some() || self.camera_start_rx.is_some() {
            return;
        }
        Self::log("camera capture ended; restarting with the current device");
        if Self::start_camera_capture(self) {
            return;
        }
        if let Some(call) = self.call.as_mut() {
            call.camera.on = false;
        }
        if let Some(group) = self.group.as_mut() {
            group.camera.on = false;
        }
        if let Some(media) = self.media.as_ref() {
            if let Err(error) = media.set_group_camera(false) {
                Self::log(&format!("group camera off failed: {error}"));
            }
        }
        self.camera_state(false);
        self.sync_ui_state();
        if self.group.is_some() {
            self.group_update_status();
            self.group_broadcast(12098);
        }
    }

    fn refresh_group_camera_keyframe(&mut self) {
        // Group SFUs do not reliably forward receiver PLIs. Refresh the local
        // IDR periodically while our camera is live so a member that joined
        // late, or a decoder that lost its reference, recovers without the
        // user toggling the camera off and on.
        let group_camera_live = self
            .media
            .as_ref()
            .is_some_and(ZrtcMediaBackend::is_running)
            && self.group.as_ref().is_some_and(|group| {
                // Group camera and share are separate SFU streams. Keep the
                // camera IDR cadence while sharing so a member that still sees
                // the camera tile can recover.
                group.phase == GroupPhase::Connected && group.camera.on
            });
        if !group_camera_live {
            return;
        }
        let due = self
            .last_group_camera_keyframe
            .is_none_or(|last| last.elapsed() >= Duration::from_secs(2));
        if due {
            self.last_group_camera_keyframe = Some(Instant::now());
            self.request_local_camera_keyframe();
        }
    }

    fn forward_camera_frame(&mut self, frame: &EncodedCameraFrame, media_running: bool) {
        let mut request_keyframe = false;
        let rtp_before = self.camera_rtp_packets;
        if let Some(media) = self.media.as_ref() {
            match media.send_video_frame(frame.key, &frame.data) {
                Ok(packets) => {
                    self.camera_tx_frames = self.camera_tx_frames.saturating_add(1);
                    self.camera_rtp_packets =
                        self.camera_rtp_packets.saturating_add(packets as u64);
                    if rtp_before == 0 && packets > 0 {
                        crate::zcall_log!(
                            "[zcall-media] first_rtp_video_packet: key={}, frame_bytes={}, rtp_packets={}, mode=one-to-one",
                            frame.key,
                            frame.data.len(),
                            packets
                        );
                    }
                    if self.camera_tx_frames <= 3 || frame.key {
                        media.note_debug_event(&format!(
                            "camera-frame key={} bytes={} packets={packets} frame={}",
                            frame.key,
                            frame.data.len(),
                            self.camera_tx_frames
                        ));
                    }
                    // Pre-warmed capture can run before the media backend
                    // starts, so its keyframe is dropped. Ask again until
                    // frames actually reach the network.
                    request_keyframe = packets == 0 && media_running;
                }
                Err(error) => {
                    self.camera_last_error = Some(format!("rtp send: {error}"));
                    Self::log(&format!("camera H.264 send failed: {error}"));
                    if !self.flags.camera.send_fail_logged {
                        self.flags.camera.send_fail_logged = true;
                        media.note_debug_event(&format!("camera H.264 send failed: {error}"));
                    }
                }
            }
        }
        if request_keyframe {
            let allowed = self
                .last_camera_keyframe_request
                .is_none_or(|last| last.elapsed() >= Duration::from_millis(500));
            if allowed {
                self.last_camera_keyframe_request = Some(Instant::now());
                self.request_local_camera_keyframe();
            }
        }
        if let Some(ui) = self.ui.as_ref() {
            let fallback = if frame.width > 640 || frame.height > 480 {
                "avc1.42E028"
            } else {
                "avc1.42E01E"
            };
            let codec =
                crate::video::avc_codec_string(&frame.data).unwrap_or_else(|| fallback.to_owned());
            ui.send_local_video_frame(frame.key, &codec, &frame.data, None);
            self.camera_ui_frames = self.camera_ui_frames.saturating_add(1);
            if self.camera_ui_frames == 1 || self.camera_ui_frames.is_multiple_of(60) {
                crate::zcall_debug!(
                    "[zcall-camera] local preview -> UI: key={}, codec={codec}, {} bytes, frame={}, ui_frames={}",
                    frame.key,
                    frame.data.len(),
                    self.camera_tx_frames,
                    self.camera_ui_frames
                );
            }
        } else if self.camera_tx_frames == 1 {
            crate::zcall_debug!("[zcall-camera] local preview dropped: no UI transport attached");
        }
    }

    fn finish_camera_stream_if_ended(&mut self) {
        if self.camera.as_ref().is_some_and(CameraCapture::is_finished) {
            Self::log("camera capture worker ended (device lost or stream closed)");
            self.stop_camera_capture_with_reason("device-lost");
            self.camera_restart_after = Some(Instant::now() + Duration::from_secs(2));
        }
    }

    fn tick_remote_video_frames(&mut self) {
        if let Some(media) = self.media.as_ref() {
            for frame in media.drain_video_frames() {
                crate::zcall_trace!(
                    "[zcall-engine] remote video -> UI: key={}, src={:?}, codec={}, {} bytes",
                    frame.key,
                    frame.src,
                    frame.codec,
                    frame.data.len()
                );
                if let (Some(group), Some(src)) = (self.group.as_mut(), frame.src) {
                    if !group.flags.sharing_screen
                        && group.share_screen_id != 0
                        && group.share_screen_id == src
                    {
                        group.share_last_frame_at = Some(Instant::now());
                    }
                }
                if let Some(ui) = self.ui.as_ref() {
                    ui.send_video_frame(frame.key, &frame.codec, &frame.data, frame.src);
                }
            }
        }
    }

    fn media_idle_ms(&self) -> u64 {
        self.media
            .as_ref()
            .map_or(u64::MAX, ZrtcMediaBackend::media_idle_ms)
    }

    #[must_use]
    pub fn effective_config(&self, session: &Value) -> Value {
        self.config.effective(session)
    }

    fn group_ping_response(&mut self, data: &Value) {
        let Some((role, answered)) = self
            .group
            .as_ref()
            .map(|group| (group.role, group.flags.answered))
        else {
            Self::log("group ping response without an active room");
            return;
        };
        if let Some(group) = self.group.as_mut() {
            group.ping_pending_since = None;
            group.ping_misses = 0;
        }
        let payload = parse_json_value(data.get("data").or_else(|| data.get("params")));
        let error = number_at(&payload, "error").or_else(|| number_at(data, "error"));
        let idle_ms = self.media_idle_ms();
        match error {
            Some(code) if code != 0 => {
                let caller_waiting = role == GroupRole::Caller && !answered;
                if code == -3 && caller_waiting {
                    Self::log("group ping error -3 ignored while waiting for an answer");
                    return;
                }
                if idle_ms < GROUP_MEDIA_IDLE_MS {
                    Self::log(&format!(
                        "group ping error {code} ignored; media active (idle={idle_ms}ms)"
                    ));
                    return;
                }
                Self::log(&format!(
                    "group ping error {code}; media idle for {idle_ms}ms, ending room"
                ));
                self.group_finish(50, "groupEnded", true);
            }
            Some(_) | None => {
                crate::zcall_debug!("[zcall-engine] group ping ok (media_idle_ms={idle_ms})");
            }
        }
    }

    fn send_group_ping(&mut self) {
        self.group_broadcast(12097);
        if let Some(group) = self.group.as_mut() {
            if group.ping_pending_since.is_none() {
                group.ping_pending_since = Some(Instant::now());
            }
            group.next_ping_at = Some(Instant::now() + group.ping_interval);
        }
    }

    fn tick_deadlines(&mut self) {
        if self.call.is_none() && self.group_notice_until.is_some_and(|t| Instant::now() >= t) {
            self.group_notice_until = None;
            self.ui_message(&json!({"type":"close","statusCode":"groupUnsupported"}));
        }
        self.expire_call_deadline();
        self.expire_group_deadline();
        self.tick_group_ping();
        self.reassert_group_camera_state();
    }

    fn expire_call_deadline(&mut self) {
        let expired = self.call.as_ref().and_then(|call| {
            call.deadline
                .filter(|deadline| Instant::now() >= *deadline)
                .map(|_| (call.phase, call.role))
        });
        if let Some((phase, role)) = expired {
            match (phase, role) {
                (CallPhase::Outgoing | CallPhase::Ringing, CallRole::Caller) => {
                    // Caller side: 103 at 00:00, so the outgoing entry is a
                    // missed/cancelled call with the timeout reason. The callee
                    // logs its own 103 no-answer when its ring deadline fires.
                    Self::log("outgoing call timed out before connection; ending at 00:00");
                    self.hangup("timeout");
                }
                (CallPhase::Incoming, CallRole::Callee) => self.reject_call("no-answer"),
                _ => {}
            }
        }
    }

    fn expire_group_deadline(&mut self) {
        let group_expired = self.group.as_ref().and_then(|group| {
            group
                .deadline
                .filter(|deadline| Instant::now() >= *deadline)
                .map(|_| group.phase)
        });
        let Some(phase) = group_expired else {
            return;
        };
        match phase {
            GroupPhase::Calling => self.group_cancel("no-answer"),
            GroupPhase::Incoming => self.group_reject("no-answer"),
            GroupPhase::Connecting => {
                // The member accepted but the SFU handshake timed out. Report
                // NotPickup (6), not a user decline (3).
                self.group_send_answer(6);
                self.group_finish(0, "groupJoinRejected", false);
            }
            GroupPhase::Connected => {
                let waiting_for_members = self
                    .group
                    .as_ref()
                    .is_some_and(|group| group.role == GroupRole::Caller && !group.flags.answered);
                if waiting_for_members {
                    self.group_cancel("no-answer");
                } else if let Some(group) = self.group.as_mut() {
                    group.deadline = None;
                }
            }
            GroupPhase::Leaving | GroupPhase::Failed => {
                self.group_finish(0, "groupCallFailed", false);
            }
            GroupPhase::Ended => {}
        }
    }

    fn tick_group_ping(&mut self) {
        let group_ping_due = self.group.as_ref().is_some_and(|group| {
            group.phase == GroupPhase::Connected
                && group.next_ping_at.is_some_and(|at| Instant::now() >= at)
        });
        if !group_ping_due {
            return;
        }
        let idle_ms = self.media_idle_ms();
        let decision = self
            .group
            .as_ref()
            .map_or(GroupPingDecision::Wait, |group| {
                group_ping_missed(
                    group.ping_misses,
                    group.ping_pending_since,
                    group.ping_interval,
                    Instant::now(),
                    idle_ms,
                )
            });
        match decision {
            GroupPingDecision::End => {
                Self::log(&format!(
                    "group ping lost ({GROUP_PING_MAX_MISSES} misses, media idle {idle_ms}ms); ending room"
                ));
                self.group_finish(50, "poorConnection", true);
            }
            GroupPingDecision::Miss => {
                if let Some(group) = self.group.as_mut() {
                    group.ping_misses = group.ping_misses.saturating_add(1);
                    group.ping_pending_since = None;
                }
                Self::log(&format!(
                    "group ping response missing ({} miss(es))",
                    self.group.as_ref().map_or(0, |group| group.ping_misses)
                ));
                self.send_group_ping();
            }
            GroupPingDecision::Wait => self.send_group_ping(),
        }
    }

    fn reassert_group_camera_state(&mut self) {
        let camera_reassert_due = self.group.as_ref().is_some_and(|group| {
            group.phase == GroupPhase::Connected
                && group
                    .camera_state_reassert_at
                    .is_some_and(|at| Instant::now() >= at)
        });
        if !camera_reassert_due {
            return;
        }
        if let Some(group) = self.group.as_mut() {
            group.camera_state_reassert_at = None;
        }
        Self::log("group camera state reassert (join/share recovery)");
        self.group_broadcast(12098);
    }

    pub fn on_zalo_frame(&mut self, frame: &Value) {
        if !frame.is_object() {
            return;
        }
        let kind = string_at(frame, "type").unwrap_or_default();
        let command = frame.get("command").cloned().unwrap_or(Value::Null);
        let data = parse_json_value(frame.get("data"));
        let act = string_at(&data, "act").unwrap_or_default();
        let data_keys = data
            .as_object()
            .map_or_default(|map| map.keys().cloned().collect::<Vec<_>>().join(","));
        Self::log(&format!(
            "Zalo event received: type={kind}, command={command}, act={act:?}, call_phase={:?}, group_phase={:?}, data_keys=[{data_keys}]",
            self.call.as_ref().map(|call| call.phase),
            self.group.as_ref().map(|group| group.phase)
        ));
        if crate::logging::trace_enabled() {
            crate::zcall_trace!(
                "[zcall-engine] inbound frame summary: type={kind} command={command} act={act:?} data_keys={data_keys}"
            );
        }
        match kind.as_str() {
            "update" => self.on_update(&command, &data),
            "request" => self.on_request(&command, &data),
            "control" => {
                let act = string_at(&data, "act").unwrap_or_default();
                self.on_control(&act, &data);
            }
            "recvSignal" => self.on_recv_signal(&command, &data),
            "response" => match command.as_str().unwrap_or_default() {
                "getAliasName" => self.on_alias_name(&data),
                "addUser" => self.group_add_users(&data),
                other => Self::log(&format!("unhandled response {other}")),
            },
            _ => Self::log(&format!("unhandled frame type={kind} command={command}")),
        }
    }

    fn on_update(&mut self, command: &Value, data: &Value) {
        match command.as_str().unwrap_or_default() {
            "init" | "updateLocal" => {
                let local_updated = data.get("local").is_some();
                if let Some(local) = data.get("local") {
                    merge_object(&mut self.local, local);
                }
                Self::apply_log_path(data);
                if data.get("logPath").is_some() || self.config.path().is_none() {
                    self.config =
                        crate::config::CallConfig::load(string_at(data, "logPath").as_deref());
                }
                if let Some(preview) = data.get("enablePreviewDeviceOutgoing").and_then(|value| {
                    value
                        .as_bool()
                        .or_else(|| value.as_i64().map(|n| n != 0))
                        .or_else(|| value.as_str().map(|text| text != "0" && text != "false"))
                }) {
                    self.flags.preview_camera_out = preview;
                }
                // init carries the whole profile, including the device
                // selection Zalo keeps in its own settings.
                if data.get("defaultAudInputDevice").is_some()
                    || data.get("autoAudioInput").is_some()
                    || data.get("autoAudioOutput").is_some()
                    || data.get("defaultAudOutputDevice").is_some()
                    || data.get("defaultVidDevice").is_some()
                {
                    self.apply_zalo_devices(data);
                }
                // The receive-without-microphone/speaker policy and backend
                // choices travel in the same init frame; applying only the
                // later advancedOptions command left a fresh helper blind to
                // the user's setting.
                if data.get("receiveCallWhileNoMicrophoneDetected").is_some()
                    || data.get("receiveCallWhileNoSpeakerDetected").is_some()
                    || data.get("cameraBackend").is_some()
                    || data.get("audioBackend").is_some()
                {
                    if let Err(error) = crate::devices::update_advanced_options(data) {
                        Self::log(&format!("init advanced options update failed: {error}"));
                    }
                }
                let camera_prefs = crate::devices::load_prefs();
                Self::log(&format!(
                    "[zcall-camera] init camera options: preview_out={}, preview_in={:?}, device={:?}, backend={:?}, video_present={}",
                    self.flags.preview_camera_out,
                    data.get("enablePreviewDeviceIncall"),
                    camera_prefs
                        .camera
                        .as_ref()
                        .map(|camera| camera.id.as_str()),
                    camera_prefs.camera_backend,
                    self.call.as_ref().is_some_and(|call| call.kind == 3)
                        || self.group.is_some()
                ));
                // The first call window opens before any updateLang, so its
                // locale must follow the one init carries.
                if let Some(locale) =
                    string_at(data, "language").and_then(|value| zalo_locale(&value))
                {
                    self.ui_message(&json!({"type":"language","locale":locale}));
                }
                // updateLocal changes the self tile/avatar mid-call; republish
                // instead of leaving the window with the profile it opened on.
                if local_updated {
                    if self.call.is_some() {
                        self.sync_ui_state();
                    }
                    if self.group.is_some() {
                        self.group_update_status();
                    }
                }
            }
            "listDevice" => self.apply_zalo_devices(data),
            "advancedOptions" => {
                if let Err(error) = crate::devices::update_advanced_options(data) {
                    Self::log(&format!("advanced options update failed: {error}"));
                }
            }
            "updateLang" => {
                if let Some(locale) =
                    string_at(data, "language").and_then(|value| zalo_locale(&value))
                {
                    self.ui_message(&json!({"type":"language","locale":locale}));
                }
            }
            other => Self::log(&format!("unhandled update {other}")),
        }
    }

    /// Zalo asks the helper to write its call log at `logPath` so its `QoS`
    /// upload can compress that file after the call.
    fn apply_log_path(data: &Value) {
        let Some(path) = string_at(data, "logPath").filter(|path| !path.is_empty()) else {
            return;
        };
        match OpenOptions::new().create(true).append(true).open(&path) {
            Ok(file) => {
                crate::logging::init(Some(file));
                Self::log(&format!(
                    "call log switched to {}",
                    crate::logging::redact_path(&path)
                ));
            }
            Err(error) => Self::log(&format!(
                "could not open call log {}: {error}",
                crate::logging::redact_path(&path)
            )),
        }
    }

    fn apply_zalo_devices(&mut self, data: &Value) {
        let previous_camera = crate::devices::load_prefs().camera.map(|camera| camera.id);
        if let Err(error) = crate::devices::update_from_zalo(data) {
            Self::log(&format!("Zalo device update failed: {error}"));
        }
        let prefs = crate::devices::load_prefs();
        if let Some(media) = self.media.as_ref() {
            // init/listDevice carry the selected device; the media backend is
            // created before init and must follow them without a UI action.
            media.set_device("mic", &prefs.mic);
            media.set_device("speaker", &prefs.speaker);
        }
        self.apply_camera_preference_change(previous_camera.as_deref());
    }

    fn apply_camera_preference_change(&mut self, previous: Option<&str>) {
        let current = crate::devices::load_prefs().camera.map(|camera| camera.id);
        if previous == current.as_deref() {
            return;
        }
        Self::log(&format!(
            "camera preference changed: {} -> {}",
            previous.map_or_else(|| "none".to_string(), crate::logging::redact),
            current
                .as_deref()
                .map_or_else(|| "none".to_string(), crate::logging::redact)
        ));
        let camera_active = self.call.as_ref().is_some_and(|call| {
            call.phase != CallPhase::Incoming
                && call.camera.on
                && !call.camera.sharing_screen
                && (self.camera.is_some()
                    || call.phase == CallPhase::InCall
                    || self.flags.preview_camera_out)
        }) || self
            .group
            .as_ref()
            .is_some_and(|group| group.phase == GroupPhase::Connected && group.camera.on);
        if !camera_active {
            return;
        }
        self.stop_camera_capture_with_reason("device-change");
        let camera_on = Self::start_camera_capture(self);
        if let Some(call) = self.call.as_mut() {
            call.camera.on = camera_on;
        }
        if let Some(group) = self.group.as_mut() {
            group.camera.on = camera_on;
        }
        if self.group.is_some() {
            if let Some(media) = self.media.as_ref() {
                let _ = media.set_group_camera(camera_on);
            }
            self.group_broadcast(12098);
            self.group_update_status();
        } else {
            self.sync_ui_state();
            self.camera_state(camera_on);
        }
    }

    fn on_request(&mut self, command: &Value, data: &Value) {
        match command.as_str().unwrap_or_default() {
            "makeCall" => self.make_call(data),
            "endCall" => {
                // A delayed endCall for the previous call must not tear down a
                // call that has already replaced it.
                let requested = number_at(data, "callId")
                    .or_else(|| deep_number_at(data, "callId"))
                    .and_then(|id| u32::try_from(id).ok())
                    .filter(|id| *id != 0);
                let active = self
                    .call
                    .as_ref()
                    .map(|call| call.id)
                    .or_else(|| self.group.as_ref().map(|group| group.call_id));
                if let (Some(requested), Some(active)) = (requested, active) {
                    if requested != active {
                        Self::log(&format!(
                            "ignoring endCall for call {requested}; active call is {active}"
                        ));
                        return;
                    }
                }
                self.hangup("zalo");
            }
            "exit" => {
                self.hangup("zalo");
                self.flags.exit_requested = true;
            }
            "listDevice" | "getListDevice" => self.reply_device_list(),
            "checkDevice" => self.reply_device_check(),
            "hide" => self.ui_message(&json!({"type":"hide"})),
            "ping" => {}
            other => Self::log(&format!("unhandled request {other}")),
        }
    }

    fn reply_device_list(&mut self) {
        let devices = crate::devices::zalo_device_list();
        self.emit(json!({"type":"response","command":"listDevice","data":devices}));
    }

    fn reply_device_check(&mut self) {
        let devices = crate::devices::list_devices();
        let has = |key: &str| {
            devices
                .get(key)
                .and_then(Value::as_array)
                .is_some_and(|items| !items.is_empty())
        };
        Self::log(&format!(
            "device check reply: microphone={}, speaker={}, camera={}",
            has("mics"),
            has("speakers"),
            has("cameras")
        ));
        self.emit(json!({
            "type":"response","command":"checkDevice","data":{
                "error":0,
                "microphone":has("mics"),
                "speaker":has("speakers"),
                "camera":has("cameras")
            }
        }));
    }

    fn make_call(&mut self, data: &Value) {
        if self.call.is_some() || self.group.is_some() {
            Self::log("makeCall while already in a call; ignored");
            return;
        }
        if data.get("groupInfo").is_some()
            || number_at(data, "type").is_some_and(|n| n == 5 || n == 6)
        {
            if self.options.group_enabled {
                self.group_outgoing(data);
            } else {
                self.group_not_supported(data);
            }
            return;
        }
        self.group_notice_until = None;
        let partner = data
            .get("partner")
            .and_then(Value::as_array)
            .and_then(|list| list.first())
            .cloned()
            .unwrap_or_else(|| json!({}));
        let peer_id = value_string(partner.get("id"));
        let peer_name = string_at(&partner, "name").unwrap_or_default();
        let avatar = string_at(&partner, "avatar").unwrap_or_default();
        let raw_type = number_at(data, "type");
        let call_type = if raw_type == Some(3) { 3 } else { 1 };
        Self::log(&format!(
            "outgoing call type map: protocol.type={raw_type:?} -> internal.call_type={call_type} (3=video, 1=voice)"
        ));
        let camera_prefs = crate::devices::load_prefs();
        Self::log(&format!(
            "[zcall-camera] makeCall activation: video_enabled={}, preview_camera={}, device={:?}, backend={:?}",
            call_type == 3,
            self.flags.preview_camera_out,
            camera_prefs
                .camera
                .as_ref()
                .map(|camera| camera.id.as_str()),
            camera_prefs.camera_backend
        ));
        let call_id = new_call_id();

        self.call = Some(Call {
            role: CallRole::Caller,
            phase: CallPhase::Outgoing,
            id: call_id,
            peer_id: peer_id.clone(),
            peer_uid: 0,
            local_uid: 0,
            peer_name,
            avatar,
            kind: call_type,
            session_id: String::new(),
            server: None,
            servers: Vec::new(),
            p2p_candidates: Vec::new(),
            media_config: Value::Null,
            deadline: Some(Instant::now() + CALL_SETUP_TIMEOUT),
            started_at: None,
            audio: CallAudioFlags::default(),
            camera: CallCameraFlags {
                on: call_type == 3,
                ..CallCameraFlags::default()
            },
            camera_state_reassert_at: None,
            peer_media: PeerMediaFlags::default(),
        });
        self.phase = CallPhase::Outgoing;
        self.emit(json!({"type":"update","command":"callState","data":{"state":"incall"}}));
        self.emit(
            json!({"type":"response","command":"show","data":{"error":0,"extendData":"success"}}),
        );
        self.emit(json!({"type":"sendSignal","command":401,"data":{
            "callId":call_id,
            "calleeId":peer_id,
            "codec":EMPTY_CODEC,
            "type":call_type
        }}));
        if call_type == 3 {
            self.emit(json!({"type":"sendSignal","command":12006,"data":{
                "callId":call_id,"calleeId":peer_id,"data":"","isOnCam":0,"isOnMic":-1
            }}));
            // Warm the camera/encoder while the call rings when Zalo allows
            // outgoing preview; a cold camera can outlast the peer's patience.
            if self.flags.preview_camera_out {
                Self::start_camera_capture(self);
            }
        }
        self.ui_state("outgoing", "calling");
        if !peer_id.is_empty() {
            self.emit(
                json!({"type":"request","command":"getAliasName","data":{"noisedId":peer_id}}),
            );
        }
        Self::log(&format!(
            "outgoing call {call_id} to {}: type={call_type} (3=video), peer_name_present={}, avatar_present={}",
            crate::logging::redact(&peer_id),
            !self.call.as_ref().is_some_and(|call| call.peer_name.is_empty()),
            !self.call.as_ref().is_some_and(|call| call.avatar.is_empty())
        ));
    }

    fn group_not_supported(&mut self, data: &Value) {
        Self::log("group call requested but the group engine is disabled");
        let group = data.get("groupInfo").unwrap_or(&Value::Null);
        let name = string_at(group, "name")
            .or_else(|| string_at(group, "groupName"))
            .unwrap_or_else(|| "Cuộc gọi nhóm".to_string());
        self.emit(
            json!({"type":"response","command":"show","data":{"error":0,"extendData":"success"}}),
        );
        self.emit(json!({"type":"update","command":"callState","data":{"state":"free"}}));
        self.group_notice_until = Some(Instant::now() + Duration::from_secs(3));
        self.ui_message(&json!({
            "type":"state","phase":"outgoing","statusCode":"groupUnsupported",
            "name":name,"avatar":string_at(group,"avatar").unwrap_or_default(),
            "video":true,"group":true,"muted":false,"speakerOff":false
        }));
    }

    fn group_outgoing(&mut self, data: &Value) {
        let (group, call_id, group_id_str, title, max_users, invited) = build_outgoing_group(data);
        let avatar = group.avatar.clone();
        self.group = Some(group);
        self.phase = CallPhase::Outgoing;
        self.emit(json!({"type":"update","command":"callState","data":{"state":"incall"}}));
        self.emit(
            json!({"type":"response","command":"show","data":{"error":0,"extendData":"success"}}),
        );
        self.emit(json!({
            "type":"sendSignal","command":12433,"data":{
                "callId":call_id,
                "data":json_cpp(&json!({
                    "extraData":"",
                    "groupAvatar":avatar,
                    "groupId":group_id_str,
                    "groupName":title,
                    "maxUsers":max_users,
                    "noiseId":invited
                })),
                "groupId":group_id_str,
                "partners":json_cpp(&json!(invited)),
                "typeRequest":1
            }
        }));
        Self::log(&format!(
            "outgoing group call {call_id}: group={}, title_len={}, {} invitee(s), max_users={max_users}",
            crate::logging::redact(&group_id_str),
            title.len(),
            invited.len()
        ));
        // Open the call window now; the room request can take a while.
        self.group_update_status();
        Self::group_debug_reset();
        self.group_debug("outgoing-created");
        let (invite_total, named_invites, avatar_invites) =
            self.group.as_ref().map_or_default(|group| {
                let total = group.invited.len();
                let named = group
                    .invited
                    .iter()
                    .filter(|id| {
                        group
                            .members
                            .get(*id)
                            .is_some_and(|member| !member.name.is_empty())
                    })
                    .count();
                let avatars = group
                    .invited
                    .iter()
                    .filter(|id| {
                        group
                            .members
                            .get(*id)
                            .is_some_and(|member| !member.avatar.is_empty())
                    })
                    .count();
                (total, named, avatars)
            });
        self.group_debug(&format!(
            "invite-metadata total={invite_total} named={named_invites} avatar={avatar_invites}"
        ));
        self.group_send_ui_state("outgoing", "groupCalling", None);
    }

    fn group_request_answered(&mut self, data: &Value) {
        if !self.group.as_ref().is_some_and(|group| {
            group.role == GroupRole::Caller && group.phase == GroupPhase::Calling
        }) {
            return;
        }
        let mut answer = match parse_group_request_answer(data) {
            Ok(answer) => answer,
            Err(reason) => {
                self.group_setup_failed("groupCallFailed", &reason);
                return;
            }
        };
        answer.config = self.config.effective(&answer.config);
        let Some(accepted) = self.prepare_group_answer(answer) else {
            return;
        };
        self.phase = CallPhase::InCall;
        let nested = json_cpp(&json!({
            "groupAvatar":accepted.avatar,
            "groupName":accepted.title,
            "hostCall":accepted.host_call,
            "maxUsers":accepted.max_users,
            "noiseId":accepted.invited
        }));
        self.emit(json!({
            "type":"sendSignal","command":12434,"data":{
                "calleeId":accepted.host_call,
                "callId":accepted.call_id,
                "callType":accepted.call_type,
                "data":json_cpp(&json!({
                    "codec":"",
                    "data":nested,
                    "extendData":"",
                    "rtcpAddress":string_at(&accepted.server,"rtcpaddr")
                        .or_else(||string_at(&accepted.server,"rtcp"))
                        .or_else(||string_at(&accepted.server,"rtcpIPv6"))
                        .unwrap_or_default(),
                    "rtcpAddressIPv6":string_at(&accepted.server,"rtcpaddrIPv6")
                        .or_else(||string_at(&accepted.server,"rtcpIPv6"))
                        .or_else(||string_at(&accepted.server,"rtcpAddressIPv6")).unwrap_or_default(),
                    "rtpAddress":string_at(&accepted.server,"rtpaddr")
                        .or_else(||string_at(&accepted.server,"rtp"))
                        .or_else(||string_at(&accepted.server,"rtpIPv6"))
                        .unwrap_or_default(),
                    "rtpAddressIPv6":string_at(&accepted.server,"rtpaddrIPv6")
                        .or_else(||string_at(&accepted.server,"rtpIPv6"))
                        .or_else(||string_at(&accepted.server,"rtpAddressIPv6")).unwrap_or_default()
                })),
                "groupId":accepted.group_id_str,
                "partners":json_cpp(&json!(accepted.invited)),
                "session":accepted.sess_id
            }
        }));
        self.group_send_join(0);
        self.group_request_state();
        self.group_broadcast(12098);
        self.group_update_status();
        Self::log(&format!(
            "outgoing group call {} joined SFU relay {:?}",
            accepted.call_id, accepted.server
        ));
    }

    fn group_invitees(&mut self, data: &Value) {
        Self::log("group invitee list received");
        let mut response = parse_json_value(data.get("data"));
        merge_object(&mut response, &parse_json_value(data.get("params")));
        let to_ids = parse_json_any_value(response.get("toId"));
        let Some(to_ids) = to_ids.as_array() else {
            return;
        };
        let mut changed = false;
        if let Some(group) = self.group.as_mut() {
            if group.role != GroupRole::Caller {
                return;
            }
            let single_invitee =
                (group.invited.len() == 1 && to_ids.len() == 1).then(|| group.invited[0].clone());
            let single_metadata = single_invitee
                .as_ref()
                .and_then(|id| group.members.get(id).cloned());

            for invited_id in &group.invited {
                if group
                    .members
                    .get(invited_id)
                    .is_some_and(|member| matches!(member.state.as_str(), "calling" | "ringing"))
                {
                    group.members.remove(invited_id);
                }
            }

            for value in to_ids {
                let Some(uid) = value_string(Some(value)).parse::<u32>().ok().filter(|uid| {
                    *uid != 0
                        && *uid != group.local_uid
                        && *uid != group.host_call
                        && *uid != group.share_screen_id
                }) else {
                    continue;
                };
                let key = uid.to_string();
                let metadata = group
                    .invite_by_uid
                    .get(&uid)
                    .cloned()
                    .or_else(|| single_metadata.clone());
                let mut member = group.members.remove(&key).unwrap_or_else(|| {
                    metadata.clone().unwrap_or(GroupMember {
                        name: String::new(),
                        avatar: String::new(),
                        state: "calling".into(),
                        muted: false,
                        cam_off: true,
                    })
                });
                if let Some(metadata) = metadata {
                    if member.name.is_empty() {
                        member.name = metadata.name;
                    }
                    if member.avatar.is_empty() {
                        member.avatar = metadata.avatar;
                    }
                }
                group.members.insert(key.clone(), member);
                if let Some(invited_id) = single_invitee.as_ref() {
                    group.member_id_aliases.insert(invited_id.clone(), key);
                }
                changed = true;
            }
        }
        if changed {
            self.group_update_status();
        }
    }

    /// Host asks Zalo for the group-call member picker. Zalo answers with a
    /// `response addUser` frame carrying the selected Zalo ids.
    fn group_invite_members(&mut self) {
        let Some(group) = self.group.as_ref() else {
            return;
        };
        if group.phase != GroupPhase::Connected || !group.is_host() {
            return;
        }
        let mut partners = group.invited.clone();
        for zalo_id in group.member_id_aliases.keys() {
            if !partners.contains(zalo_id) {
                partners.push(zalo_id.clone());
            }
        }
        let group_id = if group.group_id != 0 {
            group.group_id.to_string()
        } else {
            group.group_id_str.clone()
        };
        let max_users = group.max_users;
        self.emit(json!({
            "type":"request","command":"addUser","data":{
                "groupId":group_id,
                "partners":partners,
                "maxUsers":max_users
            }
        }));
        Self::log("group invite picker requested");
    }

    fn group_moderate(&mut self, raw: &str, action: &str) {
        let Some(group) = self.group.as_ref() else {
            return;
        };
        Self::log(&format!(
            "group moderation request: action={action}, target={}, call={}",
            crate::logging::redact(raw),
            group.call_id
        ));
        if group.phase != GroupPhase::Connected || !group.is_host() {
            return;
        }
        let key = group
            .member_id_aliases
            .get(raw)
            .cloned()
            .unwrap_or_else(|| raw.to_string());
        let Some(uid) = key.parse::<u32>().ok().filter(|uid| *uid != 0) else {
            return;
        };
        if uid == group.local_uid || uid == group.share_screen_id {
            return;
        }
        let (call_id, host_call, call_state, video_state) = (
            group.call_id,
            group.host_call,
            group
                .members
                .get(&key)
                .map_or(3, |member| group_call_state(&member.state)),
            group.members.get(&key).is_some_and(|member| member.cam_off),
        );
        if action == "stop_share" {
            let Some(group) = self.group.as_ref() else {
                return;
            };
            if group.share_owner != uid || group.share_screen_id == 0 {
                return;
            }
            let share_uid = group.share_screen_id;
            self.emit(json!({
                "type":"sendSignal","command":12044,"data":{
                    "audioState":i32::from(group.audio.muted),
                    "callId":group.call_id,
                    "data":json_cpp(&json!({"shareScreenId":share_uid})),
                    "hostCall":group.host_call,
                    "status":0,
                    "userId":uid,
                    "videoState":i32::from(group.members.get(&key).is_some_and(|m| m.cam_off))
                }
            }));
            self.group_clear_remote_share(uid);
            self.group_notice("groupShareStopped");
            return;
        }
        if action == "mute" || action == "unmute" {
            let muted = action == "mute";
            if let Some(group) = self.group.as_mut() {
                if let Some(member) = group.members.get_mut(&key) {
                    member.muted = muted;
                }
            }
            self.emit(json!({
                "type":"sendSignal","command":12098,"data":{
                    "audioState":i32::from(muted),
                    "callId":call_id,
                    "callState":call_state,
                    "hostCall":host_call,
                    "userId":uid,
                    "videoState":i32::from(video_state)
                }
            }));
        } else if action == "remove" {
            if let Some(group) = self.group.as_mut() {
                if let Some(member) = group.members.get_mut(&key) {
                    member.state = "left".into();
                }
            }
            // Host moderation uses the state broadcast with the target id and
            // LeaveCall, the same relay path as a forced mute.
            self.emit(json!({
                "type":"sendSignal","command":12098,"data":{
                    "audioState":i32::from(
                        self.group.as_ref().is_some_and(|group| group.audio.muted)
                    ),
                    "callId":call_id,
                    "callState":4,
                    "hostCall":host_call,
                    "userId":uid,
                    "videoState":i32::from(video_state)
                }
            }));
            if self
                .group
                .as_ref()
                .is_some_and(|group| group.share_owner == uid)
            {
                self.group_clear_remote_share(uid);
            }
        } else {
            return;
        }
        self.group_update_status();
    }

    /// 12435 group add-user: every newly selected member rings in the room.
    fn group_add_users(&mut self, data: &Value) {
        let Some(group) = self.group.as_ref() else {
            return;
        };
        if group.phase != GroupPhase::Connected || !group.is_host() {
            return;
        }
        let Some(callee_ids) = data.get("calleeIds").and_then(Value::as_array) else {
            return;
        };
        let group_id_answer = value_string(data.get("groupId"));
        let new_members = picker_members(callee_ids);
        if new_members.is_empty() {
            return;
        }
        if group.max_users > 0
            && Self::group_active_users(group).saturating_add(new_members.len())
                > group.max_users as usize
        {
            self.group_notice("groupFull");
            return;
        }
        let detail = {
            let Some(group) = self.group.as_mut() else {
                return;
            };
            if group.group_id_str.is_empty() && !group_id_answer.is_empty() {
                group.group_id_str.clone_from(&group_id_answer);
            }
            let mut added = Vec::new();
            for (id, avatar) in new_members {
                if !group.invited.iter().any(|invited| invited == &id) {
                    group.invited.push(id.clone());
                }
                group
                    .members
                    .entry(id.clone())
                    .or_insert_with(|| GroupMember {
                        name: String::new(),
                        avatar,
                        state: "calling".into(),
                        muted: false,
                        cam_off: true,
                    });
                added.push(id);
            }
            (
                added,
                group.call_id,
                group.call_type,
                group.host_call,
                group.group_id,
                group.id_text(),
                group.title.clone(),
                group.max_users,
                group.sess_id.clone(),
            )
        };
        let (
            added,
            call_id,
            call_type,
            host_call,
            group_id,
            group_id_str,
            title,
            max_users,
            session,
        ) = detail;
        let group_id = if group_id_str.is_empty() {
            group_id.to_string()
        } else {
            group_id_str
        };
        let callee = added.first().cloned().unwrap_or_default();
        self.ui_message(&json!({"type":"focus"}));
        self.emit(json!({
            "type":"sendSignal","command":12435,"data":{
                "calleeId":callee,
                "callId":call_id,
                "callType":call_type,
                "hostCall":host_call,
                "data":json_cpp(&json!({
                    "groupId":group_id,
                    "groupName":title,
                    "hostCall":host_call,
                    "maxUsers":max_users,
                    "noiseId":added
                })),
                "partners":json_cpp(&json!(added)),
                "session":session
            }
        }));
        self.group_update_status();
        Self::log(&format!("group add-user sent: {} member(s)", added.len()));
    }

    fn group_add_user_answered(&mut self, data: &Value) {
        Self::log("group add-user response received");
        let mut response = parse_json_value(data.get("data"));
        merge_object(&mut response, &parse_json_value(data.get("params")));
        let Some(group) = self.group.as_mut() else {
            return;
        };
        for (uid, zalo_id) in group_invitee_pairs(
            &response.get("toId").cloned().unwrap_or(Value::Null),
            &response.get("noise").cloned().unwrap_or(Value::Null),
            &group.invited,
        ) {
            if let Some(member) = group.members.get(&zalo_id).cloned() {
                group.invite_by_uid.insert(uid, member);
            }
            group.member_id_aliases.insert(zalo_id, uid.to_string());
        }
        self.group_update_status();
        self.ui_message(&json!({"type":"focus"}));
    }

    /// 12445 group/state: refresh the room roster from the server's answer.
    fn group_state_updated(&mut self, data: &Value) {
        Self::log(&format!(
            "group state update for call {:?} ({} member(s))",
            self.group.as_ref().map(|group| group.call_id),
            self.group.as_ref().map_or(0, |group| group.members.len())
        ));
        let mut payload = data.clone();
        if let Some(inner) = data.get("data") {
            merge_object(&mut payload, &parse_json_value(Some(inner)));
        }
        if let Some(params) = data.get("params") {
            merge_object(&mut payload, &parse_json_value(Some(params)));
        }
        let Some(partners) = payload
            .get("partners")
            .or_else(|| payload.get("partnerInfo"))
            .and_then(Value::as_array)
        else {
            return;
        };
        let answer_call_id = number_at(&payload, "callId")
            .and_then(|id| u32::try_from(id).ok())
            .filter(|id| *id != 0);
        let Some(group) = self.group.as_ref() else {
            return;
        };
        if answer_call_id.is_some_and(|id| id != group.call_id) {
            return;
        }
        if !self.merge_group_partners(partners) {
            return;
        }
        self.reconcile_group_departures(partners);
        self.group_update_status();
        self.group_check_empty();
    }

    fn merge_group_partners(&mut self, partners: &[Value]) -> bool {
        let Some(group) = self.group.as_mut() else {
            return false;
        };
        let local_uid = group.local_uid;
        let share_screen_id = group.share_screen_id;
        let mut changed = false;
        for partner in partners {
            let raw = ["userId", "id", "fromId"]
                .iter()
                .map(|key| value_string(partner.get(*key)))
                .find(|id| !id.is_empty() && id != "0")
                .unwrap_or_default();
            if raw.is_empty() {
                continue;
            }
            let uid = raw.parse::<u32>().ok();
            if uid == Some(local_uid) || uid == Some(share_screen_id) {
                continue;
            }
            let key = group
                .member_id_aliases
                .get(&raw)
                .cloned()
                .unwrap_or_else(|| raw.clone());
            let member = group.members.entry(key).or_insert_with(|| GroupMember {
                name: String::new(),
                avatar: String::new(),
                state: "ringing".into(),
                muted: false,
                cam_off: true,
            });
            member.state = group_member_state(number_at(partner, "callState"), &member.state);
            if let Some(audio) = number_at(partner, "audioState") {
                member.muted = audio == 1;
            }
            if let Some(video) = number_at(partner, "videoState") {
                member.cam_off = video == 1;
            }
            if let Some(name) = string_at(partner, "name") {
                if !name.is_empty() {
                    member.name = name;
                }
            }
            if let Some(avatar) = string_at(partner, "avatar") {
                if !avatar.is_empty() {
                    member.avatar = avatar;
                }
            }
            changed = true;
        }
        changed
    }

    fn reconcile_group_departures(&mut self, partners: &[Value]) {
        let present = partners
            .iter()
            .filter_map(|partner| {
                ["userId", "id", "fromId"]
                    .iter()
                    .map(|key| value_string(partner.get(*key)))
                    .find(|id| !id.is_empty() && id != "0")
                    .and_then(|raw| raw.parse::<u32>().ok())
            })
            .collect::<HashSet<_>>();
        let departed = if present.is_empty() {
            Vec::new()
        } else {
            self.group.as_ref().map_or_else(Vec::new, |group| {
                group
                    .members
                    .iter()
                    .filter(|(key, member)| {
                        member.state == "incall"
                            && key.parse::<u32>().is_ok_and(|uid| !present.contains(&uid))
                    })
                    .map(|(key, member)| (key.clone(), member.clone()))
                    .collect()
            })
        };
        for (key, mut member) in departed {
            member.state = "left".into();
            self.group_member_update_from_media(&key, member);
        }
    }

    fn prepare_group_answer(&mut self, answer: GroupRequestAnswer) -> Option<AcceptedGroupAnswer> {
        let (call_id, call_type, title, avatar, max_users, invited) =
            self.apply_group_answer(&answer)?;
        self.group_debug("request-accepted");
        let warm_profile = crate::protocol::group::group_video_plan(&answer.config).map(|plan| {
            (
                plan.encode.width,
                plan.encode.height,
                plan.encode.fps,
                plan.encode.bitrate,
            )
        });
        if self.group.as_ref().is_some_and(|group| group.camera.on) {
            // Group handshake with the SFU can outlast the camera's cold start.
            // Begin capture with the negotiated profile while InitZRTP runs.
            Self::start_camera_capture_profile(self, warm_profile);
        }
        let camera_on = self.group.as_ref().is_some_and(|group| group.camera.on);
        let params = MediaSessionParams {
            call_id,
            host_call: answer.host_call,
            uid: answer.host_call,
            peer_uid: answer.host_call,
            sess_id: answer.sess_id.as_bytes().to_vec(),
            role: MediaRole::Caller,
            kind: MediaKind::Group,
            send_udp: self.options.send_udp,
            video_enabled: camera_on,
            video_config: answer.config,
            p2p_candidates: Vec::new(),
        };
        let addresses = parse_server_addresses(&answer.servers);
        let selected = if let Some(media) = self.media.as_ref() {
            match media.prepare(params, &addresses) {
                Ok(selected) => selected,
                Err(error) => {
                    self.group_setup_failed("groupJoinRejected", &error);
                    return None;
                }
            }
        } else {
            self.group_setup_failed("groupJoinRejected", "media backend unavailable");
            return None;
        };
        if self.options.send_udp && selected.is_none() {
            self.group_setup_failed(
                "groupJoinRejected",
                "no group media relay accepted InitZRTP",
            );
            return None;
        }
        let Some(server) = select_server(&answer.servers, selected) else {
            self.group_setup_failed("groupJoinRejected", "no usable group media server");
            return None;
        };
        self.connect_group_media();
        Some(AcceptedGroupAnswer {
            call_id,
            host_call: answer.host_call,
            call_type,
            title,
            avatar,
            max_users,
            invited,
            group_id_str: self
                .group
                .as_ref()
                .map_or_else(String::new, GroupCall::id_text),
            sess_id: answer.sess_id,
            server,
        })
    }

    fn apply_group_answer(
        &mut self,
        answer: &GroupRequestAnswer,
    ) -> Option<(u32, u8, String, String, u32, Vec<String>)> {
        let group = self.group.as_mut()?;
        if answer.call_id != 0 {
            group.call_id = answer.call_id;
        }
        group.host_call = answer.host_call;
        group.local_uid = answer.host_call;
        group.group_id = answer.group_id;
        if !answer.group_id_str.is_empty() {
            group.group_id_str.clone_from(&answer.group_id_str);
        }
        group.sess_id.clone_from(&answer.sess_id);
        group.servers.clone_from(&answer.servers);
        group.config.clone_from(&answer.config);
        for (uid, zalo_id) in group_invitee_pairs(&answer.to_id, &answer.noise, &group.invited) {
            if let Some(member) = group.members.get(&zalo_id).cloned() {
                group.invite_by_uid.insert(uid, member);
                group.member_id_aliases.insert(zalo_id, uid.to_string());
            }
        }
        group.ping_interval = answer.ping_interval;
        group.deadline = Some(Instant::now() + Duration::from_secs(60));
        Some((
            group.call_id,
            group.call_type,
            group.title.clone(),
            group.avatar.clone(),
            group.max_users,
            group.invited.clone(),
        ))
    }

    fn connect_group_media(&mut self) {
        if let Some(media) = self.media.as_ref() {
            media.start();
            media.mark_media_connected();
            if let Err(error) = media.send_group_video_quality_config() {
                Self::log(&format!("group VidQualConfig failed: {error}"));
            }
        }
        if self.group.as_ref().is_some_and(|group| group.camera.on) {
            let camera_on = Self::start_camera_capture(self);
            if let Some(group) = self.group.as_mut() {
                group.camera.on = camera_on;
            }
            if let Some(media) = self.media.as_ref() {
                if let Err(error) = media.set_group_camera(camera_on) {
                    Self::log(&format!("group camera state update failed: {error}"));
                }
            }
            // The pre-warmed camera may have emitted its keyframe before the
            // SFU media backend started, so all of those packets were dropped.
            // Ask for a fresh keyframe now that transmission is live.
            self.request_local_camera_keyframe();
            // The SFU only forwards group camera RTP after it sees the camera
            // bit, even when that bit was already true in InitZRTP.
            if let Some(media) = self.media.as_ref() {
                if let Err(error) = media.refresh_group_camera() {
                    Self::log(&format!("group camera refresh failed: {error}"));
                }
            }
        }
        if let Some(group) = self.group.as_mut() {
            group.phase = GroupPhase::Connected;
            group.started_at = Some(Instant::now());
            group.next_ping_at = Some(Instant::now() + group.ping_interval);
        }
    }

    fn group_setup_failed(&mut self, status: &str, reason: &str) {
        let end_room = self.group.as_ref().and_then(|group| {
            (group.role == GroupRole::Caller && group.host_call != 0).then(|| {
                (
                    group.call_id,
                    group.call_type,
                    group.id_text(),
                    group.host_call,
                    Self::group_partner_list(group),
                )
            })
        });
        if let Some((call_id, call_type, group_id, host_call, partners)) = end_room {
            // 12433 already created the room; a caller that cannot join must
            // end it or every invitee keeps ringing until the server timeout.
            self.emit(json!({
                "type":"sendSignal","command":12438,"data":{
                    "calleeId":host_call,
                    "callId":call_id,
                    "callType":call_type,
                    "data":json_cpp(&json!({
                        "callType":call_type,"duration":0,"extraData":"",
                        "groupId":group_id,"status":0
                    })),
                    "hostCall":host_call,
                    "partners":json_cpp(&json!(partners))
                }
            }));
        }
        if let Some(group) = self.group.as_mut() {
            group.phase = GroupPhase::Failed;
            group.deadline = Some(Instant::now() + Duration::from_secs(3));
        }
        let lowered = reason.to_ascii_lowercase();
        let status = if lowered.contains("version") || lowered.contains("unsupported") {
            "groupUnsupported"
        } else if lowered.contains("full") || lowered.contains("capacity") {
            "groupFull"
        } else {
            status
        };
        self.group_send_ui_state("failed", status, None);
        Self::log(&format!("group call setup failed: {reason}"));
    }

    fn group_members_ui(&self) -> Vec<Value> {
        let Some(group) = self.group.as_ref() else {
            return Vec::new();
        };
        let hidden = group_hidden_anonymous(group);
        let invited_order = group_invite_order(group);
        let mut members = group_member_rows(group, &hidden);
        if let Some((uid, tile)) = self.group_share_tile(group) {
            if !members.iter().any(|(key, _)| key == &uid) {
                members.push((uid, tile));
            }
        }
        // HashMap iteration order changes on every state publish, which would
        // make the window's tile order jump. Invite order first, then SFU uid.
        members.sort_by_key(|(uid, _)| {
            (
                invited_order.get(uid).copied().unwrap_or(usize::MAX),
                uid.parse::<u32>().ok().unwrap_or(u32::MAX),
                (*uid).clone(),
            )
        });
        members.into_iter().map(|(_, member)| member).collect()
    }

    fn group_share_tile(&self, group: &GroupCall) -> Option<(String, Value)> {
        // A remote screen share is a separate SFU video source. Keep a
        // synthetic member tile so its first frames have a stable name/avatar
        // even before the media source appears in the roster.
        if group.share_screen_id == 0 || group.share_screen_id == group.local_uid {
            return None;
        }
        let (name, avatar) = if group.flags.sharing_screen {
            (
                string_at(&self.local, "name")
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| "Screen".into()),
                string_at(&self.local, "avatar").unwrap_or_default(),
            )
        } else if group.share_name.is_empty() {
            ("Screen".to_string(), group.share_avatar.clone())
        } else {
            (group.share_name.clone(), group.share_avatar.clone())
        };
        Some((
            group.share_screen_id.to_string(),
            json!({
                "src":group.share_screen_id.to_string(),
                "name":name,
                "avatar":avatar,
                "muted":true,
                "camOff":false,
                "state":"incall",
                "screen":true,
                "sharing":true,
                "ownerUid":group.share_owner
            }),
        ))
    }

    fn group_send_ui_state(&self, phase: &str, status: &str, since: Option<u64>) {
        let Some(group) = self.group.as_ref() else {
            return;
        };
        let members = self.group_members_ui();
        let mut state = json!({
            "type":"state","phase":phase,"statusCode":status,
            "name":group.title,"avatar":group.avatar,
            "video":true,"group":true,"sharing":group.flags.sharing_screen,
            "cameraOn":group.camera.on,"cameraWasOn":group.camera.was_on,"muted":group.audio.muted,
            "speakerOff":group.audio.speaker_off,"members":members,
            "host":group.is_host(),"selfUid":group.local_uid,
            "selfAvatar":string_at(&self.local,"avatar").unwrap_or_default()
        });
        if let Some(since) = since {
            state["since"] = json!(since);
        }
        if let Some(code) = self.audio_notice_code() {
            state["noticeCode"] = json!(code);
        }
        self.ui_message(&state);
    }

    fn group_state_payload(&self) -> Value {
        let group = self.group.as_ref().expect("group state");
        json!({
            "audioState":i32::from(group.audio.muted),
            "callId":group.call_id,
            "callState":3,
            "hostCall":group.host_call,
            "userId":group.local_uid,
            // Camera state is independent of the screen-share member. While
            // sharing, tell peers immediately when the camera itself is off;
            // the separate share UID/member carries the screen video bit.
            "videoState":i32::from(!group.camera.on)
        })
    }

    /// 12043 group/join: announce this member as joined (status 0) or as
    /// leaving (status 1). The room-end signal 12438 is host-only.
    fn group_send_join(&mut self, status: i32) {
        let Some(group) = self.group.as_ref() else {
            return;
        };
        if group.host_call == 0 {
            return;
        }
        if status == 0 && group.phase != GroupPhase::Connected {
            return;
        }
        self.emit(json!({
            "type":"sendSignal","command":12043,"data":{
                "audioState":i32::from(group.audio.muted),
                "callId":group.call_id,
                "data":json_cpp(&json!({"groupId":group.id_text(),"groupName":group.title})),
                "hostCall":group.host_call,
                "srcJoinCall":group.call_id,
                "status":status,
                "userId":group.local_uid,
                "videoState":i32::from(!group.camera.on)
            }
        }));
    }

    /// Ask Zalo for the current room roster after joining. The server reply
    /// arrives as recvSignal 12445 and refreshes member names and states.
    fn group_request_state(&mut self) {
        let Some((call_id, host_call, call_type)) = self.group.as_ref().and_then(|group| {
            (group.phase == GroupPhase::Connected && group.host_call != 0).then_some((
                group.call_id,
                group.host_call,
                group.call_type,
            ))
        }) else {
            return;
        };
        self.emit(json!({
            "type":"sendSignal","command":12445,"data":{
                "callId":call_id,"hostCall":host_call,"callType":call_type
            }
        }));
    }

    fn group_broadcast(&mut self, command: u32) {
        let Some(group) = self.group.as_ref() else {
            return;
        };
        if group.phase != GroupPhase::Connected {
            return;
        }
        let state = self.group_state_payload();
        self.emit(json!({"type":"sendSignal","command":command,"data":state}));
    }

    /// Merge any invite-placeholder entry into its mapped SFU UID. Older
    /// roster/audio updates can still name the placeholder after 12433, and
    /// leaving both keys in `members` renders a second ghost tile.
    fn group_fold_alias_members(&mut self) {
        let Some(group) = self.group.as_mut() else {
            return;
        };
        let pairs = group
            .member_id_aliases
            .iter()
            .filter(|(invite, target)| invite != target)
            .map(|(invite, target)| (invite.clone(), target.clone()))
            .collect::<Vec<_>>();
        for (invite, target) in pairs {
            let Some(invitee) = group.members.remove(&invite) else {
                continue;
            };
            if let Some(existing) = group.members.get_mut(&target) {
                if existing.name.is_empty() {
                    existing.name = invitee.name;
                }
                if existing.avatar.is_empty() {
                    existing.avatar = invitee.avatar;
                }
                // Media/roster evidence is newer than the invite placeholder.
                if invitee.state == "incall" {
                    existing.state = "incall".into();
                }
                if !invitee.cam_off {
                    existing.cam_off = false;
                }
            } else {
                group.members.insert(target, invitee);
            }
        }
    }

    fn group_notice(&self, code: &str) {
        self.ui_message(&json!({"type":"notice","code":code}));
    }

    fn group_active_users(group: &GroupCall) -> usize {
        1 + group
            .members
            .values()
            .filter(|member| matches!(member.state.as_str(), "incall" | "ringing" | "calling"))
            .count()
    }

    fn group_update_status(&mut self) {
        self.group_fold_alias_members();
        let Some(group) = self.group.as_ref() else {
            return;
        };
        if !matches!(group.phase, GroupPhase::Calling | GroupPhase::Connected) {
            return;
        }
        let names = group
            .members
            .iter()
            .filter(|(uid, member)| {
                uid.parse::<u32>().ok() != Some(group.share_screen_id) && member.state == "incall"
            })
            .map(|(_, member)| {
                if member.name.is_empty() {
                    Value::Null
                } else {
                    json!(member.name)
                }
            })
            .collect::<Vec<_>>();
        let ringing = group.members.iter().any(|(uid, member)| {
            uid.parse::<u32>().ok() != Some(group.share_screen_id) && member.state == "ringing"
        });
        let status = if !names.is_empty() {
            "groupParticipants"
        } else if group.role == GroupRole::Caller && !group.flags.answered {
            if ringing {
                "groupRinging"
            } else {
                "groupCalling"
            }
        } else {
            "groupWaitingOthers"
        };
        // The renderer's timer consumes an epoch-millisecond timestamp
        // (Date.now() - since), matching the legacy UI contract.
        let since = if group.flags.answered && !names.is_empty() {
            group.started_at.map(instant_to_unix_ms)
        } else {
            None
        };
        let mut ui = json!({
            "type":"state","phase":if group.phase == GroupPhase::Connected {"connected"} else {"outgoing"},
            "statusCode":status,"name":group.title,"avatar":group.avatar,
            "video":true,"group":true,"sharing":group.flags.sharing_screen,
            "cameraOn":group.camera.on,"cameraWasOn":group.camera.was_on,
            "muted":group.audio.muted,"speakerOff":group.audio.speaker_off,
            "host":group.is_host(),"selfUid":group.local_uid,
            "members":self.group_members_ui(),
            "selfAvatar":string_at(&self.local,"avatar").unwrap_or_default(),
            "statusParams":{"count":names.len()+1,"names":names}
        });
        if let Some(seconds) = since {
            ui["since"] = json!(seconds);
        }
        if let Some(code) = self.audio_notice_code() {
            ui["noticeCode"] = json!(code);
        }
        self.group_debug("ui-state");
        self.ui_message(&ui);
    }

    // Sanitized call-identity trace stored beside the executable so it can be
    // inspected without touching the user's existing native-engine log.
    // Account IDs, names and avatars are never written to this file.
    fn group_debug_reset() {
        crate::zcall_debug!("[zcall-engine] group debug session start");
    }

    fn group_debug_uid(group: &GroupCall, uid: u32) -> String {
        if uid == 0 {
            return "zero".into();
        }
        if uid == group.local_uid {
            return "LOCAL".into();
        }
        if uid == group.share_screen_id {
            return "SHARE".into();
        }
        for (index, invite) in group.invited.iter().enumerate() {
            if group.member_id_aliases.get(invite) == Some(&uid.to_string()) {
                return format!("invite#{index}/uid:{uid}");
            }
        }
        format!("uid:{uid}")
    }

    fn group_debug_field(group: &GroupCall, value: &str) -> String {
        if value.is_empty() {
            return "missing".into();
        }
        if value == "0" {
            return "zero".into();
        }
        if let Some(index) = group.invited.iter().position(|id| id == value) {
            return format!("invite#{index}");
        }
        if let Ok(uid) = value.parse::<u32>() {
            return Self::group_debug_uid(group, uid);
        }
        if value.parse::<u64>().is_ok() {
            return "numeric-account-id".into();
        }
        "other-id".into()
    }

    fn group_debug(&self, event: &str) {
        let Some(group) = self.group.as_ref() else {
            return;
        };
        let members = group
            .members
            .iter()
            .map(|(key, member)| {
                let tag = if let Some(index) = group.invited.iter().position(|id| id == key) {
                    format!("invite#{index}")
                } else if let Ok(uid) = key.parse::<u32>() {
                    Self::group_debug_uid(group, uid)
                } else {
                    "other-id".into()
                };
                format!("{tag}:{}", member.state)
            })
            .collect::<Vec<_>>()
            .join(",");
        let aliases = group
            .member_id_aliases
            .iter()
            .filter_map(|(id, uid)| {
                group
                    .invited
                    .iter()
                    .position(|invite| invite == id)
                    .map(|index| format!("invite#{index}->{uid}"))
            })
            .collect::<Vec<_>>()
            .join(",");
        let pending_ids = group
            .pending_member_ids
            .iter()
            .filter_map(|id| group.invited.iter().position(|invite| invite == id))
            .map(|index| format!("invite#{index}"))
            .collect::<Vec<_>>()
            .join(",");
        let pending_media_uids = group
            .pending_sfu_uids
            .iter()
            .map(|uid| Self::group_debug_uid(group, *uid))
            .collect::<Vec<_>>()
            .join(",");
        let observed = group
            .observed_sfu_uids
            .iter()
            .map(|uid| Self::group_debug_uid(group, *uid))
            .collect::<Vec<_>>()
            .join(",");
        let line = format!(
            "event={event} phase={:?} role={:?} local={} host={} invited={} members=[{}] aliases=[{}] pending_ids=[{}] pending_uids=[{}] observed=[{}]",
            group.phase, group.role, group.local_uid, group.host_call, group.invited.len(),
            members, aliases, pending_ids, pending_media_uids, observed
        );
        crate::zcall_debug!("[zcall-engine] group {line}");
    }

    fn group_finish(&mut self, status: i32, close_code: &str, send_signals: bool) {
        if self.group.is_some() {
            self.group_send_ui_state("ended", close_code, None);
        }
        self.pending_group_share_frame = None;
        self.last_screen_keyframe_request = None;
        self.last_group_camera_keyframe = None;
        // Detach share/camera intent before stopping the capture workers.
        // Otherwise stop_screen_capture() calls stop_group_screen_share(),
        // which restores the camera after we just stopped it; the camera then
        // keeps running with a stopped media backend.
        if let Some(group) = self.group.as_mut() {
            group.flags.sharing_screen = false;
            group.flags.share_signal_pending = false;
            group.camera.on = false;
            group.camera.was_on = false;
            group.share_screen_id = 0;
            group.share_owner = 0;
            group.share_name.clear();
            group.share_avatar.clear();
            group.share_last_frame_at = None;
            group.share_requested_at = None;
        }
        let (rx_total, tx_total) = self.media.as_ref().map_or_default(ZrtcMediaBackend::stats);
        let (mic, speaker) = self
            .media
            .as_ref()
            .map_or((None, None), ZrtcMediaBackend::selected_devices);
        let camera_backend = self.camera.as_ref().map(CameraCapture::backend_name);
        let rate_summary = self.media.as_ref().and_then(ZrtcMediaBackend::rate_summary);
        self.stop_screen_capture();
        self.stop_camera_capture_with_reason("call-ended");
        let Some(mut group) = self.group.take() else {
            return;
        };
        self.last_ended_call = Some(group.call_id);
        let connected = matches!(group.phase, GroupPhase::Connected | GroupPhase::Leaving);
        // The room timer starts when the host joins the SFU, but a host that
        // never gets another participant has not had a call yet. No-answer
        // teardown must report 0, not the time spent waiting for invitees.
        let answered = group.flags.answered;
        group.phase = GroupPhase::Ended;
        let duration = if connected && answered {
            elapsed_seconds_rounded(group.started_at)
        } else {
            0
        };
        if let Some(media) = self.media.as_ref() {
            media.stop();
        }
        // Device notices belong to this session; the next call re-probes.
        self.audio_faults = AudioFaults::default();
        self.flags.camera.error_reported = false;
        if send_signals && connected {
            self.emit_group_finish_signals(&group, status, duration, rx_total, tx_total);
        }
        self.emit(json!({"type":"update","command":"callState","data":{"state":"free"}}));
        self.phase = CallPhase::Idle;
        self.ui_message(&json!({
            "type":"close","statusCode":close_code,
            "statusParams":{"duration":duration}
        }));
        Self::log(&format!(
            "group call {} finished ({duration}s, mic={mic:?}, speaker={speaker:?}, camera={camera_backend:?}, rate={rate_summary:?})",
            group.call_id
        ));
    }

    fn emit_group_finish_signals(
        &mut self,
        group: &GroupCall,
        status: i32,
        duration: u64,
        rx_total: u64,
        tx_total: u64,
    ) {
        // Ending the room is the host's right; a member only leaves.
        if group.is_host() {
            self.emit(json!({
                "type":"sendSignal","command":12438,"data":{
                    "calleeId":group.host_call,
                    "callId":group.call_id,
                    "callType":group.call_type,
                    "data":json_cpp(&json!({
                        "callType":group.call_type,"duration":duration,"extraData":"",
                        "groupId":group.id_text(),"status":0
                    })),
                    "hostCall":group.host_call,
                    "partners":json_cpp(&json!(Self::group_partner_list(group)))
                }
            }));
        } else {
            self.emit(json!({
                "type":"sendSignal","command":12043,"data":{
                    "audioState":i32::from(group.audio.muted),
                    "callId":group.call_id,
                    "data":json_cpp(&json!({"groupId":group.group_id,"groupName":group.title})),
                    "hostCall":group.host_call,
                    "srcJoinCall":group.call_id,
                    "status":1,
                    "userId":group.local_uid,
                    "videoState":i32::from(!group.camera.on)
                }
            }));
        }
        self.emit(json!({
            "type":"sendSignal","command":12446,"data":{
                "callId":group.call_id,"callType":group.call_type,
                "data":json_cpp(&json!({
                    "Codec":["opus/16000/1","20"],"RxTotalPkt":rx_total,"TxTotalPkt":tx_total,
                    "sysInfo":"native-engine"
                })),
                "duration":duration,"hostCall":group.host_call,
                // Legacy group finish reports the call's Unix-ms start time.
                "joinTime":group.started_at.map_or(0, instant_to_unix_ms),
                "partners":json_cpp(&json!(Self::group_partner_list(group))),
                "status":status
            }
        }));
        if duration > 0 {
            self.emit(json!({"type":"request","command":"uploadLogGroup","data":{
                "callId":group.call_id,
                "ownerId":group.local_uid,
                "hostCall":group.host_call,
                "joinTime":group.started_at.map_or(0, instant_to_unix_ms),
                "duration":duration,
                "logType":0
            }}));
        }
    }

    fn group_cancel(&mut self, why: &str) {
        Self::log(&format!("group call cancel: why={why}"));
        let Some(group) = self.group.as_ref() else {
            return;
        };
        let (phase, host_call) = (group.phase, group.host_call);
        // Once 12433 gave us a room (hostCall), the host ends that room with
        // group/endcall; 12437 is only the pre-room request cancel.
        if phase == GroupPhase::Connected && host_call != 0 {
            let code = if why == "no-answer" {
                "groupNoAnswer"
            } else {
                "groupCancelled"
            };
            self.group_finish(0, code, true);
            return;
        }
        let call_id = group.call_id;
        let host_call = group.host_call;
        let call_type = group.call_type;
        let group_id = group.id_text();
        let callee = group.invited.first().cloned().unwrap_or_default();
        let partners = group.invited.clone();
        let session = group.sess_id.clone();
        // Before 12433 answers there is no hostCall yet, but the room
        // request still has to be cancelled or the invitees keep ringing.
        self.emit(json!({
            "type":"sendSignal","command":12437,"data":{
                "calleeId":callee,
                "callId":call_id,
                "callType":call_type,
                "data":json_cpp(&json!({"callType":call_type,"duration":0,"extraData":"","groupId":group_id})),
                "hostCall":host_call,
                "partners":json_cpp(&json!(partners)),
                "session":session
            }
        }));
        self.group_finish(
            0,
            if why == "no-answer" {
                "groupNoAnswer"
            } else {
                "groupCancelled"
            },
            false,
        );
    }

    fn group_hangup(&mut self, why: &str) {
        Self::log(&format!("group call hangup: why={why}"));
        let Some(group) = self.group.as_ref() else {
            return;
        };
        let (phase, role) = (group.phase, group.role);
        if phase == GroupPhase::Failed {
            // The room request already failed; close the window immediately
            // instead of sending a second cancel for the same room.
            self.group_finish(0, "groupCallFailed", false);
        } else if phase == GroupPhase::Incoming {
            self.group_reject(why);
        } else if role == GroupRole::Caller && !group.flags.answered {
            self.group_cancel(why);
        } else {
            // A callee that cancels while the SFU handshake is still running
            // has never become Connected, so group_finish sends no room
            // signals. Tell the host the join was declined instead of leaving
            // the member ringing until the room timeout.
            if phase == GroupPhase::Connecting && role == GroupRole::Callee {
                self.group_send_answer(3);
            }
            let status = if phase == GroupPhase::Connected {
                50
            } else {
                0
            };
            let close_code = if why == "media-timeout" {
                "poorConnection"
            } else {
                "endedWithDuration"
            };
            if phase == GroupPhase::Connected {
                if let Some(group) = self.group.as_mut() {
                    group.phase = GroupPhase::Leaving;
                }
            }
            self.group_finish(status, close_code, true);
        }
    }

    fn group_send_answer(&mut self, status: u8) {
        Self::log(&format!("group answer signal: status={status}"));
        let Some(group) = self.group.as_ref() else {
            return;
        };
        let call_id = group.call_id;
        let call_type = group.call_type;
        let group_id = group.id_text();
        let host_call = group.host_call;
        let local_uid = group.local_uid;
        let session = group.sess_id.clone();
        let partners = Self::group_partner_list(group);
        self.emit(json!({
            "type":"sendSignal","command":12436,"data":{
                "calleeId":local_uid,
                "callId":call_id,
                "callType":call_type,
                "data":json_cpp(&json!({"callType":call_type,"codec":"","extendData":"","groupId":group_id,"status":status})),
                "hostCall":host_call,
                "partners":json_cpp(&json!(partners)),
                "session":session,"status":status
            }
        }));
    }

    /// Partner ids the group APIs carry alongside the room id. Callers track
    /// the original invite list; a callee only knows the members from the
    /// invite's partnerInfo.
    fn group_partner_list(group: &GroupCall) -> Vec<String> {
        if group.role == GroupRole::Caller {
            group.invited.clone()
        } else {
            group.members.keys().cloned().collect()
        }
    }

    fn group_reject(&mut self, why: &str) {
        if !self
            .group
            .as_ref()
            .is_some_and(|group| group.phase == GroupPhase::Incoming)
        {
            return;
        }
        // Group member states use 6 for NotPickup; a ring timeout is not a
        // user decline, exactly like the 1:1 402 status 6 / close `notPickup`.
        let (answer_status, close_code) = if why == "no-answer" {
            (6, "groupNoAnswer")
        } else {
            (3, "groupDeclined")
        };
        self.group_send_answer(answer_status);
        self.group_finish(0, close_code, false);
        Self::log(&format!("incoming group call rejected: {why}"));
    }

    fn group_answer(&mut self, cam_start_off: bool) {
        if !self
            .group
            .as_ref()
            .is_some_and(|group| group.phase == GroupPhase::Incoming)
        {
            return;
        }
        let Some((params, addresses, call_id)) = self.begin_group_answer(cam_start_off) else {
            return;
        };
        self.phase = CallPhase::Connecting;
        self.group_send_ui_state("connecting", "connecting", None);
        if self.group.as_ref().is_some_and(|group| group.camera.on) {
            let warm_profile = self
                .group
                .as_ref()
                .and_then(|group| crate::protocol::group::group_video_plan(&group.config))
                .map(|plan| {
                    (
                        plan.encode.width,
                        plan.encode.height,
                        plan.encode.fps,
                        plan.encode.bitrate,
                    )
                });
            Self::start_camera_capture_profile(self, warm_profile);
        }
        let selected = match self.media.as_ref() {
            Some(media) => media.prepare(params, &addresses).ok().flatten(),
            None => None,
        };
        if self
            .group
            .as_ref()
            .is_none_or(|group| group.call_id != call_id)
        {
            return;
        }
        if self.options.send_udp && selected.is_none() {
            self.group_send_answer(3);
            self.group_finish(0, "groupJoinRejected", false);
            return;
        }
        self.connect_answered_group_media();
        self.phase = CallPhase::InCall;
        // Accept the room first, then make the local capture/send pipeline
        // authoritative before advertising videoState=0 to the other peers.
        self.group_send_answer(0);
        self.start_answered_group_camera();
        self.group_send_join(0);
        self.group_request_state();
        self.group_broadcast(12098);
        self.group_update_status();
    }

    fn begin_group_answer(
        &mut self,
        cam_start_off: bool,
    ) -> Option<(MediaSessionParams, Vec<SocketAddr>, u32)> {
        let group = self.group.as_mut()?;
        group.camera.on = group.call_type == 1 && !cam_start_off;
        group.phase = GroupPhase::Connecting;
        group.deadline = Some(Instant::now() + CALL_SETUP_TIMEOUT);
        Some((
            MediaSessionParams {
                call_id: group.call_id,
                host_call: group.host_call,
                uid: group.local_uid,
                peer_uid: group.host_call,
                sess_id: group.sess_id.as_bytes().to_vec(),
                role: MediaRole::Callee,
                kind: MediaKind::Group,
                send_udp: self.options.send_udp,
                video_enabled: group.camera.on,
                video_config: group.config.clone(),
                p2p_candidates: Vec::new(),
            },
            parse_server_addresses(&group.servers),
            group.call_id,
        ))
    }

    fn connect_answered_group_media(&mut self) {
        if let Some(media) = self.media.as_ref() {
            media.start();
            media.mark_media_connected();
            if let Err(error) = media.send_group_video_quality_config() {
                Self::log(&format!("group VidQualConfig failed: {error}"));
            }
        }
        if let Some(group) = self.group.as_mut() {
            group.phase = GroupPhase::Connected;
            group.flags.answered = true;
            group.started_at = Some(Instant::now());
            group.deadline = None;
            group.next_ping_at = Some(Instant::now() + group.ping_interval);
        }
    }

    fn start_answered_group_camera(&mut self) {
        if !self.group.as_ref().is_some_and(|group| group.camera.on) {
            return;
        }
        let camera_on = Self::start_camera_capture(self);
        if let Some(group) = self.group.as_mut() {
            group.camera.on = camera_on;
        }
        if let Some(media) = self.media.as_ref() {
            if let Err(error) = media.set_group_camera(camera_on) {
                Self::log(&format!(
                    "incoming group camera state update failed: {error}"
                ));
            }
            if camera_on {
                if let Err(error) = media.send_group_video_quality_config() {
                    Self::log(&format!("incoming group VidQualConfig failed: {error}"));
                }
            }
        }
        self.request_local_camera_keyframe();
        if let Some(media) = self.media.as_ref() {
            if let Err(error) = media.refresh_group_camera() {
                Self::log(&format!("group camera refresh failed: {error}"));
            }
        }
    }

    fn group_member_update(&mut self, uid: &str, update: GroupMember) {
        self.group_member_update_inner(uid, update);
    }

    fn group_member_update_from_media(&mut self, uid: &str, update: GroupMember) {
        self.group_member_update_inner(uid, update);
    }

    /// Resolve an SFU UID to the sole still-ringing invitee, matching the legacy
    /// group engine. This is intentionally limited to a one-invitee call: with
    /// multiple invitees there is no safe positional identity mapping.
    fn group_member_for_sfu_uid(&self, uid: &str) -> Option<GroupMember> {
        let group = self.group.as_ref()?;
        if let Some(member) = group.members.get(uid) {
            return Some(member.clone());
        }
        if let Ok(uid) = uid.parse::<u32>() {
            if let Some(member) = group.invite_by_uid.get(&uid) {
                return Some(member.clone());
            }
        }
        if group.role != GroupRole::Caller
            || group.invited.len() != 1
            || group.member_id_aliases.contains_key(&group.invited[0])
            || group.invited[0] == uid
        {
            return None;
        }
        group
            .members
            .get(&group.invited[0])
            .filter(|member| matches!(member.state.as_str(), "calling" | "ringing"))
            .cloned()
    }

    fn group_member_update_inner(&mut self, uid: &str, mut update: GroupMember) {
        let Some((joined, rekeyed, request_video_uid)) =
            self.apply_group_member_update(uid, &mut update)
        else {
            return;
        };
        if rekeyed {
            self.group_debug("single-invitee-rekeyed");
        }
        if let Some(uid) = request_video_uid {
            if let Some(media) = self.media.as_ref() {
                if let Err(error) = media.request_group_video(uid) {
                    Self::log(&format!("group video subscribe for {uid} failed: {error}"));
                }
                // Ask for an IDR right away: the SFU may drop the first one
                // because the decoder was not subscribed yet, and the
                // periodic refresh is up to 2 s away.
                if let Err(error) = media.request_peer_keyframe(Some(uid)) {
                    Self::log(&format!(
                        "group peer keyframe request for {uid} failed: {error}"
                    ));
                }
            }
        }
        if joined {
            if let Some(group) = self.group.as_mut() {
                group.flags.answered = true;
                group.deadline = None;
                group.camera_state_reassert_at = Some(Instant::now() + Duration::from_secs(2));
            }
            // Do not request remote video here. The legacy engine waited until
            // the first valid video RTP source arrived before sending VidQualReq.
            self.group_broadcast(12098);
        }
        self.group_update_status();
    }

    /// Legacy `_groupMember()` moved the only outstanding invitee to the newly
    /// observed SFU UID. Zalo group controls in live calls use that UID in
    /// fromId/userId, not the original invited account ID.
    fn rekey_single_invitee(
        group: &mut GroupCall,
        uid: &str,
        update: &mut GroupMember,
        media_uid: Option<u32>,
    ) -> bool {
        if group.role != GroupRole::Caller
            || group.invited.len() != 1
            || group.members.contains_key(uid)
            || group.member_id_aliases.contains_key(&group.invited[0])
            || media_uid.is_none()
        {
            return false;
        }
        let invite_id = group.invited[0].clone();
        if invite_id == uid {
            return false;
        }
        let Some(invitee) = group.members.remove(&invite_id) else {
            return false;
        };
        if !matches!(invitee.state.as_str(), "calling" | "ringing") {
            group.members.insert(invite_id, invitee);
            return false;
        }
        if update.name.is_empty() {
            update.name.clone_from(&invitee.name);
        }
        if update.avatar.is_empty() {
            update.avatar = invitee.avatar;
        }
        group
            .member_id_aliases
            .insert(invite_id.clone(), uid.to_owned());
        group.pending_member_ids.retain(|id| id != &invite_id);
        group
            .pending_sfu_uids
            .retain(|pending| Some(*pending) != media_uid);
        if let Some(media_uid) = media_uid {
            group.observed_sfu_uids.insert(media_uid);
        }
        true
    }

    /// Returns `(joined, rekeyed, video_uid)`; `None` means the update was
    /// stale, self-referential, or arrived after the room finished.
    fn apply_group_member_update(
        &mut self,
        uid: &str,
        update: &mut GroupMember,
    ) -> Option<(bool, bool, Option<u32>)> {
        let mut uid = uid.to_owned();
        let group = self.group.as_mut()?;
        // Setup failed/late teardown already owns the lifecycle. A stale
        // media or roster join must not clear the failure deadline and
        // leave the window stuck in the failed state forever.
        if matches!(group.phase, GroupPhase::Failed | GroupPhase::Ended) {
            return None;
        }
        // A late roster/audio update can still name the invite placeholder
        // after 12433 mapped it to an SFU UID. Write to the mapped entry,
        // never resurrect the placeholder as a second tile.
        if let Some(mapped) = group.member_id_aliases.get(&uid) {
            let mapped = mapped.clone();
            // A stale invite-placeholder update must not downgrade the
            // mapped member from in-call back to ringing.
            if matches!(update.state.as_str(), "calling" | "ringing")
                && group
                    .members
                    .get(&mapped)
                    .is_some_and(|member| member.state == "incall")
            {
                return None;
            }
            uid = mapped;
        }
        let media_uid = uid.parse::<u32>().ok();
        if uid == group.local_uid.to_string()
            || media_uid == Some(group.share_screen_id)
            || media_uid == Some(0)
        {
            return None;
        }

        let mut rekeyed = Self::rekey_single_invitee(group, &uid, update, media_uid);
        if fold_aliased_invite(group, &uid, update) {
            rekeyed = true;
        }

        let previous = group.members.get(&uid).map(|member| member.state.clone());

        // State-only roster/audio events must retain identity metadata.
        if let Some(existing) = group.members.get(&uid) {
            if update.name.is_empty() {
                update.name.clone_from(&existing.name);
            }
            if update.avatar.is_empty() {
                update.avatar.clone_from(&existing.avatar);
            }
        }
        if update.state == "left" {
            group.pending_member_ids.retain(|id| id != &uid);
            if let Some(media_uid) = media_uid {
                group
                    .pending_sfu_uids
                    .retain(|pending| *pending != media_uid);
                group.observed_sfu_uids.remove(&media_uid);
            }
        }
        let member_state = update.state.clone();
        let timed_out_key = uid.clone();
        group.members.insert(uid.clone(), update.clone());
        if member_state == "disconnected" {
            group
                .disconnected_since
                .entry(timed_out_key)
                .or_insert_with(Instant::now);
        } else {
            group.disconnected_since.remove(&timed_out_key);
        }
        let joined = group
            .members
            .get(&uid)
            .is_some_and(|member| member.state == "incall")
            && previous.as_deref() != Some("incall");
        let request_video_uid = media_uid.filter(|_| {
            group.phase == GroupPhase::Connected
                && group
                    .members
                    .get(&uid)
                    .is_some_and(|member| member.state == "incall" && !member.cam_off)
        });
        Some((joined, rekeyed, request_video_uid))
    }

    /// Remember a real Zalo participant joining under their long account ID.
    /// The SFU uses a separate u32 SSRC; pair identities only when both sides
    /// have independently announced a join, preserving event order.
    fn group_note_zalo_member_join(&mut self, zalo_id: &str) {
        let Some(group) = self.group.as_mut() else {
            return;
        };
        if group.role != GroupRole::Caller
            || zalo_id.is_empty()
            || zalo_id.parse::<u32>().is_ok()
            || !group.invited.iter().any(|id| id == zalo_id)
            || group.member_id_aliases.contains_key(zalo_id)
            || group
                .members
                .get(zalo_id)
                .is_none_or(|member| member.state != "incall")
        {
            return;
        }
        if !group.pending_member_ids.iter().any(|id| id == zalo_id) {
            group.pending_member_ids.push_back(zalo_id.to_owned());
        }
        self.group_debug("zalo-member-joined");
        self.group_pair_unique_observed_member();
    }

    /// Remember a media source independently of roster delivery. A single
    /// unresolved Zalo invitee plus a single unresolved SFU source is an
    /// unambiguous one-to-one match, regardless of which side arrived first.
    fn group_note_sfu_member_media(&mut self, sfu_uid: u32) {
        if let Some(group) = self.group.as_mut() {
            if group.role != GroupRole::Caller
                || sfu_uid == 0
                || sfu_uid == group.local_uid
                || sfu_uid == group.share_screen_id
            {
                return;
            }
            group.observed_sfu_uids.insert(sfu_uid);
        }
        let tag = self
            .group
            .as_ref()
            .map_or_default(|group| Self::group_debug_uid(group, sfu_uid));
        self.group_debug(&format!("media-source {tag}"));
        self.group_pair_unique_observed_member();
    }

    /// A group state broadcast can carry both identities: userId is the
    /// participant's SFU UID, while fromId may be their long Zalo account ID.
    /// This explicit pair is authoritative and takes precedence over roster order.
    fn group_map_zalo_member_to_sfu_uid(&mut self, zalo_id: &str, sfu_uid: u32) {
        let mapped = {
            let Some(group) = self.group.as_mut() else {
                return;
            };
            if group.role != GroupRole::Caller
                || sfu_uid == 0
                || sfu_uid == group.local_uid
                || sfu_uid == group.share_screen_id
                || group.member_id_aliases.contains_key(zalo_id)
                || !group.invited.iter().any(|id| id == zalo_id)
            {
                return;
            }
            let Some(mut invitee) = group.members.remove(zalo_id) else {
                return;
            };
            let sfu_key = sfu_uid.to_string();
            if let Some(existing) = group.members.remove(&sfu_key) {
                if invitee.name.is_empty() {
                    invitee.name = existing.name;
                }
                if invitee.avatar.is_empty() {
                    invitee.avatar = existing.avatar;
                }
                if existing.state == "incall" {
                    invitee.state = "incall".into();
                }
                if !existing.cam_off {
                    invitee.cam_off = false;
                }
                invitee.muted |= existing.muted;
            }
            if invitee.state == "incall" {
                group.flags.answered = true;
                group.deadline = None;
            }
            group
                .member_id_aliases
                .insert(zalo_id.to_owned(), sfu_key.clone());
            group.members.insert(sfu_key, invitee);
            group.pending_member_ids.retain(|id| id != zalo_id);
            group.pending_sfu_uids.retain(|uid| *uid != sfu_uid);
            group.observed_sfu_uids.insert(sfu_uid);
            true
        };
        if mapped {
            Self::log(&format!(
                "group mapped Zalo participant {zalo_id} to explicit SFU UID {sfu_uid}"
            ));
            if let Some(group) = self.group.as_mut() {
                if group.phase == GroupPhase::Connected {
                    group.camera_state_reassert_at = Some(Instant::now() + Duration::from_secs(2));
                }
            }
            self.group_broadcast(12098);
            self.group_update_status();
        }
    }

    fn group_pair_unique_observed_member(&mut self) {
        self.group_debug("pair-check");
        let candidate = self.group.as_ref().and_then(|group| {
            if group.role != GroupRole::Caller || group.pending_member_ids.len() != 1 {
                return None;
            }
            let mut candidates = group.observed_sfu_uids.iter().copied().filter(|uid| {
                let key = uid.to_string();
                *uid != group.local_uid
                    && *uid != group.share_screen_id
                    && !group
                        .member_id_aliases
                        .values()
                        .any(|mapped_uid| mapped_uid == &key)
                    && !group.invited.iter().any(|id| id == &key)
            });
            let only = candidates.next()?;
            candidates.next().is_none().then_some(only)
        });
        if let Some(sfu_uid) = candidate {
            let tag = self
                .group
                .as_ref()
                .map_or_default(|group| Self::group_debug_uid(group, sfu_uid));
            self.group_debug(&format!("pair-unique-candidate {tag}"));
            if let Some(group) = self.group.as_mut() {
                group.pending_sfu_uids.clear();
                group.pending_sfu_uids.push_back(sfu_uid);
            }
            self.group_pair_pending_member_ids();
        }
    }

    /// Pair only a single unresolved invitee with a single unresolved SFU
    /// source. Multiple entries have no documented positional correspondence.
    fn group_pair_pending_member_ids(&mut self) {
        let mut mapped_uids = Vec::new();
        if let Some(group) = self.group.as_mut() {
            if group.role != GroupRole::Caller
                || group.pending_member_ids.len() != 1
                || group.pending_sfu_uids.len() != 1
            {
                return;
            }
            while let (Some(zalo_id), Some(sfu_uid)) = (
                group.pending_member_ids.front().cloned(),
                group.pending_sfu_uids.front().copied(),
            ) {
                group.pending_member_ids.pop_front();
                group.pending_sfu_uids.pop_front();
                if group.member_id_aliases.contains_key(&zalo_id) {
                    continue;
                }
                let Some(invitee) = group.members.remove(&zalo_id) else {
                    continue;
                };
                let sfu_key = sfu_uid.to_string();
                let existing_sfu = group.members.remove(&sfu_key);
                let mut merged = invitee;
                if let Some(existing) = existing_sfu {
                    if merged.name.is_empty() {
                        merged.name = existing.name;
                    }
                    if merged.avatar.is_empty() {
                        merged.avatar = existing.avatar;
                    }
                    if existing.state == "incall" {
                        merged.state = "incall".into();
                    }
                    // A decoded video source is stronger evidence than the
                    // earlier signalling state; never regress it to camera-off.
                    if !existing.cam_off {
                        merged.cam_off = false;
                    }
                }
                if merged.state == "incall" {
                    group.flags.answered = true;
                    group.deadline = None;
                }
                group.member_id_aliases.insert(zalo_id, sfu_key.clone());
                group.members.insert(sfu_key, merged);
                mapped_uids.push(sfu_uid);
            }
        }
        if !mapped_uids.is_empty() {
            self.group_debug("identity-pair-applied");
            Self::log(&format!(
                "group mapped {} Zalo participant ID(s) to SFU media UID(s)",
                mapped_uids.len()
            ));
            if let Some(group) = self.group.as_mut() {
                if group.phase == GroupPhase::Connected {
                    group.camera_state_reassert_at = Some(Instant::now() + Duration::from_secs(2));
                }
            }
            self.group_broadcast(12098);
            self.group_update_status();
        }
    }

    fn on_early_audio(&mut self, phase: &'static str) {
        let current = self
            .call
            .as_ref()
            .and_then(|call| (call.role == CallRole::Caller).then_some(call.phase));
        if !matches!(current, Some(CallPhase::Ringing | CallPhase::Connecting)) {
            return;
        }
        match phase {
            "first" if current == Some(CallPhase::Ringing) => {
                if let Some(call) = self.call.as_mut() {
                    call.phase = CallPhase::Connecting;
                    call.deadline = None;
                }
                self.phase = CallPhase::Connecting;
                Self::log("early media received before answer; entering connecting phase");
                self.ui_state("connecting", "connecting");
            }
            "connect" => {
                Self::log("sustained early media received; connecting caller media");
                self.connect_caller(&Value::Null);
            }
            _ => {}
        }
    }

    fn on_group_media_event(&mut self, event: GroupMediaEvent) {
        match event {
            GroupMediaEvent::Roster(uids) => self.group_roster(uids),
            GroupMediaEvent::MemberLeft(uid, reason) => self.on_group_member_left(uid, reason),
            GroupMediaEvent::PeerEnd(reason) => {
                let status = if reason == 2 {
                    "groupKicked"
                } else {
                    "groupEnded"
                };
                Self::log(&format!("removed from group SFU room (reason {reason})"));
                self.group_finish(0, status, false);
            }
            GroupMediaEvent::ShareReady => {
                crate::zcall_debug!(
                    "[zcall-engine] group share transport ready; requesting screen keyframe"
                );
                if let Some(screen) = self.screen.as_ref() {
                    screen.request_keyframe();
                }
                // The first frame may already be parked; send it now instead
                // of waiting for the next engine tick.
                self.retry_pending_group_share();
            }
            GroupMediaEvent::ShareKeyframeRequested => {
                crate::zcall_debug!(
                    "[zcall-engine] group share keyframe requested; refreshing screen keyframe"
                );
                if let Some(screen) = self.screen.as_ref() {
                    screen.request_keyframe();
                }
            }
            GroupMediaEvent::LocalCameraRequested => {
                Self::log("group member requested local camera layer; refreshing keyframe");
                self.request_local_camera_keyframe_throttled();
            }
            GroupMediaEvent::LocalShareRequested => {
                Self::log("group member requested local screen layer; refreshing keyframe");
                if let Some(screen) = self.screen.as_ref() {
                    screen.request_keyframe();
                }
            }
            GroupMediaEvent::MemberVideo(uid) => self.on_group_member_video(uid),
            GroupMediaEvent::MemberAudio(uid) => self.on_group_member_audio(uid),
            GroupMediaEvent::AudioFault(kind) => self.on_audio_device_event(&kind, false),
            GroupMediaEvent::AudioRecovered(kind) => self.on_audio_device_event(&kind, true),
            GroupMediaEvent::NetworkStatus(state) => {
                let kind = self.call.as_ref().map_or("group", |call| {
                    if call.kind == 3 {
                        "video"
                    } else {
                        "voice"
                    }
                });
                Self::log(&format!("media network status kind={kind} state={state}"));
                self.ui_message(&json!({"type":"networkNotice","state":state}));
            }
            GroupMediaEvent::EarlyAudio(phase) => self.on_early_audio(phase),
            GroupMediaEvent::MemberSpeaking(uid, on) => {
                crate::zcall_debug!("[zcall-engine] member speaking uid={uid} on={on}");
                self.ui_message(&json!({"type":"speaking","uid":uid,"on":on}));
            }
            GroupMediaEvent::ShareFailed(reason) => {
                Self::log(&format!("group screen-share peer failed: {reason}"));
                self.stop_screen_capture();
                self.ui_message(&json!({"type":"screenError","message":reason}));
            }
        }
    }

    fn on_group_member_left(&mut self, uid: u32, reason: u8) {
        Self::log(&format!("group SFU member {uid} left (reason {reason})"));
        let update = self
            .group
            .as_ref()
            .and_then(|group| group.members.get(&uid.to_string()).cloned())
            .map_or(
                GroupMember {
                    name: String::new(),
                    avatar: String::new(),
                    state: "left".into(),
                    muted: false,
                    cam_off: true,
                },
                |mut member| {
                    member.state = "left".into();
                    member
                },
            );
        self.group_member_update_from_media(&uid.to_string(), update);
        self.group_update_status();
        self.group_check_empty();
    }

    fn on_group_member_video(&mut self, uid: u32) {
        crate::zcall_debug!("[zcall-engine] group member {uid} has video RTP");
        self.group_note_sfu_member_media(uid);
        let key = uid.to_string();
        let mut member = self.group_member_for_sfu_uid(&key).unwrap_or(GroupMember {
            name: String::new(),
            avatar: String::new(),
            state: "incall".into(),
            muted: false,
            cam_off: false,
        });
        // An RTP video source proves that this participant's camera is
        // transmitting, even before its 12098 camera-state broadcast.
        member.state = "incall".into();
        member.cam_off = false;
        self.group_member_update_from_media(&key, member);
        self.group_debug("video-member-applied");
        // Like the legacy _noteVideoMember(), request a layer only
        // after this source has delivered a valid video RTP packet.
        if let Some(media) = self.media.as_ref() {
            if let Err(error) = media.request_group_video(uid) {
                Self::log(&format!(
                    "group VidQualReq for video SSRC {uid} failed: {error}"
                ));
            }
            if let Err(error) = media.request_peer_keyframe(Some(uid)) {
                Self::log(&format!(
                    "group peer keyframe request for {uid} failed: {error}"
                ));
            }
        }
    }

    fn on_group_member_audio(&mut self, uid: u32) {
        crate::zcall_debug!("[zcall-engine] group member {uid} has audio RTP");
        self.group_note_sfu_member_media(uid);
        let key = uid.to_string();
        let update = self.group_member_for_sfu_uid(&key).map_or(
            GroupMember {
                name: String::new(),
                avatar: String::new(),
                state: "incall".into(),
                muted: false,
                cam_off: true,
            },
            |mut member| {
                member.state = "incall".into();
                member
            },
        );
        self.group_member_update_from_media(&key, update);
        self.group_debug("audio-member-applied");
    }

    fn group_roster(&mut self, uids: Vec<u32>) {
        let Some(group) = self.group.as_ref() else {
            return;
        };
        Self::log(&format!(
            "group roster received: {} uid(s) for call {}",
            uids.len(),
            group.call_id
        ));
        let local_uid = group.local_uid;
        let share_uid = group.share_screen_id;
        let mut seen = HashSet::new();
        let ordered = uids
            .into_iter()
            .filter(|uid| *uid != 0 && *uid != local_uid && *uid != share_uid && seen.insert(*uid))
            .collect::<Vec<_>>();
        let present = ordered.iter().copied().collect::<HashSet<_>>();
        let roster = ordered
            .iter()
            .map(|uid| Self::group_debug_uid(group, *uid))
            .collect::<Vec<_>>()
            .join(",");
        self.group_debug(&format!("roster local={local_uid} remote=[{roster}]"));

        // Record observed SFU members, but derive alias order only from this
        // ordered room snapshot, never from independently-timed camera/audio
        // packets. The snapshot also includes sources that made anonymous UI
        // tiles before ROOM_UPDATED was delivered.
        if let Some(group) = self.group.as_mut() {
            if group.role == GroupRole::Caller {
                group.observed_sfu_uids.clone_from(&present);
                group.pending_sfu_uids.clear();
                for uid in &ordered {
                    let key = uid.to_string();
                    let already_mapped = group
                        .member_id_aliases
                        .values()
                        .any(|mapped_uid| mapped_uid == &key);
                    let direct_invitee = group.invited.iter().any(|id| id == &key);
                    if !already_mapped && !direct_invitee {
                        group.pending_sfu_uids.push_back(*uid);
                    }
                }
            }
        }
        self.group_pair_pending_member_ids();

        for uid in ordered {
            let key = uid.to_string();
            let member = self.group_member_for_sfu_uid(&key).map_or(
                GroupMember {
                    name: String::new(),
                    avatar: String::new(),
                    state: "incall".into(),
                    muted: false,
                    cam_off: true,
                },
                |mut member| {
                    member.state = "incall".into();
                    member
                },
            );
            self.group_member_update_from_media(&key, member);
        }

        let mapped_uids = self.group.as_ref().map_or_default(|group| {
            group
                .member_id_aliases
                .values()
                .cloned()
                .collect::<HashSet<_>>()
        });
        let departed = self.group.as_ref().map_or_default(|group| {
            group
                .members
                .iter()
                .filter(|(uid, member)| {
                    let active = member.state == "incall"
                        || (matches!(member.state.as_str(), "ringing" | "calling")
                            && mapped_uids.contains(*uid));
                    active && uid.parse::<u32>().is_ok_and(|uid| !present.contains(&uid))
                })
                .map(|(uid, member)| (uid.clone(), member.clone()))
                .collect::<Vec<_>>()
        });
        for (uid, mut member) in departed {
            member.state = "left".into();
            self.group_member_update_from_media(&uid, member);
        }
        self.group_debug("roster-applied");
        self.group_update_status();
        self.group_check_empty();
    }

    fn group_set_local_mute(&mut self, muted: bool) {
        let changed = self
            .group
            .as_ref()
            .is_some_and(|group| group.audio.muted != muted);
        if !changed {
            return;
        }
        if let Some(group) = self.group.as_mut() {
            group.audio.muted = muted;
        }
        if let Some(media) = self.media.as_ref() {
            media.set_mute(muted);
        }
        self.group_update_status();
        Self::log(&format!("group mute state set by the room: muted={muted}"));
    }

    fn group_control(&mut self, act: &str, data: &Value) {
        if act == "group_request" {
            self.group_incoming(data);
            return;
        }
        if matches!(
            act,
            "group_share_screen" | "group_sharescreen" | "group_share"
        ) {
            self.group_share_response(data);
            return;
        }
        let id = number_at(data, "id").or_else(|| number_at(data, "callId"));
        let (phase, host_call, actor) = {
            let Some(group) = self.group.as_ref() else {
                return;
            };
            if id.is_some_and(|id| u32::try_from(id).ok() != Some(group.call_id)) {
                return;
            }
            (
                group.phase,
                group.host_call,
                resolve_group_control_actor(group, data),
            )
        };
        if self.handle_group_control_termination(act, phase, host_call, &actor) {
            return;
        }
        if actor.who_is_local {
            self.handle_local_group_control(act, data);
            return;
        }
        if actor.who_is_zero {
            return;
        }
        self.apply_group_control_member(act, data, actor);
    }

    fn handle_local_group_control(&mut self, act: &str, data: &Value) {
        // A host-forced mute arrives as a targeted broadcast/state update.
        if act == "group_broadcast" {
            if number_at(data, "callState") == Some(4) {
                self.group_finish(0, "groupKicked", false);
                return;
            }
            if let Some(audio) = number_at(data, "audioState") {
                self.group_set_local_mute(audio == 1);
            }
        } else if act == "group_mute" {
            self.group_set_local_mute(true);
        } else if act == "group_unmute" {
            self.group_set_local_mute(false);
        }
    }

    fn apply_group_control_member(&mut self, act: &str, data: &Value, actor: GroupControlActor) {
        if self.group.is_none() {
            return;
        }
        let GroupControlActor {
            user_tag,
            from_tag,
            invited_zalo_id,
            explicit_sfu_uid,
            who_key: key,
            who_uid,
            ..
        } = actor;
        let current = self.group_member_for_sfu_uid(&key).unwrap_or(GroupMember {
            name: String::new(),
            avatar: String::new(),
            state: "ringing".into(),
            muted: false,
            cam_off: true,
        });
        if act == "group_ring_ring" && current.state == "incall" {
            return;
        }
        let camera_was_off = current.cam_off;
        let Some(next) = group_member_control_state(act, data, current) else {
            return;
        };
        let joined = next.state == "incall";
        let camera_became_on =
            act == "group_broadcast" && who_uid != 0 && camera_was_off && !next.cam_off;
        let selected = self.group.as_ref().map_or_else(
            || "missing".into(),
            |group| Self::group_debug_field(group, &key),
        );
        self.group_debug(&format!(
            "control act={act} userId={user_tag} fromId={from_tag} selected={selected} callState={:?} audioState={:?} videoState={:?} joined={joined} explicit_uid={:?}",
            number_at(data, "callState"),
            number_at(data, "audioState"),
            number_at(data, "videoState"),
            explicit_sfu_uid
        ));
        let left = next.state == "left";
        self.group_member_update(&key, next);
        if camera_became_on {
            if let Some(media) = self.media.as_ref() {
                // Some SFUs drop a member's camera subscription when a share
                // starts. A camera-on state transition must re-open it at once.
                media.forget_group_video(who_uid);
                if let Err(error) = media.request_group_video(who_uid) {
                    Self::log(&format!(
                        "group camera-on subscribe {who_uid} failed: {error}"
                    ));
                }
            }
        }
        if left {
            self.group_clear_remote_share(who_uid);
            self.group_check_empty();
        }
        if let (Some(zalo_id), Some(sfu_uid)) = (invited_zalo_id.as_deref(), explicit_sfu_uid) {
            self.group_map_zalo_member_to_sfu_uid(zalo_id, sfu_uid);
        } else if joined && who_uid == 0 {
            self.group_note_zalo_member_join(&key);
            self.group_update_status();
        }
    }

    fn handle_group_control_termination(
        &mut self,
        act: &str,
        phase: GroupPhase,
        host_call: u32,
        actor: &GroupControlActor,
    ) -> bool {
        crate::zcall_debug!(
            "[zcall-engine] group control termination check: act={act}, phase={phase:?}"
        );
        if act == "group_end_call" || act == "group_cancel" {
            if phase == GroupPhase::Incoming
                && (actor.who_is_zero || actor.who_uid == host_call || actor.who_is_local)
            {
                self.group_finish(0, "groupEnded", false);
            } else if actor.who_is_local {
                self.group_finish(
                    if phase == GroupPhase::Connected {
                        50
                    } else {
                        0
                    },
                    "groupEnded",
                    false,
                );
            } else if actor.who_is_zero || actor.who_uid == host_call {
                // The host ended the room: every member's call ends.
                self.group_finish(
                    if phase == GroupPhase::Connected {
                        50
                    } else {
                        0
                    },
                    "groupEnded",
                    false,
                );
            } else {
                if let Some(group) = self.group.as_mut() {
                    group.pending_member_ids.retain(|id| id != &actor.who_key);
                    if let Some(member) = group.members.get_mut(&actor.who_key) {
                        member.state = "left".into();
                    }
                }
                self.group_update_status();
                self.group_check_empty();
            }
            return true;
        }
        if act == "group_answer"
            && phase == GroupPhase::Incoming
            && (actor.who_is_zero || actor.who_is_local)
        {
            self.group_finish(0, "groupEnded", false);
            return true;
        }
        if matches!(
            act,
            "group_kick" | "group_kicked" | "group_remove" | "group_removed"
        ) {
            if actor.who_is_local || actor.who_is_zero {
                self.group_finish(0, "groupKicked", false);
            } else if let Some(group) = self.group.as_mut() {
                if let Some(member) = group.members.get_mut(&actor.who_key) {
                    member.state = "left".into();
                }
                self.group_update_status();
                self.group_clear_remote_share(actor.who_uid);
            }
            return true;
        }
        false
    }

    fn group_incoming(&mut self, data: &Value) {
        if self.call.is_some() || self.group.is_some() {
            self.reject_busy_group(data);
            return;
        }
        let Some(incoming_id) = number_at(data, "id").and_then(|id| u32::try_from(id).ok()) else {
            Self::log("ignoring incoming group call with missing or invalid id");
            return;
        };
        if self.last_ended_call == Some(incoming_id) {
            Self::log("late group invite for an ended call; ignored");
            return;
        }
        let call_type = u8::from(number_at(data, "callType") == Some(1));
        let local_uid = number_at(data, "receiverId")
            .and_then(|value| u32::try_from(value).ok())
            .unwrap_or(0);
        let host_call = number_at(data, "hostCall")
            .and_then(|value| u32::try_from(value).ok())
            .unwrap_or(0);
        if local_uid == 0 || host_call == 0 {
            Self::log("ignoring incoming group call without receiverId or hostCall");
            return;
        }
        let group = build_incoming_group(
            data,
            incoming_id,
            local_uid,
            host_call,
            call_type,
            &self.config,
        );
        let call_id = group.call_id;
        let session = group.sess_id.clone();
        Self::log(&format!(
            "incoming group call {call_id}: group={}, local_uid={local_uid}, host_call={host_call}, type={call_type}, members={}, servers={}, session={}, ping_interval={}ms",
            crate::logging::redact(&group.group_id_str),
            group.members.len(),
            group.servers.len(),
            crate::logging::redact(&group.sess_id),
            group.ping_interval.as_millis()
        ));
        let host_name = group
            .members
            .get(&host_call.to_string())
            .map(|m| m.name.clone())
            .or_else(|| string_at(data, "Dname"))
            .unwrap_or_default();
        self.group = Some(group);
        self.phase = CallPhase::Incoming;
        if self.group.as_ref().is_some_and(|group| {
            group.max_users > 0 && Self::group_active_users(group) > group.max_users as usize
        }) {
            self.group_notice("groupFull");
            self.group_reject("full");
            return;
        }
        if crate::devices::should_block_incoming() {
            Self::log(
                "rejecting incoming group call because required audio devices are unavailable",
            );
            self.group_reject("no-device");
            return;
        }
        self.emit(json!({"type":"update","command":"callState","data":{"state":"incall"}}));
        self.emit(json!({
            "type":"sendSignal","command":12439,"data":{
                "calleeId":local_uid,
                "callId":call_id,
                "callType":call_type,
                "data":json_cpp(&json!({"callType":call_type,"extraData":"","status":1})),
                "hostCall":host_call,
                "partners":json_cpp(&json!(Self::group_partner_list(
                    self.group.as_ref().expect("incoming group call")
                ))),
                "session":session,"status":1
            }
        }));
        self.ui_message(&json!({
            "type":"state","phase":"incoming","statusCode":"incomingGroupInvite",
            "name":self.group.as_ref().unwrap().title,"avatar":self.group.as_ref().unwrap().avatar,
            "video":call_type == 1,"group":true,"inviter":host_name,
            "selfAvatar":string_at(&self.local,"avatar").unwrap_or_default()
        }));
    }

    /// Room invitation while already in a call: refuse it so the host's
    /// request ends instead of ringing until its timeout.
    fn reject_busy_group(&mut self, data: &Value) {
        let Some(call_id) = number_at(data, "id")
            .and_then(|id| u32::try_from(id).ok())
            .filter(|id| *id != 0)
        else {
            Self::log("incoming group call while busy; ignored");
            return;
        };
        let host_call = number_at(data, "hostCall").unwrap_or(0).max(0);
        let call_type = i32::from(number_at(data, "callType") == Some(1));
        let callee_id = number_at(data, "receiverId").unwrap_or(0).max(0);
        let partners = data
            .get("partnerInfo")
            .and_then(Value::as_array)
            .map_or_default(|items| {
                items
                    .iter()
                    .map(|item| value_string(item.get("userId")))
                    .filter(|id| !id.is_empty())
                    .collect::<Vec<_>>()
            });
        self.emit(json!({
            "type":"sendSignal","command":12436,"data":{
                "calleeId":callee_id,
                "callId":call_id,
                "callType":call_type,
                "data":json_cpp(&json!({"callType":call_type,"status":2})),
                "hostCall":host_call,
                "partners":json_cpp(&json!(partners)),
                "status":2
            }
        }));
        Self::log(&format!("incoming group call {call_id} rejected: busy"));
    }

    fn tick_group_share_timeout(&mut self) {
        // The share was announced but the room never answered with a share UID
        // (lost signal). Stop the stream instead of encoding into nothing.
        let unanswered = self.group.as_ref().is_some_and(|group| {
            group.flags.sharing_screen
                && group.share_screen_id == 0
                && group
                    .share_requested_at
                    .is_some_and(|at| at.elapsed() >= GROUP_SHARE_ALLOCATION_TIMEOUT)
        });
        if unanswered {
            Self::log("group share signal was not answered; stopping screen capture");
            let request_id = self.screen_request_id.clone();
            self.stop_screen_capture();
            self.ui_message(&json!({
                "type":"screenError",
                "message":"Screen share was not accepted by the call",
                "requestId":request_id
            }));
            return;
        }
        // SFU media stops when the sharer's capture ends; 10s is the same
        // stall window used for a live video stream.
        let stale_owner = self.group.as_ref().and_then(|group| {
            if group.flags.sharing_screen || group.share_screen_id == 0 {
                return None;
            }
            let last = group.share_last_frame_at?;
            (Instant::now().duration_since(last) >= Duration::from_secs(10))
                .then_some(group.share_owner)
        });
        if let Some(owner) = stale_owner {
            Self::log("remote screen share stopped producing frames");
            self.group_clear_remote_share(owner);
        }
    }

    fn tick_group_disconnects(&mut self) {
        let expired = self.group.as_ref().map_or_else(Vec::new, |group| {
            if group.phase != GroupPhase::Connected {
                return Vec::new();
            }
            let now = Instant::now();
            group
                .disconnected_since
                .iter()
                .filter(|(_, since)| now.duration_since(**since) >= Duration::from_secs(30))
                .map(|(key, _)| key.clone())
                .collect()
        });
        if expired.is_empty() {
            return;
        }
        for key in expired {
            if let Some(group) = self.group.as_mut() {
                group.disconnected_since.remove(&key);
                if let Some(member) = group.members.get_mut(&key) {
                    if member.state == "disconnected" {
                        member.state = "left".into();
                    }
                }
            }
        }
        self.group_update_status();
        self.group_check_empty();
    }

    fn group_clear_remote_share(&mut self, owner_uid: u32) {
        let share_uid = {
            let Some(group) = self.group.as_ref() else {
                return;
            };
            if group.flags.sharing_screen || group.share_owner != owner_uid {
                return;
            }
            group.share_screen_id
        };
        if let Some(group) = self.group.as_mut() {
            group.share_screen_id = 0;
            group.share_owner = 0;
            group.share_name.clear();
            group.share_avatar.clear();
            group.share_last_frame_at = None;
        }
        if let Some(media) = self.media.as_ref() {
            media.set_group_share_remote_uid(0);
            media.forget_group_video(share_uid);
        }
        self.group_update_status();
    }

    fn group_check_empty(&mut self) {
        let Some((empty, answered)) = self.group.as_ref().map(|group| {
            (
                group.connected()
                    && !group.members.iter().any(|(uid, member)| {
                        uid.parse::<u32>().ok() != Some(group.share_screen_id)
                            && matches!(member.state.as_str(), "incall" | "ringing" | "calling")
                    }),
                group.flags.answered,
            )
        }) else {
            return;
        };
        if empty {
            // If no invitee ever joined, this is an unanswered outgoing room,
            // not a call that simply became empty after being connected.
            self.group_hangup(if answered { "alone" } else { "no-answer" });
        }
    }

    fn on_control(&mut self, act: &str, data: &Value) {
        crate::zcall_debug!(
            "[zcall-engine] control act={act} call_phase={:?} group_phase={:?}",
            self.call.as_ref().map(|call| call.phase),
            self.group.as_ref().map(|group| group.phase)
        );
        let payload = data.get("data").cloned().unwrap_or_else(|| json!({}));
        // Zalo adds inCallStatus when its own call state says a call is up.
        // The helper can lose that state across a restart; trust Zalo and
        // answer the new offer busy instead of opening a second call.
        let zalo_busy = data
            .get("inCallStatus")
            .is_some_and(|value| !value.is_null());
        if act.starts_with("group_") {
            if act == "group_request" && zalo_busy {
                Self::log("Zalo is already in a call; rejecting incoming group call as busy");
                self.reject_busy_group(&payload);
                return;
            }
            self.group_control(act, &payload);
            return;
        }
        let call_id = payload
            .get("callId")
            .or_else(|| payload.get("id"))
            .or_else(|| data.get("callId"))
            .or_else(|| data.get("id"))
            .and_then(number_value)
            .and_then(|id| u32::try_from(id).ok());
        let current_id = self.call.as_ref().map(|call| call.id);
        match act {
            "request" => {
                if zalo_busy {
                    Self::log("Zalo is already in a call; rejecting incoming call as busy");
                    self.reject_busy_incoming(&payload);
                } else {
                    self.incoming_call(&payload);
                }
            }
            "ring_ring" => self.on_ring_ring(&payload, call_id, current_id),
            "answer" => self.on_answer_control(&payload, call_id, current_id),
            "end_call" | "cancel" | "reject" | "busy" => {
                self.on_end_control(act, call_id, current_id);
            }
            "onoff_camera" | "mute_audio" | "share_screen" => {
                self.on_peer_media_control(act, &payload, call_id, current_id);
            }
            _ => {}
        }
    }

    fn on_ring_ring(&mut self, data: &Value, call_id: Option<u32>, current_id: Option<u32>) {
        if call_id.is_some_and(|id| current_id != Some(id)) {
            Self::log("ignoring stale ring notification");
            return;
        }
        if let Some(media) = self.media.as_ref() {
            let phase = self
                .call
                .as_ref()
                .map_or_else(|| "none".into(), |call| format!("{:?}", call.phase));
            media.note_debug_event(&format!(
                "peer-control act=ring_ring phase={phase} audioState={:?} videoState={:?}",
                number_at(data, "audioState"),
                number_at(data, "videoState")
            ));
        }
        if let Some(call) = self.call.as_mut() {
            if call.role == CallRole::Caller
                && matches!(call.phase, CallPhase::Outgoing | CallPhase::Ringing)
            {
                call.phase = CallPhase::Ringing;
                // Start the ring window from the actual ring notification;
                // the 401 handshake may have happened several seconds earlier.
                call.deadline = Some(Instant::now() + RING_TIMEOUT);
                self.phase = CallPhase::Ringing;
                Self::log(&format!(
                    "outgoing call {} is ringing (peer audio={:?}, video={:?})",
                    call.id,
                    number_at(data, "audioState"),
                    number_at(data, "videoState")
                ));
                self.ui_state("outgoing", "ringing");
            }
        }
    }

    fn on_answer_control(&mut self, data: &Value, call_id: Option<u32>, current_id: Option<u32>) {
        if let Some(id) = call_id {
            self.last_ended_call = Some(id);
            if current_id.is_some_and(|current| current != id) {
                return;
            }
        }
        let Some(call) = self.call.as_ref() else {
            return;
        };
        if call.role == CallRole::Callee && call.phase == CallPhase::Incoming {
            Self::log("incoming call answered on another device");
            self.finish(0, None, false);
            return;
        }
        if call.role != CallRole::Caller || call.phase == CallPhase::InCall {
            return;
        }
        let params = parse_json_value(data.get("params"));
        let status = number_at(data, "status")
            .or_else(|| number_at(&params, "status"))
            .unwrap_or(0);
        if status != 0 {
            if status == 6 {
                Self::log(
                    "outgoing call timed out remotely (answer status 6); recording no-answer at 00:00",
                );
                let close_code = if call.phase == CallPhase::Outgoing {
                    "recipientUnreachable"
                } else {
                    "recipientNoAnswer"
                };
                // A timeout is not a caller cancel: no 405, or the server
                // records the call as "you cancelled" in the call message.
                self.finish(103, Some(close_code), true);
            } else {
                Self::log(&format!("peer declined call (status {status})"));
                let code = match status {
                    2 => "recipientBusy",
                    3 => "recipientDeclined",
                    _ => "recipientUnreachable",
                };
                self.finish(160, Some(code), true);
            }
            return;
        }
        self.connect_caller(&params);
    }

    fn on_end_control(&mut self, act: &str, call_id: Option<u32>, current_id: Option<u32>) {
        Self::log(&format!(
            "peer end control: act={act}, call_id={call_id:?}, active={current_id:?}"
        ));
        if call_id.is_some() && current_id.is_some() && call_id != current_id {
            return;
        }
        let Some(call) = self.call.as_ref() else {
            return;
        };
        let (phase, role) = (call.phase, call.role);
        if phase == CallPhase::InCall {
            self.peer_ended(act);
            return;
        }
        // Setup-phase end controls already carry the outcome: the caller must
        // log a rejected/busy call as 160, while a callee whose invite is
        // cancelled before answer owns the missed (103) entry.
        match (role, act) {
            (CallRole::Caller, "busy") => self.finish(160, Some("recipientBusy"), true),
            (CallRole::Caller, "reject") => self.finish(160, Some("recipientDeclined"), true),
            (CallRole::Callee, _) if phase == CallPhase::Incoming => {
                self.finish(103, Some("notPickup"), true);
            }
            _ => self.peer_ended(act),
        }
    }

    fn on_peer_media_control(
        &mut self,
        act: &str,
        data: &Value,
        call_id: Option<u32>,
        current_id: Option<u32>,
    ) {
        if call_id.is_some_and(|id| current_id != Some(id)) {
            Self::log("ignoring peer media-state notification for another call");
            return;
        }
        let params = parse_json_value(data.get("params"));
        let kind = number_at(&params, "type")
            .or_else(|| number_at(&params, "status"))
            .unwrap_or(0);
        let phase = self
            .call
            .as_ref()
            .map_or_else(|| "none".into(), |call| format!("{:?}", call.phase));
        if let Some(media) = self.media.as_ref() {
            media.note_debug_event(&format!(
                "peer-control act={act} phase={phase} value={kind}"
            ));
        }
        if let Some(call) = self.call.as_mut() {
            match act {
                "onoff_camera" => call.peer_media.camera_off = kind == 0,
                "mute_audio" => call.peer_media.muted = kind == 1,
                _ => call.peer_media.sharing = kind == 1,
            }
            self.ui_peer_state();
        }
    }

    /// Busy: end the caller's request instead of ringing silently until its
    /// timeout (spec: a busy peer ends the call early).
    fn reject_busy_incoming(&mut self, data: &Value) {
        let Some(call_id) = number_at(data, "callId")
            .and_then(|id| u32::try_from(id).ok())
            .filter(|id| *id != 0)
        else {
            Self::log("incoming call while busy; ignored");
            return;
        };
        let caller = string_at(data, "uidN");
        let session = string_at(data, "session").unwrap_or_default();
        self.emit(json!({"type":"sendSignal","command":402,"data":{
            "callId":call_id,
            "callerId":caller,
            "codec":EMPTY_CODEC,
            "extendData":json_cpp(&json!({})),
            "rtcpAddress":"",
            "rtpAddress":"",
            "session":session,
            "status":2
        }}));
        Self::log(&format!("incoming call {call_id} rejected: busy"));
    }

    fn incoming_call(&mut self, data: &Value) {
        if self.call.is_some() || self.group.is_some() {
            self.reject_busy_incoming(data);
            return;
        }
        let Some(call_id) = number_at(data, "callId").and_then(|id| u32::try_from(id).ok()) else {
            Self::log("ignoring incoming call with missing or invalid callId");
            return;
        };
        if self.last_ended_call == Some(call_id) {
            Self::log("late incoming event for ended call; ignored");
            return;
        }
        let params = parse_json_value(data.get("params"));
        let extend = parse_json_value(params.get("extendData"));
        let servers = incoming_server_candidates(&extend, data);
        let server = servers.first().cloned().unwrap_or_else(|| json!({}));
        let raw_call_type = number_at(&extend, "callType");
        let call_type = if raw_call_type == Some(1) { 3 } else { 1 };
        Self::log(&format!("incoming call type map: extendData.callType={raw_call_type:?} -> internal.call_type={call_type} (1=video, otherwise voice)"));
        let p2p_candidates = parse_p2p_candidates(extend.get("p2p"));
        let media_config = parse_json_value(
            params
                .get("zrtc_config")
                .or_else(|| params.get("zrtcConfig")),
        );
        let media_config = self.config.effective(&media_config);
        let peer_id = string_at(data, "uidN")
            .or_else(|| data.get("uidN").map(|v| value_string(Some(v))))
            .unwrap_or_default();
        let peer_media_uid = number_at(data, "uidFrom")
            .and_then(|value| u32::try_from(value).ok())
            .unwrap_or(0);
        let local_uid = number_at(data, "uidTo")
            .and_then(|value| u32::try_from(value).ok())
            .unwrap_or(0);
        let peer_name = string_at(&params, "Dname").unwrap_or_default();
        let avatar = string_at(&params, "avatar").unwrap_or_default();
        let sess = string_at(data, "session")
            .or_else(|| string_at(&params, "sessId"))
            .unwrap_or_default();
        self.call = Some(Call {
            role: CallRole::Callee,
            phase: CallPhase::Incoming,
            id: call_id,
            peer_id: peer_id.clone(),
            peer_uid: peer_media_uid,
            local_uid,
            peer_name,
            avatar,
            kind: call_type,
            session_id: sess,
            server: Some(server.clone()),
            servers,
            p2p_candidates,
            media_config,
            deadline: Some(Instant::now() + RING_TIMEOUT),
            started_at: None,
            audio: CallAudioFlags::default(),
            camera: CallCameraFlags::default(),
            camera_state_reassert_at: None,
            peer_media: PeerMediaFlags::default(),
        });
        self.phase = CallPhase::Incoming;
        if crate::devices::should_block_incoming() {
            Self::log("rejecting incoming call because required audio devices are unavailable");
            self.reject_call("no-device");
            return;
        }
        self.emit(json!({"type":"update","command":"callState","data":{"state":"incall"}}));
        self.emit(json!({"type":"request","command":"getAliasName","data":{"noisedId":peer_id}}));
        self.emit(
            json!({"type":"sendSignal","command":407,"data":{"callId":call_id,"callerId":peer_id}}),
        );
        self.ui_state(
            "incoming",
            if call_type == 3 {
                "incomingVideo"
            } else {
                "incomingVoice"
            },
        );
        Self::log(&format!("incoming call {call_id}"));
    }

    fn on_recv_signal(&mut self, command: &Value, data: &Value) {
        match value_string(Some(command)).as_str() {
            "401" => self.caller_init_answer(data),
            "12433" => self.group_request_answered(data),
            "12434" => self.group_invitees(data),
            "12435" => self.group_add_user_answered(data),
            "12445" => self.group_state_updated(data),
            "12044" => {
                if self.group.as_ref().is_some_and(|group| {
                    number_at(data, "callId")
                        .is_some_and(|id| u32::try_from(id).ok() != Some(group.call_id))
                }) {
                    Self::log("ignoring stale group screen-share response");
                    return;
                }
                self.group_share_response(data);
            }
            "12098" => {
                // Some servers confirm the share UID in the group broadcast
                // instead of echoing 12044 back to the helper.
                if deep_number_at(data, "shareScreenId").is_some() {
                    self.group_share_response(data);
                }
            }
            "12097" => self.group_ping_response(data),
            "405" | "409" => {
                let Some(current_id) = self.call.as_ref().map(|call| call.id) else {
                    return;
                };
                let signal_id = number_at(data, "callId")
                    .or_else(|| number_at(data, "id"))
                    .and_then(|value| u32::try_from(value).ok());
                if signal_id != Some(current_id) {
                    Self::log(&format!(
                        "ignoring stale/unmatched recvSignal {command} for call {signal_id:?}; active call is {current_id}"
                    ));
                    return;
                }
                if self.call.as_ref().is_some_and(|call| {
                    call.role == CallRole::Callee && call.phase == CallPhase::Incoming
                }) {
                    // A caller cancel before answer is a missed incoming call.
                    self.finish(103, Some("notPickup"), true);
                } else {
                    self.peer_ended("server-end");
                }
            }
            "402" | "408" | "416" | "406" | "12006" | "12064" | "12043" | "12056" | "12436"
            | "12437" | "12438" | "12439" | "12446" | "12447" => {}
            "407" => {
                // The callee sends 407 when its phone starts ringing. The
                // caller's 401 already opens the ring window, but honoring
                // 407 keeps the UI/state machine aligned with the original.
                let current_id = self.call.as_ref().map(|call| call.id);
                let signal_id = number_at(data, "callId")
                    .or_else(|| number_at(data, "id"))
                    .and_then(|value| u32::try_from(value).ok());
                self.on_ring_ring(data, signal_id, current_id);
            }
            other => Self::log(&format!("unhandled recvSignal {other}")),
        }
    }

    fn caller_init_answer(&mut self, data: &Value) {
        if !self.call.as_ref().is_some_and(|call| {
            call.role == CallRole::Caller
                && matches!(call.phase, CallPhase::Outgoing | CallPhase::Ringing)
        }) {
            return;
        }
        let Some(current_id) = self.call.as_ref().map(|call| call.id) else {
            return;
        };
        if let Some(response_id) = number_at(data, "callId")
            .or_else(|| number_at(data, "id"))
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value != 0)
        {
            if response_id != current_id {
                Self::log(&format!(
                    "ignoring stale 401 response for call {response_id}; active call is {current_id}"
                ));
                return;
            }
        }
        let Some(answer) = self.apply_caller_answer(data) else {
            return;
        };
        let Some(server) = self.prepare_caller_media(&answer) else {
            self.ui_status("serverUnreachable", None);
            self.hangup("no-server");
            return;
        };
        if let Some(call) = self.call.as_mut() {
            call.server = Some(server.clone());
        }
        // Start receive-only RTP before the callee answers. The shared media
        // workers are upgraded to full duplex when connect_caller() runs.
        if let Some(media) = self.media.as_ref() {
            media.start_with_audio(false);
        }
        self.send_416(&answer, &server);
        // The request succeeded and the invite is being delivered: this is
        // Ringring in the spec state machine. Keep a 45 s ring window even if
        // the ring_ring control is delayed, so a timeout is logged as no-answer
        // (reason 2) instead of unreachable after the 15 s setup window.
        if let Some(call) = self.call.as_mut() {
            call.phase = CallPhase::Ringing;
            call.deadline = Some(Instant::now() + RING_TIMEOUT);
        }
        self.phase = CallPhase::Ringing;
        self.ui_state("outgoing", "ringing");
        Self::log("call-v2 401 handled; sent 416");
    }

    fn apply_caller_answer(&mut self, data: &Value) -> Option<CallerAnswer> {
        let status = number_at(data, "status").unwrap_or(0);
        if status != 0 {
            // Reservation responses reuse the answer statuses: 2 busy,
            // 3 declined, 6 unanswered; anything else is a setup failure.
            let (log_status, code) = match status {
                2 => (160, "recipientBusy"),
                3 => (160, "recipientDeclined"),
                6 => (103, "recipientNoAnswer"),
                _ => (103, "callFailed"),
            };
            self.ui_status(code, None);
            self.finish(log_status, Some(code), true);
            return None;
        }
        let servers = data
            .get("servers")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if servers.is_empty() {
            self.ui_status("callFailed", None);
            self.finish(103, Some("callFailed"), true);
            return None;
        }
        let sess = string_at(data, "sessId")
            .or_else(|| string_at(data, "session"))
            .unwrap_or_default();
        let local_uid = number_at(data, "fromId")
            .or_else(|| number_at(&self.local, "id"))
            .and_then(|value| u32::try_from(value).ok())
            .unwrap_or(0);
        let peer_uid = number_at(data, "toId")
            .and_then(|value| u32::try_from(value).ok())
            .unwrap_or(0);
        let media_config =
            parse_json_value(data.get("zrtc_config").or_else(|| data.get("zrtcConfig")));
        let media_config = self.config.effective(&media_config);
        let call_id = self.call.as_ref().map_or(0, |c| c.id);
        let call_type = self.call.as_ref().map_or(1, |c| c.kind);
        if let Some(call) = self.call.as_mut() {
            call.session_id.clone_from(&sess);
            call.local_uid = local_uid;
            call.peer_uid = peer_uid;
            call.servers.clone_from(&servers);
            call.media_config = media_config.clone();
        }
        Self::log(&format!(
            "caller 401 answer: call={call_id}, local_uid={local_uid}, peer_uid={peer_uid}, type={call_type}, servers={}, session={}, media_config_keys={}",
            servers.len(),
            crate::logging::redact_bytes(sess.as_bytes()),
            media_config.as_object().map_or(0, serde_json::Map::len)
        ));
        Some(CallerAnswer {
            call_id,
            call_type,
            servers,
            sess,
            local_uid,
            peer_uid,
            media_config,
        })
    }

    fn prepare_caller_media(&mut self, answer: &CallerAnswer) -> Option<Value> {
        let addresses = parse_server_addresses(&answer.servers);
        let params = MediaSessionParams {
            call_id: answer.call_id,
            host_call: 0,
            uid: answer.local_uid,
            peer_uid: answer.peer_uid,
            sess_id: answer.sess.as_bytes().to_vec(),
            role: MediaRole::Caller,
            kind: MediaKind::OneToOne,
            send_udp: self.options.send_udp,
            video_enabled: answer.call_type == 3,
            video_config: answer.media_config.clone(),
            p2p_candidates: Vec::new(),
        };
        let selected = match self.media.as_ref() {
            Some(media) => match media.prepare(params, &addresses) {
                Ok(addr) => addr,
                Err(err) => {
                    Self::log(&format!("media prepare failed: {err}"));
                    None
                }
            },
            None => None,
        };
        let selected_server = select_server(&answer.servers, selected).or_else(|| {
            if self.options.send_udp {
                None
            } else {
                answer.servers.first().cloned()
            }
        });
        selected_server
    }

    fn send_416(&mut self, answer: &CallerAnswer, server: &Value) {
        let p2p = self
            .media
            .as_ref()
            .map_or_default(|media| media.p2p_candidates(false));
        let extend = extend_data(server, answer.call_type, false, &p2p, false);
        self.emit(json!({
            "type":"sendSignal","command":416,"data":{
                "callId":answer.call_id,
                "calleeId":self.call.as_ref().map_or_default(|c| c.peer_id.clone()),
                "codec":CODEC,
                "extendData":json_cpp(&extend),
                "rtcpAddress":server.get("rtcpaddr").or_else(||server.get("rtcp"))
                    .or_else(||server.get("rtcpIPv6")).or_else(||server.get("rtcpaddrIPv6"))
                    .cloned().unwrap_or(json!("")),
                "rtpAddress":server.get("rtpaddr").or_else(||server.get("rtp"))
                    .or_else(||server.get("rtpIPv6")).or_else(||server.get("rtpaddrIPv6"))
                    .cloned().unwrap_or(json!("")),
                "session":answer.sess
            }
        }));
    }

    fn connect_caller(&mut self, params: &Value) {
        let Some(call) = self.call.as_ref() else {
            return;
        };
        if call.role != CallRole::Caller || call.phase == CallPhase::InCall {
            return;
        }
        // The 402 response carries the callee's P2P candidates inside
        // extendData. Install them before start() launches the binder worker.
        let extend = parse_json_value(
            params
                .get("extendData")
                .or_else(|| params.get("extend_data")),
        );
        let candidates = parse_p2p_candidates(extend.get("p2p"));
        if !candidates.is_empty() {
            if let Some(media) = self.media.as_ref() {
                if let Err(error) = media.set_p2p_candidates(candidates.clone()) {
                    Self::log(&format!("could not install callee P2P candidates: {error}"));
                } else {
                    Self::log(&format!(
                        "installed {} callee P2P candidate(s)",
                        candidates.len()
                    ));
                }
            }
        }
        let Some(call) = self.call.as_mut() else {
            return;
        };
        call.phase = CallPhase::InCall;
        call.deadline = None;
        call.started_at = Some(Instant::now());
        let call_id = call.id;
        let peer_id = call.peer_id.clone();
        let call_type = call.kind;
        Self::log(&format!(
            "connecting caller media for call {call_id}: peer={}, type={call_type}, p2p_candidates={}",
            crate::logging::redact(&peer_id),
            candidates.len()
        ));
        if let Some(media) = self.media.as_ref() {
            media.start();
            media.mark_media_connected();
        }
        self.phase = CallPhase::InCall;
        self.emit(
            json!({"type":"sendSignal","command":408,"data":{"callId":call_id,"calleeId":peer_id}}),
        );
        self.start_call_camera();
        // A mute chosen while the call was ringing must reach the peer as
        // soon as media connects, not only on the next toggle.
        let muted = self.call.as_ref().is_some_and(|call| call.audio.muted);
        self.mic_state(!muted);
        self.ui_state("connected", "connected");
        let _ = params;
    }

    fn answer_call(&mut self, camera_off: bool) {
        if !self
            .call
            .as_ref()
            .is_some_and(|c| c.role == CallRole::Callee && c.phase == CallPhase::Incoming)
        {
            return;
        }
        // Match upstream's call timer origin: the callee starts counting when
        // the user answers, not after synchronous media preparation finishes.
        let answer = self.begin_answer(camera_off, Instant::now());
        Self::log(&format!(
            "answering call {}: peer={}, local_uid={}, remote_media_uid={}, type={}, camera_off={camera_off}, servers={}, p2p_candidates={}, session={}",
            answer.call_id,
            crate::logging::redact(&answer.peer_id),
            answer.local_uid,
            answer.remote_media_uid,
            answer.call_type,
            answer.servers.len(),
            answer.p2p_candidates.len(),
            crate::logging::redact_bytes(answer.sess.as_bytes())
        ));
        self.emit(json!({"type":"request","command":"action","data":{"id":5}}));
        let addresses = parse_server_addresses(&answer.servers);
        let params = MediaSessionParams {
            call_id: answer.call_id,
            host_call: 0,
            uid: answer.local_uid,
            peer_uid: answer.remote_media_uid,
            sess_id: answer.sess.as_bytes().to_vec(),
            role: MediaRole::Callee,
            kind: MediaKind::OneToOne,
            send_udp: self.options.send_udp,
            video_enabled: answer.call_type == 3,
            video_config: answer.media_config.clone(),
            p2p_candidates: answer.p2p_candidates.clone(),
        };
        let selected = match self.media.as_ref() {
            Some(media) => media.prepare(params, &addresses).ok().flatten(),
            None => None,
        };
        if selected.is_none() && self.options.send_udp {
            self.emit(json!({"type":"sendSignal","command":402,"data":{
                "callId":answer.call_id,"callerId":answer.peer_id,"codec":EMPTY_CODEC,"extendData":json_cpp(&json!({})),
                "rtcpAddress":"","rtpAddress":"","session":answer.sess,"status":3
            }}));
            self.finish(160, Some("serverUnreachable"), true);
            return;
        }
        let chosen = select_server(&answer.servers, selected).unwrap_or(answer.server.clone());
        if let Some(c) = self.call.as_mut() {
            c.phase = CallPhase::InCall;
            c.server = Some(chosen.clone());
        }
        self.phase = CallPhase::InCall;
        self.send_402(&answer, &chosen);
        self.start_connected_call();
    }

    fn begin_answer(&mut self, camera_off: bool, started_at: Instant) -> AnsweredCall {
        let c = self.call.as_ref().expect("checked above");
        let answer = AnsweredCall {
            call_id: c.id,
            peer_id: c.peer_id.clone(),
            remote_media_uid: c.peer_uid,
            local_uid: c.local_uid,
            sess: c.session_id.clone(),
            server: c.server.clone().unwrap_or_else(|| json!({})),
            servers: c.servers.clone(),
            call_type: c.kind,
            p2p_candidates: c.p2p_candidates.clone(),
            media_config: c.media_config.clone(),
        };
        if let Some(c) = self.call.as_mut() {
            c.phase = CallPhase::Connecting;
            c.deadline = None;
            c.started_at = Some(started_at);
            if c.kind == 3 {
                c.camera.on = !camera_off;
            }
        }
        self.phase = CallPhase::Connecting;
        answer
    }

    fn send_402(&mut self, answer: &AnsweredCall, server: &Value) {
        let p2p = self
            .media
            .as_ref()
            .map_or_default(|media| media.p2p_candidates(true));
        let extend = extend_data(server, answer.call_type, true, &p2p, true);
        self.emit(json!({
            "type":"sendSignal","command":402,"data":{
                "callId":answer.call_id,"callerId":answer.peer_id,"codec":CODEC,
                "extendData":json_cpp(&extend),
                "rtcpAddress":server.get("rtcpaddr").or_else(||server.get("rtcp"))
                    .or_else(||server.get("rtcpIPv6")).or_else(||server.get("rtcpaddrIPv6"))
                    .cloned().unwrap_or(json!("")),
                "rtpAddress":server.get("rtpaddr").or_else(||server.get("rtp"))
                    .or_else(||server.get("rtpIPv6")).or_else(||server.get("rtpaddrIPv6"))
                    .cloned().unwrap_or(json!("")),
                "session":answer.sess,"status":0
            }
        }));
    }

    fn start_connected_call(&mut self) {
        if let Some(media) = self.media.as_ref() {
            media.start();
            media.mark_media_connected();
        }
        self.start_call_camera();
        let muted = self.call.as_ref().is_some_and(|call| call.audio.muted);
        self.mic_state(!muted);
        self.ui_state("connected", "connected");
    }

    fn reject_call(&mut self, reason: &str) {
        let Some(call) = self.call.as_ref() else {
            return;
        };
        Self::log(&format!(
            "rejecting incoming call {}: reason={reason}",
            call.id
        ));
        if call.role != CallRole::Callee || call.phase != CallPhase::Incoming {
            return;
        }
        let (call_id, peer_id, sess) = (call.id, call.peer_id.clone(), call.session_id.clone());
        self.emit(json!({"type":"request","command":"action","data":{"id":8}}));
        // Status 6 tells the caller the callee never answered; status 3 means
        // the user declined. A ring timeout is not a decline, and the callee's
        // own call log is a missed call (103), not a rejected one (160).
        let (answer_status, log_status, close_code) = if reason == "no-answer" {
            (6, 103, "notPickup")
        } else {
            (3, 160, "declined")
        };
        self.emit(json!({
            "type":"sendSignal","command":402,"data":{
                "callId":call_id,"callerId":peer_id,"codec":EMPTY_CODEC,"extendData":json_cpp(&json!({})),
                "rtcpAddress":"","rtpAddress":"","session":sess,"status":answer_status
            }
        }));
        self.finish(log_status, Some(close_code), true);
    }

    fn peer_ended(&mut self, reason: &str) {
        if let Some(call) = self.call.as_ref() {
            if call.phase == CallPhase::InCall {
                // The call message follows the 406 log-end signal; this Zalo
                // build has no `showNotification` request handler.
                self.finish(50, Some("endedWithDuration"), true);
            } else {
                Self::log(&format!("peer ended during setup ({reason})"));
                self.finish(103, Some("ended"), true);
            }
        }
    }

    pub fn hangup(&mut self, reason: &str) {
        Self::log(&format!(
            "hangup requested: reason={reason}, call={:?}, group={:?}",
            self.call.as_ref().map(|call| (call.id, call.phase)),
            self.group
                .as_ref()
                .map(|group| (group.call_id, group.phase))
        ));
        if self.call.is_none() {
            if self.group.is_some() {
                self.group_hangup(reason);
            }
            return;
        }
        let Some(call) = self.call.as_ref() else {
            return;
        };
        if call.phase == CallPhase::Incoming {
            self.reject_call(reason);
            return;
        }
        let (call_id, peer_id, call_type, phase) =
            (call.id, call.peer_id.clone(), call.kind, call.phase);
        if phase == CallPhase::InCall {
            self.emit(
                json!({"type":"sendSignal","command":409,"data":{"callId":call_id,"toId":peer_id}}),
            );
            // A call that dies from missing media is a lost connection, not a
            // normal hangup; the window shows the matching notice. A call that
            // was up ends with its duration, as Zalo's window does.
            let close_code = if reason == "media-timeout" {
                "poorConnection"
            } else {
                "endedWithDuration"
            };
            self.finish(50, Some(close_code), true);
        } else {
            // 405 is an explicit caller cancel. A ring/setup timeout must not
            // send it, or Zalo's synced call message says "you cancelled".
            if reason != "timeout" {
                self.emit(json!({"type":"sendSignal","command":405,"data":{
                    "callId":call_id,"callType":i32::from(call_type == 3),"status":0,"toId":peer_id
                }}));
            }
            let status = match reason {
                "no-server" => "serverUnreachable",
                "timeout" if phase == CallPhase::Outgoing => "recipientUnreachable",
                "timeout" => "recipientNoAnswer",
                _ => "ended",
            };
            // Zalo's synchronized call-message path classifies 406/103 as a
            // missed call; 406/50 is a completed call and renders a green arrow.
            // Keep timeout duration at zero while preserving its missed-call status.
            self.finish(103, Some(status), true);
        }
    }

    fn finish(&mut self, status: i32, close_code: Option<&str>, signals: bool) {
        // Show the ended surface while teardown runs; `close` follows when it
        // is actually done, so the UI never has to guess a delay.
        if let Some(call) = self.call.as_ref() {
            let code = close_code.unwrap_or(if call.phase == CallPhase::InCall {
                "endedWithDuration"
            } else {
                "ended"
            });
            self.ui_message(&self.ui_state_value("ended", code, call));
        }
        let (rx_total, tx_total) = self.media.as_ref().map_or_default(ZrtcMediaBackend::stats);
        let (mic, speaker) = self
            .media
            .as_ref()
            .map_or((None, None), ZrtcMediaBackend::selected_devices);
        let camera_backend = self.camera.as_ref().map(CameraCapture::backend_name);
        let rate_summary = self.media.as_ref().and_then(ZrtcMediaBackend::rate_summary);
        self.stop_camera_capture_with_reason("call-ended");
        self.stop_screen_capture();
        let Some(call) = self.call.take() else {
            return;
        };
        self.last_ended_call = Some(call.id);
        let connected = call.phase == CallPhase::InCall;
        let duration = if connected {
            elapsed_seconds_rounded(call.started_at)
        } else {
            0
        };
        if let Some(media) = self.media.as_ref() {
            media.stop();
        }
        // Device notices belong to this session; the next call re-probes.
        self.audio_faults = AudioFaults::default();
        self.flags.camera.error_reported = false;
        if signals {
            let (missed, reason) = end_bubble(&call, status, close_code);
            self.emit(json!({"type":"update","command":"bubble","data":{
                "duration":duration,
                "partnerId":call.peer_id,
                "role":call.role == CallRole::Caller,
                "missed":missed,
                "reason":reason,
                "callType":i32::from(call.kind == 3)
            }}));
            self.emit(json!({"type":"sendSignal","command":406,"data":{
                "callId":call.id,
                "data":json!({
                    "Codec":["opus/16000/1","20"],"NewZRTC":1,
                    "RxTotalPkt":rx_total,"SrtpMode":1,"TxTotalPkt":tx_total,"sysInfo":"native-engine"
                }).to_string(),
                "duration":duration,"partnerId":call.peer_id,
                "role":call.role == CallRole::Caller,"status":status
            }}));
        }
        if signals && duration > 0 {
            self.emit(json!({"type":"request","command":"uploadLog","data":{
                "callId":call.id,
                "ownerId":call.local_uid,
                "partnerId":call.peer_uid,
                "duration":duration
            }}));
        }
        self.emit(json!({"type":"update","command":"callState","data":{"state":"free"}}));
        self.phase = CallPhase::Idle;
        if let Some(code) = close_code {
            self.ui_message(
                &json!({"type":"close","statusCode":code,"statusParams":{"duration":duration}}),
            );
        } else {
            self.ui_message(&json!({"type":"close","statusCode":if connected {"endedWithDuration"} else {"ended"},"statusParams":{"duration":duration}}));
        }
        Self::log(&format!(
            "call {} finished (status {status}, close={:?}, role={:?}, type={}, connected={connected}, duration={duration}s, rx_audio={rx_total}, tx_audio={tx_total}, final_phase={:?}, mic={mic:?}, speaker={speaker:?}, camera={camera_backend:?}, rate={rate_summary:?})",
            call.id,
            close_code,
            call.role,
            call.kind,
            call.phase
        ));
    }

    fn on_alias_name(&mut self, data: &Value) {
        let alias = string_at(data, "aliasName").unwrap_or_default();
        Self::log(&format!(
            "alias name received: {}",
            crate::logging::redact(&alias)
        ));
        let Some(call) = self.call.as_mut() else {
            return;
        };
        let noise_id = string_at(data, "noisedId").unwrap_or_default();
        if !alias.is_empty() && noise_id == call.peer_id && alias != call.peer_name {
            call.peer_name = alias;
            self.ui_state(self.ui_phase(), self.ui_status_code());
        }
    }

    fn on_ui_action(&mut self, action: &UiAction) {
        if self.on_ui_call_action(action)
            || self.on_ui_audio_action(action)
            || self.on_ui_camera_action(action)
            || self.on_ui_sources_action(action)
            || self.on_ui_screen_action(action)
            || self.on_ui_device_action(action)
            || self.on_ui_device_list_action(action)
            || self.on_ui_zalo_device_config_action(action)
        {
            return;
        }
        self.on_ui_misc_action(action);
    }

    fn on_ui_call_action(&mut self, action: &UiAction) -> bool {
        if !matches!(
            action.action.as_str(),
            "log" | "accept" | "reject" | "hangup"
        ) {
            return false;
        }
        match action.action.as_str() {
            "log" => {
                if let Some(message) = action.text.as_deref() {
                    let bounded: String = message.chars().take(512).collect();
                    Self::log(&format!("[ui] {bounded}"));
                }
            }
            "accept" => {
                if self.group.is_some() {
                    self.group_answer(action.cam_start_off.unwrap_or(false));
                } else {
                    self.answer_call(action.cam_start_off.unwrap_or(false));
                }
            }
            "reject" => {
                if self.group.is_some() {
                    self.group_reject(action.why.as_deref().unwrap_or("reject"));
                } else {
                    self.reject_call(action.why.as_deref().unwrap_or("reject"));
                }
            }
            "hangup" => self.hangup("local"),

            _ => {}
        }
        true
    }

    fn on_ui_audio_action(&mut self, action: &UiAction) -> bool {
        if !matches!(
            action.action.as_str(),
            "micAutoGain" | "micVolume" | "mute" | "speaker"
        ) {
            return false;
        }
        match action.action.as_str() {
            "micAutoGain" => {
                if let Some(on) = action.on {
                    Self::log(&format!("microphone auto-gain -> {on}"));
                    if let Some(media) = self.media.as_ref() {
                        media.set_mic_auto_gain(on);
                    }
                    self.sync_ui_state();
                }
            }
            "micVolume" => {
                if let Some(value) = action.value {
                    if value.is_finite() {
                        let percent = value.round().clamp(0.0, 100.0) as u8;
                        Self::log(&format!("microphone volume -> {percent}%"));
                        if let Some(media) = self.media.as_ref() {
                            media.set_mic_volume(percent);
                        }
                    }
                }
            }
            "mute" => {
                if let Some(on) = action.on {
                    Self::log(&format!(
                        "microphone mute -> {} (call={:?}, group={:?})",
                        if on { "muted" } else { "unmuted" },
                        self.call.as_ref().map(|call| call.id),
                        self.group.as_ref().map(|group| group.call_id)
                    ));
                    if let Some(call) = self.call.as_mut() {
                        call.audio.muted = on;
                    }
                    if let Some(group) = self.group.as_mut() {
                        group.audio.muted = on;
                    }
                    if let Some(media) = self.media.as_ref() {
                        media.set_mute(on);
                    }
                    if self.group.is_some() {
                        self.group_broadcast(12098);
                        self.group_update_status();
                    } else {
                        self.sync_ui_state();
                        self.mic_state(!on);
                    }
                }
            }
            "speaker" => {
                if let Some(on) = action.on {
                    Self::log(&format!("speaker -> {}", if on { "off" } else { "on" }));
                    if let Some(call) = self.call.as_mut() {
                        call.audio.speaker_off = on;
                    }
                    if let Some(group) = self.group.as_mut() {
                        group.audio.speaker_off = on;
                    }
                    if let Some(media) = self.media.as_ref() {
                        media.set_speaker_off(on);
                    }
                    if self.group.is_some() {
                        self.group_update_status();
                    } else {
                        self.sync_ui_state();
                    }
                }
            }

            _ => {}
        }
        true
    }

    fn on_ui_camera_action(&mut self, action: &UiAction) -> bool {
        if !matches!(action.action.as_str(), "camera") {
            return false;
        }
        if action.action.as_str() == "camera" {
            if self.group.is_some() {
                if let Some(on) = action.on {
                    let effective_on = if on {
                        Self::start_camera_capture(self)
                    } else {
                        self.stop_camera_capture_with_reason("camera-off");
                        false
                    };
                    Self::log(&format!(
                        "camera -> {} (group, requested={on}, effective={effective_on}, actual_backend={:?}, preview_camera={}, device={:?})",
                        if effective_on { "on" } else { "off" },
                        self.camera.as_ref().map(CameraCapture::backend_name),
                        self.flags.preview_camera_out,
                        crate::devices::load_prefs()
                            .camera
                            .as_ref()
                            .map(|camera| camera.id.clone())
                    ));
                    if let Some(group) = self.group.as_mut() {
                        group.camera.on = effective_on;
                        group.camera.was_on = false;
                    }
                    if let Some(media) = self.media.as_ref() {
                        if let Err(error) = media.set_group_camera(effective_on) {
                            Self::log(&format!("group camera state update failed: {error}"));
                        }
                        if let Err(error) = media.send_group_video_quality_config() {
                            Self::log(&format!("group VidQualConfig failed: {error}"));
                        }
                    }
                    self.group_broadcast(12098);
                    self.group_update_status();
                    if effective_on {
                        if let Some(camera) = self.camera.as_ref() {
                            camera.request_keyframe();
                        }
                    }
                }
                return true;
            }
            if let Some(on) = action.on {
                let screen_sharing = self
                    .call
                    .as_ref()
                    .is_some_and(|call| call.camera.sharing_screen);
                let effective_on = if on && !screen_sharing {
                    Self::start_camera_capture(self)
                } else {
                    self.stop_camera_capture_with_reason("camera-off");
                    false
                };
                if let Some(call) = self.call.as_mut() {
                    call.camera.on = effective_on;
                    call.camera.was_on = false;
                }
                Self::log(&format!(
                    "[zcall-camera] camera -> {} (call, requested={on}, effective={effective_on}, sharing_screen={screen_sharing}, actual_backend={:?}, preview_camera={}, device={:?})",
                    if effective_on { "on" } else { "off" },
                    self.camera.as_ref().map(CameraCapture::backend_name),
                    self.flags.preview_camera_out,
                    crate::devices::load_prefs()
                        .camera
                        .as_ref()
                        .map(|camera| camera.id.clone())
                ));
                self.sync_ui_state();
                self.camera_state(effective_on);
                if effective_on {
                    if let Some(camera) = self.camera.as_ref() {
                        camera.request_keyframe();
                    }
                }
            }
        }
        true
    }

    fn on_ui_sources_action(&mut self, action: &UiAction) -> bool {
        if !matches!(action.action.as_str(), "listScreenSources") {
            return false;
        }
        if action.action.as_str() == "listScreenSources" {
            if crate::screen::is_x11_session() {
                match crate::screen::list_x11_windows() {
                    Ok(windows) => self.ui_message(&json!({
                        "type":"screenSources",
                        "windows":windows.iter().map(|(id, label)| json!({"id":id,"label":label})).collect::<Vec<_>>()
                    })),
                    Err(error) => self.ui_message(&json!({"type":"screenError","message":error})),
                }
            } else {
                Self::log("window source requested on Wayland; delegating selection to XDG ScreenCast portal");
                self.ui_message(&json!({"type":"screenSourceMode","source":"window"}));
            }
        }
        true
    }

    fn on_ui_screen_action(&mut self, action: &UiAction) -> bool {
        if !matches!(action.action.as_str(), "screen") {
            return false;
        }
        if let Some(on) = action.on {
            if on {
                self.start_screen_action(action);
            } else {
                self.stop_screen_action(action);
            }
        }
        true
    }

    fn start_screen_action(&mut self, action: &UiAction) {
        let group_config = self
            .group
            .as_ref()
            .filter(|group| group.phase == GroupPhase::Connected)
            .map(|group| group.config.clone());
        let in_call = self
            .call
            .as_ref()
            .is_some_and(|call| call.phase == CallPhase::InCall && call.kind == 3);
        let audio_only_call = self
            .call
            .as_ref()
            .is_some_and(|call| call.phase == CallPhase::InCall && call.kind != 3);
        Self::log(&format!(
            "screen capture request received (video_call={in_call}, audio_only_call={audio_only_call}, group_call={})",
            group_config.is_some()
        ));
        let group_block = self.group.as_ref().and_then(|group| {
            if group.phase != GroupPhase::Connected {
                None
            } else if group.call_type == 0 {
                Some("Screen sharing requires a video call")
            } else if group.flags.sharing_screen
                || (group.share_screen_id != 0 && group.share_screen_id != group.local_uid)
            {
                Some("Another participant is sharing their screen")
            } else {
                None
            }
        });
        if let Some(reason) = group_block {
            Self::log(&format!("screen capture rejected: {reason}"));
            self.ui_message(&json!({
                "type":"screenError",
                "message":reason,
                "requestId":action.request_id
            }));
            return;
        }
        if audio_only_call && group_config.is_none() {
            Self::log("screen capture rejected: the call has no video");
            self.ui_message(&json!({
                "type":"screenError",
                "message":"Screen sharing requires a video call",
                "requestId":action.request_id
            }));
            return;
        }
        if !in_call && group_config.is_none() {
            Self::log("screen capture rejected: no active video/group call");
            self.ui_message(&json!({
                "type":"screenError",
                "message":"Screen sharing requires an active call",
                "requestId":action.request_id
            }));
            return;
        }
        if self.screen.as_ref().is_some_and(ScreenCapture::is_finished) {
            self.screen.take();
        }
        if self.screen.as_ref().is_some_and(ScreenCapture::is_stopping) {
            // A user can retry while the cancelled portal request is still
            // closing its session. Queue the latest request and start it after
            // worker exit.
            self.screen_lifecycle.restart_pending = true;
            self.screen_restart_source.clone_from(&action.source);
            self.screen_restart_request_id
                .clone_from(&action.request_id);
            Self::log("queued screen-share retry until previous capture exits");
            return;
        }
        if self.screen.is_some() {
            Self::log("screen capture rejected: a capture worker is already active");
            self.ui_message(&json!({
                "type":"screenError",
                "message":"Screen capture is already active",
                "requestId":action.request_id
            }));
            return;
        }
        self.start_screen_capture(action.source.as_deref(), action.request_id.as_deref());
    }

    fn stop_screen_action(&mut self, action: &UiAction) {
        self.screen_lifecycle.restart_pending = false;
        self.screen_restart_source = None;
        self.screen_restart_request_id = None;
        let request_id = action
            .request_id
            .clone()
            .or_else(|| self.screen_request_id.clone());
        self.screen_lifecycle.stop_ack_pending = self.screen.is_some();
        self.stop_screen_capture();
        self.end_call_screen_share();
        self.ui_message(&json!({"type":"screenStopped","requestId":request_id}));
    }

    /// Native device changes go back to Zalo so its settings list follows.
    fn notify_zalo_device_list(&mut self) {
        Self::log("publishing native device list to Zalo");
        let data = crate::devices::zalo_device_list();
        if let Ok(signature) = serde_json::to_string(&data) {
            // The next inventory poll must not resend what this notification
            // already carried.
            self.device_inventory_signature = signature;
        }
        self.emit(json!({
            "type":"update","command":"listDevice","data":data
        }));
    }

    fn on_ui_device_action(&mut self, action: &UiAction) -> bool {
        if action.action != "device" {
            return false;
        }
        {
            if let (Some(kind), Some(id)) = (action.kind.as_deref(), action.id.as_deref()) {
                if let Err(error) = crate::devices::set_device(kind, id) {
                    Self::log(&format!("could not persist device selection: {error}"));
                }
                if let Some(media) = self.media.as_ref() {
                    media.set_device(kind, id);
                }
                if kind == "camera" {
                    let restart = self.call.as_ref().is_some_and(|call| {
                        call.phase != CallPhase::Incoming
                            && call.camera.on
                            && !call.camera.sharing_screen
                    }) || self.group.as_ref().is_some_and(|group| {
                        group.phase == GroupPhase::Connected && group.camera.on
                    });
                    Self::log(&format!(
                        "[zcall-camera] device switch: kind=camera, requested={id}, active_device={:?}, restart={restart}, call_phase={:?}, group_phase={:?}",
                        self.camera.as_ref().map(CameraCapture::backend_name),
                        self.call.as_ref().map(|call| call.phase),
                        self.group.as_ref().map(|group| group.phase)
                    ));
                    if restart {
                        self.stop_camera_capture_with_reason("device-change");
                        if Self::start_camera_capture(self) {
                            Self::log("camera source switched in the active call");
                        } else {
                            if let Some(call) = self.call.as_mut() {
                                call.camera.on = false;
                            }
                            if let Some(group) = self.group.as_mut() {
                                group.camera.on = false;
                            }
                            if let Some(media) = self.media.as_ref() {
                                if let Err(error) = media.set_group_camera(false) {
                                    Self::log(&format!("group camera off failed: {error}"));
                                }
                            }
                            self.camera_state(false);
                            self.sync_ui_state();
                            if self.group.is_some() {
                                self.group_update_status();
                                self.group_broadcast(12098);
                            }
                        }
                    }
                }
            }
            self.notify_zalo_device_list();
        }
        true
    }

    fn on_ui_zalo_device_config_action(&mut self, action: &UiAction) -> bool {
        if action.action != "zaloDeviceConfig" {
            return false;
        }
        if let Some(data) = action.data.as_ref() {
            let previous_camera = crate::devices::load_prefs().camera.map(|camera| camera.id);
            if let Err(error) = crate::devices::update_from_zalo(data) {
                Self::log(&format!("could not persist Zalo device config: {error}"));
            }
            let prefs = crate::devices::load_prefs();
            let (microphone, speaker) = zalo_audio_device_selection(data, &prefs);
            if let Some(media) = self.media.as_ref() {
                media.set_device("mic", &microphone);
                media.set_device("speaker", &speaker);
            }

            self.apply_camera_preference_change(previous_camera.as_deref());
            self.notify_zalo_device_list();
        }
        true
    }

    fn on_ui_device_list_action(&mut self, action: &UiAction) -> bool {
        match action.action.as_str() {
            "listDevices" => {
                let devices = crate::devices::list_devices();
                self.ui_message(&json!({
                    "type":"devices",
                    "requestId":action.request_id,
                    "data":devices
                }));
                true
            }
            "zaloListDevices" => {
                let devices = crate::devices::zalo_device_list();
                self.ui_message(&json!({
                    "type":"zaloDeviceList",
                    "requestId":action.request_id,
                    "data":devices
                }));
                true
            }
            _ => false,
        }
    }

    fn on_ui_advanced_options_action(&mut self, action: &UiAction) {
        if let Some(data) = action.data.as_ref() {
            if let Err(error) = crate::devices::update_advanced_options(data) {
                Self::log(&format!("could not persist call options: {error}"));
            } else {
                let current = crate::devices::load_prefs();
                let camera_backend_changed = backend_preference_changed(
                    self.observed_camera_backend,
                    current.camera_backend,
                );
                let audio_backend_changed =
                    backend_preference_changed(self.observed_audio_backend, current.audio_backend);
                self.observed_camera_backend = Some(current.camera_backend);
                self.observed_audio_backend = Some(current.audio_backend);
                let call_active = self.call.is_some() || self.group.is_some();

                if camera_backend_changed && call_active {
                    Self::log("camera backend preference changed; active call keeps its current backend until the next call");
                }
                // Never open the camera outside a call: the saved backend is
                // picked up when capture starts, and probing here lit the
                // camera indicator every time Zalo sent its init options.

                if audio_backend_changed {
                    if call_active {
                        Self::log("audio backend preference changed; active call keeps its current backend until the next call");
                    } else {
                        let microphone = current.mic.clone();
                        let speaker = current.speaker.clone();
                        let spawn = thread::Builder::new()
                                    .name("zcall-audio-backend-probe".into())
                                    .spawn(move || {
                                        use crate::audio::backend::{AudioPlayer, AudioRecorder};
                                        // Close the capture stream before opening playback.
                                        // Nothing reads it here, so this helper never answers
                                        // WirePlumber's set_param on its node. PipeWire stops
                                        // reading WirePlumber until it does, and a Pulse playback
                                        // stream then waits for a session manager that cannot run.
                                        let capture = AudioRecorder::new((!microphone.is_empty()).then_some(microphone.as_str())).map(drop);
                                        let playback = AudioPlayer::new((!speaker.is_empty()).then_some(speaker.as_str())).map(drop);
                                        match (capture, playback) {
                                            (Ok(()), Ok(())) => {
                                                crate::zcall_log!("[zcall-engine] selected audio backend initialized successfully");
                                            }
                                            (capture, playback) => {
                                                let error = capture.err().or_else(|| playback.err()).unwrap_or_else(|| "audio backend probe failed".into());
                                                crate::zcall_log!("[zcall-engine] selected audio backend initialization failed: {error}");
                                            }
                                        }
                                    });
                        if let Err(error) = spawn {
                            Self::log(&format!("could not start audio backend probe: {error}"));
                        } else {
                            Self::log("audio backend preference changed; probing the selected backend now");
                        }
                    }
                }
            }
        }
    }

    fn on_ui_misc_action(&mut self, action: &UiAction) -> bool {
        if !matches!(
            action.action.as_str(),
            "listDevices"
                | "zaloListDevices"
                | "advancedOptions"
                | "tile"
                | "needkey"
                | "keyframe"
                | "inviteMembers"
                | "muteMember"
                | "removeMember"
                | "stopShare"
        ) {
            return false;
        }
        match action.action.as_str() {
            "advancedOptions" => self.on_ui_advanced_options_action(action),
            "inviteMembers" => self.group_invite_members(),
            "muteMember" => {
                if let Some(user) = action.user_id.as_deref() {
                    let action = if action.on == Some(false) {
                        "unmute"
                    } else {
                        "mute"
                    };
                    self.group_moderate(user, action);
                }
            }
            "removeMember" => {
                if let Some(user) = action.user_id.as_deref() {
                    self.group_moderate(user, "remove");
                }
            }
            "stopShare" => {
                if let Some(user) = action.user_id.as_deref() {
                    self.group_moderate(user, "stop_share");
                }
            }
            "tile" => {
                if let (Some(src), Some(width)) = (action.src, action.width) {
                    if let Some(media) = self.media.as_ref() {
                        if let Err(error) = media.set_group_member_render_width(src, width) {
                            Self::log(&format!("group tile quality update failed: {error}"));
                        }
                    }
                }
            }
            "needkey" => {
                if let Some(media) = self.media.as_ref() {
                    if let Err(error) = media.request_peer_keyframe(action.src) {
                        Self::log(&format!("could not send peer keyframe request: {error}"));
                    }
                }
            }
            "keyframe" => {
                let sharing_screen = self
                    .call
                    .as_ref()
                    .is_some_and(|call| call.camera.sharing_screen)
                    || self
                        .group
                        .as_ref()
                        .is_some_and(|group| group.flags.sharing_screen);
                if sharing_screen {
                    if let Some(screen) = self.screen.as_ref() {
                        screen.request_keyframe();
                    }
                } else if let Some(camera) = self.camera.as_ref() {
                    camera.request_keyframe();
                }
            }
            _ => {}
        }
        true
    }

    fn start_camera_capture(this: &mut Self) -> bool {
        this.camera_tx_frames = 0;
        this.flags.camera.send_fail_logged = false;
        this.camera_restart_after = None;
        let profile = this
            .media
            .as_ref()
            .and_then(ZrtcMediaBackend::video_profile);
        let profile = profile.as_ref().map_or((640, 360, 15, 500_000), |profile| {
            (profile.width, profile.height, profile.fps, profile.bitrate)
        });
        Self::start_camera_capture_profile(this, Some(profile))
    }

    #[cfg(test)]
    fn start_camera_capture_profile(
        _this: &mut Self,
        _profile: Option<(u32, u32, u32, u32)>,
    ) -> bool {
        // Engine unit tests assert signaling/state transitions, not exclusive
        // access to the user's physical V4L2 device. Real capture is covered by
        // the explicitly ignored camera integration test.
        true
    }

    #[cfg(not(test))]
    fn start_camera_capture_profile(
        this: &mut Self,
        profile: Option<(u32, u32, u32, u32)>,
    ) -> bool {
        if this.camera.as_ref().is_some_and(CameraCapture::is_finished) {
            // The worker may have ended before the next frame tick observed
            // it. Reuse the handle here or a camera-on/share-stop request is
            // acknowledged while no frames can be produced.
            this.stop_camera_capture_with_reason("device-lost");
        }
        if this.camera.is_some() || this.camera_start_rx.is_some() {
            return true;
        }
        let device = crate::devices::load_prefs()
            .camera
            .map(|preference| preference.id)
            .filter(|value| !value.is_empty());
        let (width, height, fps, bitrate) = profile.unwrap_or((640, 360, 15, 500_000));
        let generation = this.camera_start_generation.fetch_add(1, Ordering::AcqRel) + 1;
        Self::log(&format!(
            "[zcall-camera] capture requested: video_enabled={}, preview_camera={}, device={device:?}, backend={:?}, {width}x{height}@{fps}fps, bitrate={bitrate}bps, generation={generation}",
            this.call.as_ref().is_some_and(|call| call.kind == 3)
                || this.group.is_some(),
            this.flags.preview_camera_out,
            crate::devices::load_prefs().camera_backend
        ));
        let current_generation = Arc::clone(&this.camera_start_generation);
        let (tx, rx) = std::sync::mpsc::channel();
        let spawn = thread::Builder::new()
            .name("zcall-camera-start".into())
            .spawn(move || {
                // The previous call may still be releasing the V4L2/PipeWire
                // node when its engine ticks overlap. Retry the open briefly
                // instead of surfacing a transient device-busy error.
                let mut result =
                    CameraCapture::start_selected(device.as_deref(), width, height, fps, bitrate);
                let mut tries = 0u8;
                while result.is_err() && tries < 4 {
                    tries = tries.saturating_add(1);
                    Self::log(&format!(
                        "camera open retry {tries}/4 for generation {generation}: {}",
                        result.as_ref().err().map_or("", String::as_str)
                    ));
                    thread::sleep(Duration::from_millis(150));
                    if current_generation.load(Ordering::Acquire) != generation {
                        break;
                    }
                    result = CameraCapture::start_selected(
                        device.as_deref(),
                        width,
                        height,
                        fps,
                        bitrate,
                    );
                }
                if current_generation.load(Ordering::Acquire) != generation {
                    drop(result);
                    let _ = tx.send((generation, Err("Camera startup cancelled".to_owned())));
                    return;
                }
                let _ = tx.send((generation, result));
            });
        match spawn {
            Ok(_) => {
                this.camera_start_rx = Some(rx);
                Self::log("camera capture startup dispatched to worker");
                true
            }
            Err(error) => {
                Self::log(&format!("camera startup worker could not start: {error}"));
                this.flags.camera.error_reported = true;
                this.ui_message(&json!({"type":"cameraError","message":error.to_string()}));
                false
            }
        }
    }

    fn request_local_camera_keyframe(&self) {
        if let Some(camera) = self.camera.as_ref() {
            camera.request_keyframe();
        }
    }

    fn start_call_camera(&mut self) {
        let Some(wanted) = self.call.as_ref().and_then(|call| {
            (call.phase == CallPhase::InCall && call.kind == 3).then_some(call.camera.on)
        }) else {
            return;
        };
        Self::log(&format!(
            "starting call camera: wanted={wanted}, sharing_screen={}",
            self.call
                .as_ref()
                .is_some_and(|call| call.camera.sharing_screen)
        ));
        let camera_on = if wanted {
            let on = Self::start_camera_capture(self);
            if on {
                if let Some(camera) = self.camera.as_ref() {
                    camera.request_keyframe();
                }
            }
            on
        } else {
            self.stop_camera_capture_with_reason("camera-off");
            false
        };
        if let Some(call) = self.call.as_mut() {
            call.camera.on = camera_on;
            call.camera_state_reassert_at = Some(Instant::now() + Duration::from_secs(2));
        }
        self.camera_state(camera_on);
    }

    /// Stop the 1:1 share for the peer: clear the sharing bit, tell the peer to
    /// drop the screen tile, then restore the camera the share replaced.
    fn end_call_screen_share(&mut self) {
        let notify_stop = self.call.as_mut().and_then(|call| {
            let was_sharing = call.camera.sharing_screen;
            call.camera.sharing_screen = false;
            was_sharing.then(|| {
                json!({
                    "callId":call.id,
                    "status":0,
                    "uidTo":call.peer_id
                })
            })
        });
        if let Some(data) = notify_stop {
            self.emit(json!({"type":"sendSignal","command":12064,"data":data}));
            self.restore_call_camera_after_screen_share();
        }
    }

    fn restore_call_camera_after_screen_share(&mut self) {
        let restore_camera = self.call.as_ref().is_some_and(|call| call.camera.was_on);
        Self::log(&format!(
            "restoring camera after screen share: restore={restore_camera}"
        ));
        let camera_on = if restore_camera {
            Self::start_camera_capture(self)
        } else {
            self.stop_camera_capture_with_reason("camera-off");
            false
        };
        if let Some(call) = self.call.as_mut() {
            call.camera.sharing_screen = false;
            call.camera.on = camera_on;
            call.camera.was_on = false;
        }
        self.camera_state(camera_on);
        self.sync_ui_state();
    }

    fn stop_camera_capture_with_reason(&mut self, reason: &'static str) {
        self.camera_start_generation.fetch_add(1, Ordering::AcqRel);
        self.camera_start_rx = None;
        if let Some(capture) = self.camera.as_ref() {
            crate::zcall_log!(
                "[zcall-camera] closing capture: reason={reason}, backend={}, call={:?}, group={:?}, sharing_screen={}, stats={:?}",
                capture.backend_name(),
                self.call.as_ref().map(|call| call.id),
                self.group.as_ref().map(|group| group.call_id),
                self.call
                    .as_ref()
                    .is_some_and(|call| call.camera.sharing_screen),
                capture.stats()
            );
        }
        if let Some(capture) = self.camera.take() {
            capture.stop();
            Self::log("native camera capture stopped");
        }
        self.camera_ui_frames = 0;
        self.camera_rtp_packets = 0;
        self.camera_stats_base = CameraStats::default();
        self.camera_stats_at = Instant::now();
    }

    fn group_share_response(&mut self, data: &Value) {
        let Some(response) = self.parse_group_share_response(data) else {
            return;
        };
        if response.status == Some(0) && !self.group_share_is_allocation(&response) {
            self.stop_group_share(&response);
            return;
        }
        if !self.group_share_start_allowed(&response) {
            return;
        }
        self.start_group_share(&response);
    }

    fn parse_group_share_response(&mut self, data: &Value) -> Option<GroupShareResponse> {
        let current_call_id = self.group.as_ref().map(|group| group.call_id)?;
        if number_at(data, "callId")
            .is_some_and(|id| u32::try_from(id).ok() != Some(current_call_id))
        {
            Self::log("ignoring group screen-share response for another call");
            return None;
        }
        let mut response = parse_json_value(data.get("data"));
        merge_object(&mut response, &parse_json_value(data.get("params")));
        let nested_params = parse_json_value(response.get("params"));
        merge_object(&mut response, &nested_params);
        let share_uid = number_at(&response, "shareScreenId")
            .or_else(|| number_at(data, "shareScreenId"))
            .or_else(|| deep_number_at(data, "shareScreenId"))
            .unwrap_or(0)
            .max(0) as u32;
        if share_uid == 0 {
            if let Some(media) = self.media.as_ref() {
                media.note_debug_event("group share response without shareScreenId");
            }
            Self::log("group share response without shareScreenId");
            return None;
        }
        let status = number_at(&response, "status").or_else(|| number_at(data, "status"));
        let share_owner = number_at(&response, "userId")
            .or_else(|| number_at(data, "userId"))
            .and_then(|uid| u32::try_from(uid).ok())
            .filter(|uid| *uid != 0);
        if let Some(media) = self.media.as_ref() {
            media.note_debug_event(&format!(
                "group share response shareScreenId={share_uid} status={status:?}"
            ));
        }
        let local_sharing = self
            .group
            .as_ref()
            .is_some_and(|group| group.flags.sharing_screen);
        Some(GroupShareResponse {
            share_uid,
            status,
            share_owner,
            local_sharing,
        })
    }

    /// Live SFUs answer the initial 12044 status=1 request with status=0 and
    /// the newly allocated shareScreenId. Until we have a share ID this is
    /// allocation, not a stop; treating it as a stop leaves capture running
    /// with no share peer and drops every keyframe.
    fn group_share_is_allocation(&self, response: &GroupShareResponse) -> bool {
        response.status == Some(0)
            && response.local_sharing
            && self.group.as_ref().is_some_and(|group| {
                group.share_screen_id == 0 && response.share_uid != group.local_uid
            })
    }

    fn stop_group_share(&mut self, response: &GroupShareResponse) {
        let share_uid = response.share_uid;
        if let Some(media) = self.media.as_ref() {
            media.set_group_share_remote_uid(0);
        }
        // The SFU can end the room's share (host moderation or a lost source).
        // It addresses the share UID, which is ours while we share, so stop the
        // local capture and tell the window instead of keeping an orphaned
        // share running.
        let local_share_stopped = response.local_sharing
            && self.group.as_ref().is_some_and(|group| {
                share_uid == group.share_screen_id || share_uid == group.local_uid
            });
        if local_share_stopped {
            let request_id = self.screen_request_id.clone();
            Self::log("group screen share ended by the room");
            self.stop_screen_capture();
            self.ui_message(&json!({"type":"screenStopped","requestId":request_id}));
        } else if let Some(group) = self.group.as_mut() {
            if group.share_screen_id == share_uid {
                group.share_screen_id = 0;
                group.share_owner = 0;
                group.share_name.clear();
                group.share_avatar.clear();
                group.share_last_frame_at = None;
            }
            if let Some(media) = self.media.as_ref() {
                media.forget_group_video(share_uid);
            }
        }
        self.group_update_status();
        self.resubscribe_group_cameras();
    }

    fn group_share_start_allowed(&mut self, response: &GroupShareResponse) -> bool {
        let share_uid = response.share_uid;
        if response.local_sharing {
            let current = self.group.as_ref().map_or(0, |group| group.share_screen_id);
            if current != 0 && share_uid != current {
                // One room, one sharer. A delayed start for another source
                // must not open a second share peer or replace our UID.
                Self::log(&format!(
                    "ignoring share start for {share_uid}; local share {current} is active"
                ));
                return false;
            }
        } else if let Some(current) = self
            .group
            .as_ref()
            .map(|group| group.share_screen_id)
            .filter(|uid| *uid != 0 && *uid != share_uid)
        {
            // Spec: only one participant may share at a time. A second
            // remote share start must not replace the active screen source.
            Self::log(&format!(
                "ignoring remote share start for {share_uid}; share {current} is active"
            ));
            return false;
        }
        true
    }

    fn start_group_share(&mut self, response: &GroupShareResponse) {
        let share_uid = response.share_uid;
        if !response.local_sharing {
            if let Some(media) = self.media.as_ref() {
                media.set_group_share_remote_uid(share_uid);
                // A remote share source is not a camera member, so it never
                // goes through MemberVideo. Subscribe immediately or the SFU
                // may withhold every screen frame until the UI requests a tile
                // that cannot exist without frames.
                if let Err(error) = media.request_group_video(share_uid) {
                    Self::log(&format!(
                        "group share subscribe {share_uid} failed: {error}"
                    ));
                }
            }
        }
        let (should_start, call_id, host_call, local_uid, audio_state, video_state) = {
            let Some(group) = self.group.as_mut() else {
                return;
            };
            let changed = group.share_screen_id != share_uid;
            group.share_screen_id = share_uid;
            group.share_requested_at = None;
            group.share_owner = if response.local_sharing {
                group.local_uid
            } else {
                response
                    .share_owner
                    .filter(|uid| *uid != group.local_uid)
                    .unwrap_or(share_uid)
            };
            group.share_last_frame_at = Some(Instant::now());
            if let Some(member) = group.members.remove(&share_uid.to_string()) {
                group.share_name = member.name;
                group.share_avatar = member.avatar;
            }
            (
                group.flags.sharing_screen && changed,
                group.call_id,
                group.host_call,
                group.local_uid,
                i32::from(group.audio.muted),
                i32::from(!group.camera.on),
            )
        };
        if should_start {
            // Register the allocated share UID with the room before opening the
            // dedicated SFU socket. Live SFUs ignore the share InitZRTP until
            // this 12044 status=1 has been received.
            self.emit(json!({
                "type":"sendSignal","command":12044,"data":{
                    "audioState":audio_state,
                    "callId":call_id,
                    "data":json_cpp(&json!({"shareScreenId":share_uid})),
                    "hostCall":host_call,
                    "status":1,
                    "userId":local_uid,
                    "videoState":video_state
                }
            }));
            if let Some(media) = self.media.as_ref() {
                if let Err(error) = media.start_group_share(share_uid) {
                    Self::log(&format!("could not start group share peer: {error}"));
                    self.stop_screen_capture();
                    self.ui_message(&json!({"type":"screenError","message":error}));
                    return;
                }
            }
            Self::log(&format!("group share peer {share_uid} requested"));
        }
        if !response.local_sharing {
            // Starting a remote share can make the SFU drop the sharer's
            // camera subscription. Re-request every camera that should still
            // be visible alongside the new screen tile.
            self.resubscribe_group_cameras();
        }
        self.group_update_status();
    }

    /// After a share starts/stops some SFUs drop the member's camera
    /// subscription. Re-send `VidQualReq` for every active camera so the peer
    /// receives camera frames immediately, without waiting for a new RTP
    /// source event or the next UI tile resize.
    fn resubscribe_group_cameras(&self) {
        let (local_uid, share_uid, members) = {
            let Some(group) = self.group.as_ref() else {
                return;
            };
            if group.phase != GroupPhase::Connected {
                return;
            }
            (
                group.local_uid,
                group.share_screen_id,
                group.members.clone(),
            )
        };
        let Some(media) = self.media.as_ref() else {
            return;
        };
        for (key, member) in members {
            let Ok(uid) = key.parse::<u32>() else {
                continue;
            };
            if uid == local_uid || uid == share_uid || member.state != "incall" || member.cam_off {
                continue;
            }
            media.forget_group_video(uid);
            if let Err(error) = media.request_group_video(uid) {
                Self::log(&format!("group camera resubscribe {uid} failed: {error}"));
            }
            if let Err(error) = media.request_peer_keyframe(Some(uid)) {
                Self::log(&format!("peer keyframe request failed: {error}"));
            }
        }
    }

    fn stop_group_screen_share(&mut self) {
        let stopped = self.group.as_mut().and_then(|group| {
            if !group.flags.sharing_screen {
                return None;
            }
            group.flags.sharing_screen = false;
            let announced = !std::mem::take(&mut group.flags.share_signal_pending);
            group.members.remove(&group.share_screen_id.to_string());
            let stop_signal = announced.then(|| {
                json!({
                    "audioState":i32::from(group.audio.muted),
                    "callId":group.call_id,
                    "data":json_cpp(&json!({"shareScreenId":group.share_screen_id})),
                    "hostCall":group.host_call,
                    "status":0,
                    "userId":group.local_uid,
                    "videoState":i32::from(!(group.camera.on || group.flags.sharing_screen))
                })
            });
            // The camera is still its own SFU stream during a group share, so
            // the user may have toggled it. Keep that current intent instead
            // of restoring the pre-share bit.
            let restore_camera = group.camera.on;
            group.camera.was_on = false;
            group.share_screen_id = 0;
            group.share_owner = 0;
            group.share_name.clear();
            group.share_avatar.clear();
            group.share_last_frame_at = None;
            group.share_requested_at = None;
            Some((stop_signal, restore_camera))
        });

        let Some((stop_signal, restore_camera)) = stopped else {
            return;
        };
        self.pending_group_share_frame = None;

        if let Some(media) = self.media.as_ref() {
            media.stop_group_share();
            media.set_group_share_remote_uid(0);
        }
        if let Some(data) = stop_signal {
            if let Some(media) = self.media.as_ref() {
                media.note_debug_event("group share stop sent");
            }
            self.emit(json!({"type":"sendSignal","command":12044,"data":data}));
        }

        let camera_on = if restore_camera {
            Self::start_camera_capture(self)
        } else {
            self.stop_camera_capture_with_reason("camera-off");
            false
        };
        if let Some(media) = self.media.as_ref() {
            media.note_debug_event(&format!(
                "group share stop camera_restore was_on={restore_camera} camera_on={camera_on}"
            ));
        }
        if let Some(group) = self.group.as_mut() {
            group.camera.on = camera_on;
        }
        if let Some(media) = self.media.as_ref() {
            if let Err(error) = media.set_group_camera(camera_on) {
                Self::log(&format!("group camera restore failed: {error}"));
            }
            if let Err(error) = media.send_group_video_quality_config() {
                Self::log(&format!(
                    "group VidQualConfig after screen share failed: {error}"
                ));
            }
            if camera_on {
                // set_group_camera is a no-op when the camera stayed on during
                // the share. The SFU still needs an immediate camera ping and
                // the peer decoders need a fresh IDR after the screen stream
                // goes away.
                if let Err(error) = media.refresh_group_camera() {
                    Self::log(&format!("group camera refresh failed: {error}"));
                }
                self.request_local_camera_keyframe();
                self.last_group_camera_keyframe = Some(Instant::now());
            }
        }
        if let Some(group) = self.group.as_mut() {
            // Give the peer's renderer one state tick to leave share mode before
            // announcing the restored camera.
            group.camera_state_reassert_at =
                camera_on.then(|| Instant::now() + Duration::from_secs(2));
        }
        self.group_broadcast(12098);
        self.group_update_status();
        self.resubscribe_group_cameras();
    }

    fn activate_screen_share(&mut self) {
        if self.screen_lifecycle.stop_ack_pending
            || self.screen.as_ref().is_some_and(ScreenCapture::is_stopping)
        {
            // A stopped portal can still report ready for a few ticks. Do not
            // restart a share the user just ended (this loop kept turning the
            // group camera off right after share).
            return;
        }
        if self
            .group
            .as_ref()
            .is_some_and(|group| group.flags.sharing_screen)
        {
            // The screen status tick repeats while a share is active; never
            // re-enter activation or it would stop the running capture.
            return;
        }
        if self.group.is_some() {
            self.activate_group_screen_share();
        } else {
            self.activate_call_screen_share();
        }
    }

    fn activate_group_screen_share(&mut self) {
        let details = self.group.as_mut().and_then(|group| {
            if group.phase != GroupPhase::Connected {
                return None;
            }
            group.flags.sharing_screen = true;
            group.share_owner = group.local_uid;
            // The remote must not see "sharing" seconds before the first
            // screen frame; hold the signal until capture produces one.
            group.flags.share_signal_pending = true;
            group.camera.was_on = group.camera.on;
            // Group camera and screen share are separate SFU streams. Keep the
            // camera stream alive during the share so the SFU never tears down
            // its subscription; otherwise camera RTP is not forwarded again
            // after the share ends, even when the user toggles the camera.
            Some(group.camera.was_on)
        });
        let Some(camera_was_on) = details else {
            self.stop_screen_capture();
            return;
        };
        self.pending_group_share_frame = None;
        if let Some(media) = self.media.as_ref() {
            if let Err(error) = media.send_group_video_quality_config() {
                Self::log(&format!(
                    "group VidQualConfig before screen share failed: {error}"
                ));
            }
            if camera_was_on {
                // Starting a share must not make the SFU drop the camera
                // subscription; reassert the camera bit and send a fresh IDR
                // while the screen peer is being established.
                if let Err(error) = media.refresh_group_camera() {
                    Self::log(&format!("group camera refresh failed: {error}"));
                }
                self.request_local_camera_keyframe();
                self.last_group_camera_keyframe = Some(Instant::now());
            }
        }
        self.group_update_status();
        self.ui_message(&json!({
            "type":"screenStarted",
            "cameraWasOn":camera_was_on,
            "requestId":self.screen_request_id
        }));
        // The portal chooser has returned and a frame is encoded, so the room
        // can allocate the share UID now without announcing a phantom share.
        self.request_group_share_signal();
        Self::log("group screen capture ready; announcing share");
    }

    fn request_group_share_signal(&mut self) {
        // Announce once per share: the capture status tick and the first frame
        // both reach this path.
        if !self
            .group
            .as_ref()
            .is_some_and(|group| group.flags.share_signal_pending)
        {
            return;
        }
        let Some((call_id, host_call, local_uid, audio_state, video_state)) =
            self.group.as_ref().map(|group| {
                (
                    group.call_id,
                    group.host_call,
                    group.local_uid,
                    i32::from(group.audio.muted),
                    i32::from(!(group.camera.on || group.flags.sharing_screen)),
                )
            })
        else {
            return;
        };
        let share_uid = self.group.as_ref().map_or(0, |group| group.share_screen_id);
        if let Some(group) = self.group.as_mut() {
            group.flags.share_signal_pending = false;
            group.share_requested_at = Some(Instant::now());
        }
        self.emit(json!({
            "type":"sendSignal","command":12044,"data":{
                "audioState":audio_state,
                "callId":call_id,
                "data":json_cpp(&json!({"shareScreenId":share_uid})),
                "hostCall":host_call,
                "status":1,
                "userId":local_uid,
                "videoState":video_state
            }
        }));
        self.group_broadcast(12098);
        self.group_update_status();
        if let Some(media) = self.media.as_ref() {
            media.note_debug_event(&format!(
                "group share request sent shareScreenId={share_uid}"
            ));
        }
        Self::log(&format!(
            "screen share -> ON (group, announced at capture start, share_uid={}, request_id={:?})",
            self.group.as_ref().map_or(0, |group| group.share_screen_id),
            self.screen_request_id
        ));
    }

    fn activate_call_screen_share(&mut self) {
        if self
            .call
            .as_ref()
            .is_some_and(|call| call.camera.sharing_screen)
        {
            // The screen status channel can deliver ready more than once.
            // Re-entering would stop the camera, reset was_on and send a
            // duplicate 12064/screenStarted pair.
            return;
        }
        self.stop_camera_capture_with_reason("screen-share");
        let (camera_was_on, data) = self.call.as_mut().map_or((false, None), |call| {
            if call.phase != CallPhase::InCall {
                return (false, None);
            }
            let camera_was_on = call.camera.on;
            call.camera.was_on = camera_was_on;
            call.camera.on = false;
            call.camera.sharing_screen = true;
            (
                camera_was_on,
                Some(json!({
                    "callId":call.id,
                    "status":1,
                    "uidTo":call.peer_id
                })),
            )
        });
        if let Some(data) = data {
            // Start the share and then keep the peer-visible video bit on while
            // screen frames replace camera frames. Never advertise camera-off
            // first: the phone can apply that trailing signal after the share
            // and show an avatar instead of the screen.
            self.emit(json!({"type":"sendSignal","command":12064,"data":data}));
            self.camera_state(true);
            self.sync_ui_state();
            self.ui_message(&json!({
                "type":"screenStarted",
                "cameraWasOn":camera_was_on,
                "requestId":self.screen_request_id
            }));
            Self::log(&format!(
                "screen share -> ON (call={:?}, group={:?}, request_id={:?}, camera_was_on={camera_was_on})",
                self.call.as_ref().map(|call| call.id),
                self.group.as_ref().map(|group| group.call_id),
                self.screen_request_id
            ));
        }
    }

    fn start_screen_capture(&mut self, source: Option<&str>, request_id: Option<&str>) {
        if self.screen.is_none() {
            // A prior call may have ended between the stop request and the
            // worker completion tick. A fresh user share is not that stop.
            self.screen_lifecycle.stop_ack_pending = false;
            self.screen_lifecycle.restart_pending = false;
            self.screen_lifecycle.first_frame_reported = false;
            self.screen_lifecycle.ready_since = None;
        }
        self.screen_request_id = request_id.map(str::to_owned);
        self.screen_lifecycle.first_frame_reported = false;
        self.screen_lifecycle.ready_since = None;
        let group_config = self
            .group
            .as_ref()
            .filter(|group| group.phase == GroupPhase::Connected)
            .map(|group| group.config.clone());
        let in_call = self
            .call
            .as_ref()
            .is_some_and(|call| call.phase == CallPhase::InCall && call.kind == 3);
        let audio_only_call = self
            .call
            .as_ref()
            .is_some_and(|call| call.phase == CallPhase::InCall && call.kind != 3);
        if !in_call && group_config.is_none() {
            let message = if audio_only_call {
                "Screen sharing requires a video call"
            } else {
                "Screen sharing requires an active call"
            };
            self.ui_message(&json!({
                "type":"screenError",
                "message":message,
                "requestId":request_id
            }));
            return;
        }
        let x11_session = crate::screen::is_x11_session();
        let source = match (x11_session, source) {
            (true, Some("monitor")) => Some("screen:0".to_string()),
            (true, Some("window")) => return self.ui_message(&json!({"type":"screenError","message":"Window selection requires choosing an X11 window first","requestId":request_id})),
            (false, Some("screen:0")) => Some("monitor".to_string()),
            (false, Some("window:select")) => Some("window".to_string()),
            (_, value) => value.map(str::to_owned),
        };
        Self::log(&format!("starting screen capture: backend={}, source={:?}, request_id={:?}, call_phase={:?}, call_type={:?}", if x11_session {"x11"} else {"wayland-portal"}, source, request_id, self.call.as_ref().map(|call| call.phase), self.call.as_ref().map(|call| call.kind)));
        let group_share = group_config.is_some();
        let media_config = group_config.unwrap_or_else(|| {
            self.call
                .as_ref()
                .map_or(Value::Null, |call| call.media_config.clone())
        });
        let (fps, bitrate) =
            screen_share_settings(&media_config, if group_share { 1500 } else { 1200 });
        let max_short = if group_share { 720 } else { 0 };
        let screen = ScreenCapture::start_with_source(fps, bitrate, max_short, source);
        match screen {
            Ok(screen) => {
                self.screen = Some(screen);
                Self::log(
                    "screen-capture worker spawned; notifying UI to compact after Rust acceptance",
                );
                self.ui_message(&json!({"type":"screenCaptureAccepted","requestId":request_id}));
                // Never announce the group share here: the portal chooser is
                // still open and a cancelled selection must not reach the room.
                // The ready status (first encoded frame) activates the share.
            }
            Err(error) => {
                Self::log(&format!("screen-capture worker spawn failed: {error}"));
                self.ui_message(
                    &json!({"type":"screenError","message":error,"requestId":request_id}),
                );
            }
        }
    }

    fn stop_screen_capture(&mut self) {
        if self.screen.is_some() {
            self.screen_lifecycle.stop_ack_pending = true;
        }
        self.screen_lifecycle.restart_pending = false;
        self.screen_lifecycle.ready_since = None;
        self.screen_restart_source = None;
        if self
            .group
            .as_ref()
            .is_some_and(|group| group.flags.sharing_screen)
        {
            self.stop_group_screen_share();
        }
        if let Some(screen) = self.screen.as_ref() {
            screen.stop();
            Self::log(&format!(
                "screen share -> OFF (call={:?}, group={:?}, restart_pending={})",
                self.call.as_ref().map(|call| call.id),
                self.group.as_ref().map(|group| group.call_id),
                self.screen_lifecycle.restart_pending
            ));
        }
    }

    fn camera_state(&mut self, camera_on: bool) {
        let Some(call) = self.call.as_ref() else {
            return;
        };
        if call.phase != CallPhase::InCall || call.kind != 3 {
            return;
        }
        let requested_camera_on = camera_on;
        let camera_on = camera_on || call.camera.sharing_screen;
        Self::log(&format!(
            "camera state sent to peer: call={}, requested={}, sharing_screen={}, effective={}, backend={:?}",
            call.id,
            requested_camera_on,
            call.camera.sharing_screen,
            camera_on,
            self.camera.as_ref().map(CameraCapture::backend_name)
        ));
        self.emit(json!({"type":"sendSignal","command":12006,"data":{
            "callId":call.id,"calleeId":call.peer_id,"data":"",
            "isOnCam":i32::from(camera_on),"isOnMic":-1
        }}));
    }

    fn mic_state(&mut self, mic_on: bool) {
        let Some(call) = self.call.as_ref() else {
            return;
        };
        if call.phase != CallPhase::InCall {
            return;
        }
        Self::log(&format!(
            "mic state sent to peer: call={}, mic={}, muted={}",
            call.id,
            if mic_on { "on" } else { "off" },
            call.audio.muted
        ));
        self.emit(json!({"type":"sendSignal","command":12006,"data":{
            "callId":call.id,"calleeId":call.peer_id,"data":"",
            "isOnCam":-1,"isOnMic":i32::from(!mic_on)
        }}));
    }

    fn ui_state_value(&self, phase: &str, status: &str, call: &Call) -> Value {
        let mut state = json!({
            "type":"state","phase":phase,"statusCode":status,
            "name":call.peer_name,"avatar":call.avatar,"video":call.kind == 3,
            "muted":call.audio.muted,"speakerOff":call.audio.speaker_off,
            "peerMuted":call.peer_media.muted,"peerCamOff":call.peer_media.camera_off,
            "peerSharing":call.peer_media.sharing,"sharing":call.camera.sharing_screen,
            "cameraOn":call.camera.on,"cameraWasOn":call.camera.was_on,
            "micVolume":self.media.as_ref().map_or(100, ZrtcMediaBackend::mic_volume),
            "micAutoGain":self.media.as_ref().is_none_or(ZrtcMediaBackend::mic_auto_gain),
            "selfAvatar":string_at(&self.local,"avatar").unwrap_or_default()
        });
        if let Some(started_at) = call.started_at {
            // Keep the legacy UI contract: since is an epoch-millisecond
            // timestamp, not an elapsed duration.
            state["since"] = json!(instant_to_unix_ms(started_at));
        }
        if let Some(code) = self.audio_notice_code() {
            state["noticeCode"] = json!(code);
        }
        state
    }

    fn ui_peer_state(&self) {
        if let Some(call) = self.call.as_ref() {
            self.ui_message(&self.ui_state_value(self.ui_phase(), self.ui_status_code(), call));
        }
    }

    fn on_audio_device_event(&mut self, kind: &str, recovered: bool) {
        // Media workers can outlive the call by a few ticks while they stop.
        // A late fault from the previous session must not leak a notice into
        // the next call, so device state only exists inside a session.
        if self.call.is_none() && self.group.is_none() {
            return;
        }
        Self::log(&format!(
            "audio device event: kind={kind}, recovered={recovered}"
        ));
        let changed = match (kind, recovered) {
            ("mic", false) => !std::mem::replace(&mut self.audio_faults.mic, true),
            ("speaker", false) => !std::mem::replace(&mut self.audio_faults.speaker, true),
            ("mic", true) => std::mem::replace(&mut self.audio_faults.mic, false),
            ("speaker", true) => std::mem::replace(&mut self.audio_faults.speaker, false),
            _ => false,
        };
        if !changed {
            return;
        }
        if !recovered {
            self.ui_message(&json!({"type":"audioFault","kind":kind}));
        }
        self.sync_audio_notice();
    }

    fn audio_notice_code(&self) -> Option<&'static str> {
        match (self.audio_faults.mic, self.audio_faults.speaker) {
            (true, true) => Some("audioMicSpeakerFailed"),
            (true, false) => Some("audioMicFailed"),
            (false, true) => Some("audioSpeakerFailed"),
            (false, false) => None,
        }
    }

    fn sync_audio_notice(&mut self) {
        if self.call.is_some() {
            self.sync_ui_state();
        } else if self.group.is_some() {
            self.group_update_status();
        }
    }

    fn sync_ui_state(&self) {
        if let Some(call) = self.call.as_ref() {
            self.ui_message(&self.ui_state_value(self.ui_phase(), self.ui_status_code(), call));
        }
    }

    fn ui_state(&self, phase: &str, status: &str) {
        if let Some(call) = self.call.as_ref() {
            crate::zcall_debug!(
                "[zcall-engine] ui state: phase={phase}, status={status}, call={}, call_phase={:?}",
                call.id,
                call.phase
            );
            self.ui_message(&self.ui_state_value(phase, status, call));
        }
    }

    fn ui_status(&self, status: &str, _params: Option<Value>) {
        if self.call.is_some() {
            self.ui_state(self.ui_phase(), status);
        }
    }

    const fn ui_phase(&self) -> &'static str {
        match self.phase {
            CallPhase::Idle => "ended",
            CallPhase::Outgoing | CallPhase::Ringing => "outgoing",
            CallPhase::Incoming => "incoming",
            CallPhase::Connecting => "connecting",
            CallPhase::InCall => "connected",
        }
    }

    fn ui_status_code(&self) -> &'static str {
        match self.phase {
            CallPhase::Idle => "ended",
            CallPhase::Outgoing => "calling",
            CallPhase::Ringing => "ringing",
            CallPhase::Incoming => {
                if self.call.as_ref().is_some_and(|call| call.kind == 3) {
                    "incomingVideo"
                } else {
                    "incomingVoice"
                }
            }
            CallPhase::Connecting => "connecting",
            CallPhase::InCall => "connected",
        }
    }

    fn ui_message(&self, message: &Value) {
        if let Some(ui) = self.ui.as_ref() {
            crate::zcall_debug!(
                "[zcall-engine] -> UI: type={}",
                message.get("type").and_then(Value::as_str).unwrap_or("?")
            );
            ui.send_message(message);
        }
    }

    fn emit(&mut self, frame: Value) {
        if crate::logging::debug_enabled() {
            let frame_type = frame.get("type").and_then(Value::as_str).unwrap_or("?");
            let command = frame
                .get("command")
                .map_or_else(|| "?".into(), std::string::ToString::to_string);
            let bytes = serde_json::to_string(&frame).map_or(0, |text| text.len());
            crate::zcall_debug!(
                "[zcall-engine] emit frame type={frame_type} command={command} bytes={bytes}"
            );
        }
        self.outgoing_frames.push(frame);
    }

    fn log(message: &str) {
        crate::zcall_log!("[zcall-engine] {message}");
    }
}

/// Whether an `advancedOptions` frame changed a saved backend preference.
///
/// The first frame after start only records the preference: Zalo sends it with
/// every init, so treating it as a change probed the audio devices at each
/// launch, outside any call.
fn backend_preference_changed<T: Copy + PartialEq>(observed: Option<T>, current: T) -> bool {
    observed.is_some_and(|observed| observed != current)
}

fn deep_number_at(value: &Value, key: &str) -> Option<i64> {
    match value {
        Value::Object(map) => map
            .get(key)
            .and_then(Value::as_i64)
            .or_else(|| map.values().find_map(|child| deep_number_at(child, key))),
        Value::Array(items) => items.iter().find_map(|child| deep_number_at(child, key)),
        Value::String(text) => serde_json::from_str::<Value>(text)
            .ok()
            .and_then(|parsed| deep_number_at(&parsed, key)),
        _ => None,
    }
}

fn screen_share_settings(config: &Value, default_kbps: u32) -> (u32, u32) {
    let bitrate = number_at(config, "maxShrScreenBr")
        .filter(|value| *value > 0)
        .and_then(|kbps| u32::try_from(kbps.saturating_mul(1000)).ok())
        .unwrap_or_else(|| default_kbps.saturating_mul(1000));
    let fps = number_at(config, "shrScreenFps")
        .and_then(|value| u32::try_from(value).ok())
        .unwrap_or(30)
        .clamp(15, 30);
    (fps, bitrate)
}

fn parse_json_value(value: Option<&Value>) -> Value {
    match value {
        Some(Value::String(text)) => serde_json::from_str(text).unwrap_or_else(|_| json!({})),
        Some(Value::Object(_)) => value.cloned().unwrap_or_else(|| json!({})),
        _ => json!({}),
    }
}

fn parse_json_any_value(value: Option<&Value>) -> Value {
    match value {
        Some(Value::String(text)) => serde_json::from_str(text).unwrap_or(Value::Null),
        Some(value) => value.clone(),
        None => Value::Null,
    }
}

/// The member-state values `ZaloCall` uses on the wire are not all documented;
/// InCall=3 is observable, the rest keep the closest spec state instead of
/// dropping the update.
/// The 12433 answer can map an invited Zalo id to the SFU uid while the
/// original invite placeholder is still in the roster. Fold it into the uid.
fn fold_aliased_invite(group: &mut GroupCall, uid: &str, update: &mut GroupMember) -> bool {
    let Some(invite_id) = group.invited.first().cloned() else {
        return false;
    };
    if group.member_id_aliases.get(&invite_id).map(String::as_str) != Some(uid) {
        return false;
    }
    let Some(invitee) = group.members.remove(&invite_id) else {
        return false;
    };
    if update.name.is_empty() {
        update.name.clone_from(&invitee.name);
    }
    if update.avatar.is_empty() {
        update.avatar.clone_from(&invitee.avatar);
    }
    group.pending_member_ids.retain(|id| id != &invite_id);
    true
}

struct GroupShareResponse {
    share_uid: u32,
    status: Option<i64>,
    share_owner: Option<u32>,
    local_sharing: bool,
}

struct AnsweredCall {
    call_id: u32,
    peer_id: String,
    remote_media_uid: u32,
    local_uid: u32,
    sess: String,
    server: Value,
    servers: Vec<Value>,
    call_type: u8,
    p2p_candidates: Vec<SocketAddr>,
    media_config: Value,
}

struct CallerAnswer {
    call_id: u32,
    call_type: u8,
    servers: Vec<Value>,
    sess: String,
    local_uid: u32,
    peer_uid: u32,
    media_config: Value,
}

fn build_incoming_group(
    data: &Value,
    incoming_id: u32,
    local_uid: u32,
    host_call: u32,
    call_type: u8,
    config: &crate::config::CallConfig,
) -> GroupCall {
    let setting = parse_json_value(data.get("callSetting"));
    let mut members = HashMap::new();
    if let Some(partners) = data.get("partnerInfo").and_then(Value::as_array) {
        for partner in partners {
            let uid = number_at(partner, "userId").unwrap_or(0).max(0) as u32;
            if uid == 0 || uid == local_uid {
                continue;
            }
            members.insert(
                uid.to_string(),
                GroupMember {
                    name: string_at(partner, "name").unwrap_or_default(),
                    avatar: string_at(partner, "avatar").unwrap_or_default(),
                    state: group_member_state(number_at(partner, "callState"), "ringing"),
                    muted: number_at(partner, "audioState") == Some(1),
                    cam_off: number_at(partner, "videoState") == Some(1),
                },
            );
        }
    }
    let interval = number_at(data, "interval").unwrap_or(10_000).max(1) as u64;
    let ping_interval = if interval < 1000 {
        Duration::from_millis(interval * 1000)
    } else {
        Duration::from_millis(interval)
    };
    let sess_id = string_at(&setting, "session")
        .or_else(|| string_at(data, "session"))
        .unwrap_or_default();
    let servers = setting
        .get("servers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    GroupCall {
        role: GroupRole::Callee,
        phase: GroupPhase::Incoming,
        call_id: incoming_id,
        host_call,
        group_id: number_at(data, "groupId").unwrap_or(0).max(0) as u32,
        group_id_str: value_string(data.get("groupId")),
        local_uid,
        call_type,
        sess_id,
        servers,
        config: config.effective(&parse_json_value(setting.get("zrtcConfig"))),
        title: string_at(data, "groupName").unwrap_or_else(|| "Cuộc gọi nhóm".into()),
        avatar: string_at(data, "groupAvatar").unwrap_or_default(),
        max_users: number_at(data, "maxUsers")
            .filter(|count| *count > 0)
            .unwrap_or(8) as u32,
        invited: Vec::new(),
        members,
        invite_by_uid: HashMap::new(),
        member_id_aliases: HashMap::new(),
        pending_member_ids: VecDeque::new(),
        pending_sfu_uids: VecDeque::new(),
        observed_sfu_uids: HashSet::new(),
        deadline: Some(Instant::now() + RING_TIMEOUT),
        started_at: None,
        next_ping_at: None,
        ping_pending_since: None,
        ping_misses: 0,
        camera_state_reassert_at: None,
        ping_interval,
        audio: GroupAudioFlags::default(),
        camera: GroupCameraFlags::default(),
        flags: GroupCallFlags::default(),
        share_screen_id: 0,
        share_owner: 0,
        share_name: String::new(),
        share_avatar: String::new(),
        share_last_frame_at: None,
        share_requested_at: None,
        disconnected_since: HashMap::new(),
    }
}

fn group_member_control_state(
    act: &str,
    data: &Value,
    mut next: GroupMember,
) -> Option<GroupMember> {
    match act {
        "group_broadcast" => {
            next.state = group_member_state(number_at(data, "callState"), &next.state);
            apply_group_member_av(data, &mut next);
        }
        "group_reject" | "group_declined" | "group_refuse" => {
            next.state = "declined".into();
        }
        "group_busy" => next.state = "busy".into(),
        "group_not_pickup" | "group_no_answer" => next.state = "notPickup".into(),
        "group_not_ringring" => next.state = "notRingring".into(),
        "group_leave" | "group_leave_call" | "group_member_leave" => {
            next.state = "left".into();
        }
        "group_disconnected" => next.state = "disconnected".into(),
        "group_mute" => next.muted = true,
        "group_unmute" => next.muted = false,
        "group_answer" => {
            next.state = "incall".into();
            apply_group_member_av(data, &mut next);
        }
        "group_ring_ring" => {
            next.state = "ringing".into();
            apply_group_member_av(data, &mut next);
        }
        _ => return None,
    }
    Some(next)
}

fn apply_group_member_av(data: &Value, member: &mut GroupMember) {
    if let Some(audio_state) = number_at(data, "audioState") {
        member.muted = audio_state == 1;
    }
    if let Some(video_state) = number_at(data, "videoState") {
        member.cam_off = video_state == 1;
    }
}

fn group_hidden_anonymous(group: &GroupCall) -> HashSet<String> {
    // Keep each original invite visible with the name/avatar supplied by Zalo.
    // A ring control may expose only an SFU UID; until signalling supplies an
    // authoritative Zalo-ID <-> SFU-UID pair, hide that anonymous UID rather
    // than replacing a named invite with a blank tile. This deliberately avoids
    // guessing identity from ring/roster order.
    let mapped_sfu_uids = group
        .member_id_aliases
        .values()
        .cloned()
        .collect::<HashSet<_>>();
    let pending_invite_count = group
        .invited
        .iter()
        .filter(|invite| {
            !group.member_id_aliases.contains_key(*invite)
                && group.members.get(*invite).is_some_and(|member| {
                    matches!(member.state.as_str(), "calling" | "ringing" | "incall")
                })
        })
        .count();
    group
        .members
        .iter()
        .filter_map(|(key, member)| {
            let uid = key.parse::<u32>().ok()?;
            (uid != group.local_uid
                && uid != group.share_screen_id
                && !group.invited.iter().any(|invite| invite == key)
                && !mapped_sfu_uids.contains(key)
                && member.name.is_empty()
                && member.avatar.is_empty())
            .then_some(key.clone())
        })
        .take(pending_invite_count)
        .collect()
}

fn group_invite_order(group: &GroupCall) -> HashMap<String, usize> {
    group
        .invited
        .iter()
        .enumerate()
        .map(|(index, invite)| (invite.clone(), index))
        .chain(
            group
                .member_id_aliases
                .iter()
                .filter_map(|(invite, mapped)| {
                    group
                        .invited
                        .iter()
                        .position(|id| id == invite)
                        .map(|index| (mapped.clone(), index))
                }),
        )
        .collect()
}

fn group_member_rows(group: &GroupCall, hidden: &HashSet<String>) -> Vec<(String, Value)> {
    group
        .members
        .iter()
        .filter(|(uid, member)| {
            matches!(
                member.state.as_str(),
                "calling"
                    | "ringing"
                    | "incall"
                    | "busy"
                    | "declined"
                    | "notPickup"
                    | "notRingring"
                    | "disconnected"
            ) && !hidden.contains(*uid)
                && !group.member_id_aliases.contains_key(*uid)
        })
        .map(|(uid, member)| {
            (
                uid.clone(),
                json!({
                    "src":uid,
                    "name":member.name,
                    "avatar":member.avatar,
                    "muted":member.muted,
                    "camOff":member.cam_off,
                    "sharing":group.share_owner == uid.parse::<u32>().ok().unwrap_or(0),
                    "state":member.state
                }),
            )
        })
        .collect()
}

fn group_member_state(value: Option<i64>, fallback: &str) -> String {
    match value {
        Some(0) => "calling".into(),
        Some(1) => "ringing".into(),
        Some(2) => "busy".into(),
        Some(3) => "incall".into(),
        Some(4) => "left".into(),
        Some(6) => "notPickup".into(),
        Some(7) => "notRingring".into(),
        Some(8) => "disconnected".into(),
        Some(_) => "declined".into(),
        None => fallback.to_owned(),
    }
}

fn group_call_state(state: &str) -> i32 {
    match state {
        "calling" => 0,
        "ringing" => 1,
        "busy" => 2,
        "left" => 4,
        "declined" => 5,
        "notPickup" => 6,
        "notRingring" => 7,
        "disconnected" => 8,
        _ => 3,
    }
}

/// Zalo's group picker answers with `{userId, avatar}` entries; older
/// builds answered with plain id strings.
fn picker_members(callee_ids: &[Value]) -> Vec<(String, String)> {
    callee_ids
        .iter()
        .filter_map(|value| {
            let id = value
                .as_str()
                .map(str::to_owned)
                .or_else(|| value.get("userId").map(|id| value_string(Some(id))))?;
            if id.is_empty() {
                return None;
            }
            let avatar = value
                .get("avatar")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            Some((id, avatar))
        })
        .collect()
}

fn group_invitee_pairs(to_id: &Value, noise: &Value, invited: &[String]) -> Vec<(u32, String)> {
    let to_id = parse_json_any_value(Some(to_id));
    let noise = parse_json_any_value(Some(noise));
    let mut pairs = Vec::new();
    let mut add_pair = |uid: Option<u32>, zalo_id: String| {
        if let Some(uid) = uid.filter(|uid| *uid != 0) {
            if invited.iter().any(|id| id == &zalo_id)
                && !pairs.iter().any(|(existing, _)| *existing == uid)
            {
                pairs.push((uid, zalo_id));
            }
        }
    };

    if let (Some(uids), Some(ids)) = (to_id.as_array(), noise.as_array()) {
        if uids.len() == ids.len() {
            for (uid, id) in uids.iter().zip(ids) {
                add_pair(
                    value_string(Some(uid)).parse::<u32>().ok(),
                    value_string(Some(id)),
                );
            }
        }
    } else if let Some(mapping) = noise.as_object() {
        for (key, value) in mapping {
            let value_id = value_string(Some(value));
            if invited.iter().any(|id| id == &value_id) {
                add_pair(key.parse::<u32>().ok(), value_id);
            } else if invited.iter().any(|id| id == key) {
                add_pair(value_string(Some(value)).parse::<u32>().ok(), key.clone());
            }
        }
    }
    pairs
}

fn merge_object(target: &mut Value, update: &Value) {
    if !target.is_object() {
        *target = json!({});
    }
    if let (Some(t), Some(u)) = (target.as_object_mut(), update.as_object()) {
        for (key, value) in u {
            t.insert(key.clone(), value.clone());
        }
    }
}

fn string_at(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(|v| v.as_str().map(str::to_owned))
}

/// Zalo can send a language tag such as `vi-VN`; the window only understands
/// the primary subtag.
fn zalo_locale(value: &str) -> Option<&'static str> {
    let primary = value.split(['-', '_']).next().unwrap_or(value);
    if primary.eq_ignore_ascii_case("vi") {
        Some("vi")
    } else if primary.eq_ignore_ascii_case("en") {
        Some("en")
    } else {
        None
    }
}

fn value_string(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn number_at(value: &Value, key: &str) -> Option<i64> {
    value
        .get(key)
        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
}

fn number_value(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

/// Relay candidates from an incoming call. Some senders put the IPv4 relay on
/// the call request and keep only IPv6/type fields in `extendData.serverAddr`,
/// so fold the request address into the first candidate and keep the rest.
fn incoming_server_candidates(extend: &Value, data: &Value) -> Vec<Value> {
    let mut servers = extend
        .get("serverAddr")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let rtp_address = data
        .get("rtpAddress")
        .filter(|value| !value.is_null())
        .cloned();
    let rtcp_address = data
        .get("rtcpAddress")
        .filter(|value| !value.is_null())
        .cloned();
    if let Some(first) = servers.first_mut().and_then(Value::as_object_mut) {
        let has_rtp = has_server_address(first, &["rtpaddr", "rtp", "rtpAddress"]);
        let has_rtcp = has_server_address(first, &["rtcpaddr", "rtcp", "rtcpAddress"]);
        if !has_rtp {
            if let Some(address) = rtp_address {
                first.insert("rtpaddr".into(), address);
            }
        }
        if !has_rtcp {
            if let Some(address) = rtcp_address {
                first.insert("rtcpaddr".into(), address);
            }
        }
    } else {
        servers.push(json!({
            "rtpaddr":rtp_address.unwrap_or(Value::Null),
            "rtcpaddr":rtcp_address.unwrap_or(Value::Null)
        }));
    }
    servers
}

fn has_server_address(map: &serde_json::Map<String, Value>, keys: &[&str]) -> bool {
    keys.iter().any(|key| {
        map.get(*key)
            .and_then(Value::as_str)
            .is_some_and(|address| !address.is_empty())
    })
}

fn rate_per_second(count: u64, seconds: f64) -> f64 {
    f64::from(u32::try_from(count).unwrap_or(u32::MAX)) / seconds
}

fn normalize_socket_addr(addr: SocketAddr) -> SocketAddr {
    match addr {
        SocketAddr::V6(v6) => v6
            .ip()
            .to_ipv4_mapped()
            .map_or(addr, |v4| SocketAddr::from((v4, v6.port()))),
        SocketAddr::V4(_) => addr,
    }
}

fn server_rtp_addresses(server: &Value) -> Vec<SocketAddr> {
    [
        "rtpaddr",
        "rtp",
        "rtpAddress",
        "rtpIPv6",
        "rtpaddrIPv6",
        "rtpAddressIPv6",
    ]
    .iter()
    .filter_map(|key| string_at(server, key))
    .flat_map(|text| {
        text.to_socket_addrs()
            .unwrap_or_else(|_| Vec::new().into_iter())
    })
    .map(normalize_socket_addr)
    .collect()
}

fn parse_server_addresses(servers: &[Value]) -> Vec<SocketAddr> {
    let prefer_ipv4 = crate::media::local_ipv4_available();
    servers
        .iter()
        .filter_map(|server| {
            let addresses = server_rtp_addresses(server);
            addresses
                .iter()
                .find(|addr| prefer_ipv4 && addr.is_ipv4() || !prefer_ipv4 && addr.is_ipv6())
                .copied()
                .or_else(|| addresses.first().copied())
        })
        .collect()
}

fn select_server(servers: &[Value], chosen: Option<SocketAddr>) -> Option<Value> {
    if let Some(chosen) = chosen {
        if let Some(server) = servers
            .iter()
            .find(|server| server_rtp_addresses(server).contains(&chosen))
        {
            return Some(server.clone());
        }
    }
    servers.first().cloned()
}

fn extend_data(
    server: &Value,
    call_type: u8,
    callee: bool,
    p2p: &[Value],
    enable_p2p: bool,
) -> Value {
    let rtp_address = server
        .get("rtpaddr")
        .or_else(|| server.get("rtp"))
        .cloned()
        .unwrap_or(json!(""));
    let rtcp_address = server
        .get("rtcpaddr")
        .or_else(|| server.get("rtcp"))
        .cloned()
        .unwrap_or(json!(""));
    let rtp_ipv6 = string_at(server, "rtpIPv6")
        .or_else(|| string_at(server, "rtpaddrIPv6"))
        .or_else(|| string_at(server, "rtpAddressIPv6"))
        .unwrap_or_default();
    let rtcp_ipv6 = string_at(server, "rtcpIPv6")
        .or_else(|| string_at(server, "rtcpaddrIPv6"))
        .or_else(|| string_at(server, "rtcpAddressIPv6"))
        .unwrap_or_default();
    json!({
        "callType":i32::from(call_type == 3),"fecTP":0,"gccAudio":1,"gccEarlyCall":0,"gccMode":1,
        "gccSVLR":1,"maxFT":60,"newZrtc":1,"p2p":p2p,"packetMode":2,"platform":2,
        "sP2P":i32::from(enable_p2p),"serverAddr":[{
            "rtcp":rtcp_address,
            "rtcpIPv6":rtcp_ipv6,
            "rtp":rtp_address,
            "rtpIPv6":rtp_ipv6,
            "tpType":0
        }],
        "spTcp":1,"srtcp":0,"srtpMode":1,"supportCallBusy":i32::from(!callee),
        "supportHevcDecode":0,"tpType":0,"select2side":i32::from(enable_p2p),
        "video":{"codec":[{"name":"h264","payload":97}]}
    })
}

fn parse_p2p_candidates(value: Option<&Value>) -> Vec<SocketAddr> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|candidate| {
            let ip = string_at(candidate, "ip")?;
            let port = number_at(candidate, "port")?;
            if port <= 0 || port > i64::from(u16::MAX) {
                return None;
            }
            let ip = ip
                .trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .ok()?;
            Some(SocketAddr::new(ip, port as u16))
        })
        .collect()
}

fn json_cpp(value: &Value) -> String {
    // serde_json::Map is ordered by key in the default build, matching JsonCpp.
    let mut text = serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string());
    text.push('\n');
    text
}

fn instant_to_unix_ms(instant: Instant) -> u64 {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    now_ms.saturating_sub(instant.elapsed().as_millis() as u64)
}

/// `bubble.reason` uses Electron's `MpDm` enum: 0 default, 1 callee busy,
/// 2 timeout after ringing, 3 callee reject, 4 caller cancel after ringing,
/// 5 caller cancel before ringing. `missed` follows the 406 log status:
/// 50 is a completed call, 103/160 are missed/rejected entries.
fn end_bubble(call: &Call, status: i32, close_code: Option<&str>) -> (bool, i32) {
    if call.phase == CallPhase::InCall || status == 50 || status == 0 {
        return (false, 0);
    }
    let reason = match close_code {
        Some("recipientBusy") => 1,
        Some("recipientDeclined" | "declined") => 3,
        Some("recipientNoAnswer" | "notPickup") => 2,
        Some("recipientUnreachable") => {
            if call.phase == CallPhase::Ringing {
                2
            } else {
                5
            }
        }
        Some("serverUnreachable" | "callFailed") => 0,
        _ if status == 103 => match call.phase {
            CallPhase::Ringing => 4,
            CallPhase::Outgoing => 5,
            _ => 2,
        },
        _ if status == 160 => match call.phase {
            CallPhase::Incoming => 3,
            _ => 0,
        },
        _ => 0,
    };
    (matches!(status, 103 | 160), reason)
}

fn elapsed_seconds_rounded(started_at: Option<Instant>) -> u64 {
    started_at.map_or(0, |instant| instant.elapsed().as_secs_f64().round() as u64)
}

fn new_call_id() -> u32 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    1_000_000_000 + (millis % 1_147_483_646) as u32
}

fn zalo_audio_device_selection(
    data: &Value,
    preferences: &crate::devices::DevicePrefs,
) -> (String, String) {
    let microphone = if data.get("autoAudioInput").and_then(Value::as_bool) == Some(true) {
        String::new()
    } else {
        data.get("defaultAudInputDevice")
            .and_then(|device| device.get("id"))
            .and_then(Value::as_str)
            .map_or_else(|| preferences.mic.clone(), str::to_owned)
    };
    let speaker = if data.get("autoAudioOutput").and_then(Value::as_bool) == Some(true) {
        String::new()
    } else {
        data.get("defaultAudOutputDevice")
            .and_then(|device| device.get("id"))
            .and_then(Value::as_str)
            .map_or_else(|| preferences.speaker.clone(), str::to_owned)
    };
    (microphone, speaker)
}

#[cfg(test)]
#[path = "../tests/engine.rs"]
mod tests;
