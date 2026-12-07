//! Call state received from the Rust engine.

use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Phase {
    #[default]
    Ended,
    Incoming,
    Outgoing,
    Connecting,
    Connected,
}

impl Phase {
    #[must_use]
    pub fn parse(value: &str) -> Self {
        match value {
            "incoming" => Self::Incoming,
            "outgoing" => Self::Outgoing,
            "connecting" => Self::Connecting,
            "connected" => Self::Connected,
            _ => Self::Ended,
        }
    }
}

#[derive(Clone, Default, Debug)]
pub struct Params {
    pub inviter: String,
    pub duration: Option<u64>,
    pub count: Option<u32>,
    pub names: Vec<String>,
}

impl Params {
    #[must_use]
    pub fn from_json(value: Option<&Value>) -> Self {
        let Some(value) = value else {
            return Self::default();
        };
        let names = value
            .get("names")
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            });
        Self {
            inviter: string_at(value, "inviter").unwrap_or_default(),
            duration: value.get("duration").and_then(Value::as_u64).or_else(|| {
                value
                    .get("duration")
                    .and_then(Value::as_f64)
                    .and_then(|value| {
                        if value.is_finite() && value >= 0.0 {
                            Some(value as u64)
                        } else {
                            None
                        }
                    })
            }),
            count: value
                .get("count")
                .and_then(Value::as_u64)
                .and_then(|value| u32::try_from(value).ok()),
            names,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MemberMedia {
    pub muted: bool,
    pub cam_off: bool,
    pub sharing: bool,
}

#[derive(Clone, Default, Debug)]
pub struct Member {
    pub src: String,
    pub name: String,
    pub avatar: String,
    pub state: String,
    pub media: MemberMedia,
    pub screen: bool,
    pub owner_uid: u32,
}

impl Member {
    #[must_use]
    pub fn from_json(value: &Value) -> Self {
        Self {
            src: string_at(value, "src").unwrap_or_default(),
            name: string_at(value, "name").unwrap_or_default(),
            avatar: string_at(value, "avatar").unwrap_or_default(),
            state: string_at(value, "state").unwrap_or_default(),
            media: MemberMedia {
                muted: value.get("muted").and_then(Value::as_bool).unwrap_or(false),
                cam_off: value
                    .get("camOff")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                sharing: value
                    .get("sharing")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            },
            screen: value
                .get("screen")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            owner_uid: value
                .get("ownerUid")
                .and_then(Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
                .unwrap_or(0),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CallFlags {
    pub video: bool,
    pub group: bool,
    pub host: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct LocalMedia {
    pub sharing: bool,
    pub camera_on: bool,
    pub camera_was_on: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AudioState {
    pub muted: bool,
    pub speaker_off: bool,
    pub mic_auto_gain: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PeerMedia {
    pub muted: bool,
    pub cam_off: bool,
    pub sharing: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CallSession {
    pub cam_start_off: bool,
    pub resume: bool,
}

#[derive(Clone, Debug)]
pub struct CallState {
    pub phase: Phase,
    pub name: String,
    pub avatar: String,
    pub self_avatar: String,
    pub flags: CallFlags,
    pub local: LocalMedia,
    pub audio: AudioState,
    pub peer: PeerMedia,
    pub session: CallSession,
    pub self_uid: u32,
    pub since_ms: Option<u64>,
    pub status_code: String,
    pub status_params: Params,
    pub notice_code: String,
    pub notice_params: Params,
    pub members: Vec<Member>,
    pub mic_volume: u8,
    pub network_kbps: Option<u32>,
}

impl Default for CallState {
    fn default() -> Self {
        Self {
            phase: Phase::Ended,
            name: String::new(),
            avatar: String::new(),
            self_avatar: String::new(),
            flags: CallFlags::default(),
            local: LocalMedia::default(),
            audio: AudioState::default(),
            peer: PeerMedia::default(),
            session: CallSession::default(),
            self_uid: 0,
            since_ms: None,
            status_code: String::new(),
            status_params: Params::default(),
            notice_code: String::new(),
            notice_params: Params::default(),
            members: Vec::new(),
            mic_volume: 100,
            network_kbps: None,
        }
    }
}

impl CallState {
    #[must_use]
    pub fn from_json(value: &Value) -> Self {
        let mut state = Self::default();
        state.apply_json(value);
        state
    }

    pub fn apply_json(&mut self, value: &Value) {
        self.phase = Phase::parse(
            value
                .get("phase")
                .and_then(Value::as_str)
                .unwrap_or("ended"),
        );
        self.name = string_at(value, "name").unwrap_or_default();
        self.avatar = string_at(value, "avatar").unwrap_or_default();
        self.self_avatar = string_at(value, "selfAvatar").unwrap_or_default();
        self.flags.video = bool_at(value, "video");
        self.flags.group = bool_at(value, "group");
        self.flags.host = bool_at(value, "host");
        self.local.sharing = bool_at(value, "sharing");
        self.local.camera_on = bool_at(value, "cameraOn");
        self.local.camera_was_on = bool_at(value, "cameraWasOn");
        self.session.cam_start_off = bool_at(value, "camStartOff");
        self.audio.muted = bool_at(value, "muted");
        self.audio.speaker_off = bool_at(value, "speakerOff");
        self.audio.mic_auto_gain = value
            .get("micAutoGain")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        self.peer.muted = bool_at(value, "peerMuted");
        self.peer.cam_off = bool_at(value, "peerCamOff");
        self.peer.sharing = bool_at(value, "peerSharing");
        self.self_uid = value
            .get("selfUid")
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .unwrap_or(0);
        self.session.resume = bool_at(value, "resume");
        self.since_ms = value.get("since").and_then(Value::as_u64);
        self.status_code = string_at(value, "statusCode").unwrap_or_default();
        self.status_params = Params::from_json(value.get("statusParams"));
        self.notice_code = string_at(value, "noticeCode").unwrap_or_default();
        self.notice_params = Params::from_json(value.get("noticeParams"));
        self.mic_volume = value
            .get("micVolume")
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite())
            .map_or(100, |value| value.round().clamp(0.0, 100.0) as u8);
        self.network_kbps = value
            .get("networkKbps")
            .or_else(|| value.get("bitrateKbps"))
            .and_then(Value::as_u64)
            .and_then(|kbps| u32::try_from(kbps).ok());
        if let Some(members) = value.get("members").and_then(Value::as_array) {
            self.members.clear();
            self.members.reserve(members.len());
            for member in members {
                self.members.push(Member::from_json(member));
            }
        }
    }

    #[must_use]
    pub const fn is_ended(&self) -> bool {
        matches!(self.phase, Phase::Ended)
    }

    #[must_use]
    pub const fn is_incoming(&self) -> bool {
        matches!(self.phase, Phase::Incoming)
    }

    #[must_use]
    pub const fn is_connected(&self) -> bool {
        matches!(self.phase, Phase::Connected)
    }

    #[must_use]
    pub const fn has_video(&self) -> bool {
        self.flags.video || self.flags.group
    }

    #[must_use]
    pub fn member_by_src(&self, src: u32) -> Option<&Member> {
        let key = src.to_string();
        self.members.iter().find(|member| member.src == key)
    }
}

#[must_use]
pub fn string_at(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

#[must_use]
pub fn bool_at(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_the_engine_state_contract() {
        let state = CallState::from_json(&json!({
            "type":"state","phase":"connected","name":"An","video":true,
            "muted":false,"since":1_700_000_000_000u64,
            "statusCode":"groupParticipants",
            "statusParams":{"count":2,"names":["Bình"]},
            "members":[{"src":"41","name":"Bình","muted":true,"camOff":true}]
        }));
        assert_eq!(state.phase, Phase::Connected);
        assert_eq!(state.name, "An");
        assert!(state.flags.video);
        assert_eq!(state.status_params.count, Some(2));
        assert_eq!(state.members[0].src, "41");
        assert!(state.members[0].media.muted);
    }

    #[test]
    fn incoming_voice_and_video_phases_are_distinct() {
        assert_eq!(Phase::parse("incoming"), Phase::Incoming);
        assert_eq!(Phase::parse("outgoing"), Phase::Outgoing);
        assert_eq!(Phase::parse("connecting"), Phase::Connecting);
        assert_eq!(Phase::parse("connected"), Phase::Connected);
        assert_eq!(Phase::parse(""), Phase::Ended);
    }
}
