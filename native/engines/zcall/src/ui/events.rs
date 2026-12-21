//! Events and decoded device inventories handed from the UI session thread to egui.

use std::time::Instant;

use serde_json::Value;

use crate::ui::state::CallState;

#[derive(Clone, Debug, Default)]
pub struct Device {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug, Default)]
pub struct Devices {
    pub cameras: Vec<Device>,
    pub mics: Vec<Device>,
    pub speakers: Vec<Device>,
    pub default_mic: String,
    pub default_speaker: String,
    pub preferred_mic: String,
    pub preferred_speaker: String,
    pub preferred_camera: String,
}

impl Devices {
    #[must_use]
    pub fn from_json(value: &Value) -> Self {
        let parse = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_array)
                .map_or_else(Vec::new, |items| {
                    items
                        .iter()
                        .map(|item| Device {
                            id: item
                                .get("id")
                                .and_then(Value::as_str)
                                .map_or_else(String::new, str::to_owned),
                            label: item
                                .get("label")
                                .and_then(Value::as_str)
                                .map_or_else(String::new, str::to_owned),
                        })
                        .collect()
                })
        };
        let prefs = value.get("prefs").cloned().unwrap_or(Value::Null);
        Self {
            cameras: parse("cameras"),
            mics: parse("mics"),
            speakers: parse("speakers"),
            default_mic: value
                .get("defaultMic")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            default_speaker: value
                .get("defaultSpeaker")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            preferred_mic: prefs
                .get("mic")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            preferred_speaker: prefs
                .get("speaker")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            preferred_camera: prefs
                .get("camera")
                .and_then(|camera| camera.get("id"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        }
    }

    #[must_use]
    pub fn camera_label(&self, id: &str) -> &str {
        self.cameras
            .iter()
            .find(|device| device.id == id)
            .map_or("", |device| device.label.as_str())
    }

    #[must_use]
    pub fn mic_label(&self, id: &str) -> &str {
        self.mics
            .iter()
            .find(|device| device.id == id)
            .map_or("", |device| device.label.as_str())
    }

    #[must_use]
    pub fn speaker_label(&self, id: &str) -> &str {
        self.speakers
            .iter()
            .find(|device| device.id == id)
            .map_or("", |device| device.label.as_str())
    }
}

#[derive(Clone, Debug, Default)]
pub struct ScreenSource {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum NetworkState {
    #[default]
    Stable,
    Unstable,
    Switching,
}

#[derive(Clone, Debug)]
pub enum Message {
    Close {
        status_code: String,
        status_params: Value,
    },
    Language(String),
    Hide,
    Focus,
    AudioFault(String),
    Speaking {
        src: u32,
        on: bool,
    },
    MicLevel(u8),
    MicVolume(u8),
    CameraError(String),
    CameraReady,
    Network(NetworkState),
    Notice(String),
    ScreenSources(Vec<ScreenSource>),
    ScreenSourceMode(String),
    ScreenCaptureAccepted {
        request_id: String,
    },
    ScreenStarted {
        request_id: String,
        camera_was_on: bool,
    },
    ScreenStopped {
        request_id: String,
    },
    ScreenError {
        request_id: String,
        message: String,
    },
    Devices(Devices),
}

#[derive(Debug)]
pub struct FrameData {
    pub local: bool,
    pub src: u32,
    pub width: usize,
    pub height: usize,
    pub sequence: u64,
    pub captured_at: Instant,
    pub pixels: Vec<u8>,
}

#[derive(Debug)]
pub enum Event {
    State(Box<CallState>),
    Message(Message),
    Frame(FrameData),
    Connected,
    Disconnected,
}
