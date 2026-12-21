//! egui call UI and the in-process transport that feeds it.
//!
//! The call window and the incoming-call notice live in this process, like
//! `zcap`: egui runs on the main thread and the call engine runs on a worker
//! thread next to it. The two exchange control messages and video frames over
//! Tokio channels;

#![forbid(unsafe_code)]

mod app;
mod assets;
mod audio;
mod channel;
mod command;
mod decoder;
pub mod encoder;
mod events;
mod i18n;
mod layout;
mod logging;
mod paint;
mod session;
mod size;
mod state;
pub mod theme;
mod window;

use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Deserialize, Clone)]
pub struct UiAction {
    pub action: String,
    #[serde(default)]
    pub on: Option<bool>,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(rename = "camStartOff", default)]
    pub cam_start_off: Option<bool>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub value: Option<f64>,
    #[serde(default, rename = "requestId")]
    pub request_id: Option<String>,
    #[serde(default)]
    pub data: Option<Value>,
    #[serde(default)]
    pub screen: Option<bool>,
    #[serde(default)]
    pub w: Option<u32>,
    #[serde(default)]
    pub h: Option<u32>,
    #[serde(default)]
    pub src: Option<u32>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default, rename = "userId")]
    pub user_id: Option<String>,
}

/// Transport contract consumed by the call engine.
pub trait UiTransport: Send + Sync {
    fn try_recv_action(&self) -> Option<UiAction>;
    fn send_message(&self, message: &Value);
    fn send_video_frame(&self, key: bool, codec: &str, data: &[u8], src: Option<u32>);
    fn send_local_video_frame(&self, key: bool, codec: &str, data: &[u8], src: Option<u32>);
}

/// Useful for embedding and deterministic core tests without a frontend.
#[derive(Default)]
pub struct NullUiTransport;

impl UiTransport for NullUiTransport {
    fn try_recv_action(&self) -> Option<UiAction> {
        None
    }
    fn send_message(&self, _message: &Value) {}
    fn send_video_frame(&self, _key: bool, _codec: &str, _data: &[u8], _src: Option<u32>) {}
    fn send_local_video_frame(&self, _key: bool, _codec: &str, _data: &[u8], _src: Option<u32>) {}
}

pub use channel::{channel, InProcessUiTransport, Outbound, UiInbox};
pub use i18n::Locale;

/// Which surface the first call state asks for. The helper opens exactly one
/// window, only when a call needs it; there is no window at application start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WindowKind {
    Incoming { video: bool, no_answer: bool },
    Voice,
    Video,
}

impl WindowKind {
    #[must_use]
    pub fn from_state(value: &Value) -> Self {
        let state = state::CallState::from_json(value);
        if state.phase == state::Phase::Incoming {
            let no_answer = state.status_code == "incomingGroupUnsupported";
            Self::Incoming {
                video: state.flags.video && !no_answer,
                no_answer,
            }
        } else if state.flags.group || state.flags.video {
            Self::Video
        } else {
            Self::Voice
        }
    }

    #[must_use]
    pub fn size(self) -> [f32; 2] {
        let size = match self {
            Self::Incoming { video, no_answer } => size::incoming(video, no_answer),
            Self::Voice => size::voice(),
            Self::Video => size::video(),
        };
        [size.x, size.y]
    }
}

/// Title shown before the first frame: `Zalo Call - <latest state name>`.
///
/// The fallback is `Zalo Call - Zalo`, then the peer name replaces `Zalo`
/// before the window is created.
fn initial_title(backlog: &[Outbound]) -> String {
    let peer = backlog.iter().rev().find_map(|message| match message {
        Outbound::Json(value) if value.get("type").and_then(Value::as_str) == Some("state") => {
            value
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
        }
        _ => None,
    });
    format!("Zalo Call - {}", peer.as_deref().unwrap_or("Zalo"))
}

struct RunInput {
    assets: assets::Assets,
    inbox: UiInbox,
    backlog: Vec<Outbound>,
    locale: Locale,
}

fn ui_error(message: &str) -> Box<dyn std::error::Error + Send + Sync> {
    Box::new(std::io::Error::other(message.to_owned()))
}

/// Run the one window the first call state asked for.
///
/// A physical GPU must provide the glow context. Only when that attempt fails
/// (or when the machine has no DRM render node at all) does eframe retry with
/// its software-capable policy.
pub fn run(
    inbox: UiInbox,
    backlog: Vec<Outbound>,
    kind: WindowKind,
    locale: Locale,
) -> Result<(), String> {
    logging::install();
    let assets = assets::Assets::locate(None)
        .ok_or_else(|| "call UI assets were not found next to the executable".to_string())?;
    let title = initial_title(&backlog);
    let shared = std::sync::Arc::new(std::sync::Mutex::new(Some(RunInput {
        assets,
        inbox,
        backlog,
        locale,
    })));
    let mut last_error = String::new();
    for acceleration in window::acceleration_attempts() {
        let options = window::native_options_with_acceleration(kind, &title, acceleration);
        let creator_state = std::sync::Arc::clone(&shared);
        let creator_title = title.clone();
        let result = eframe::run_native(
            "Zalo Call",
            options,
            Box::new(move |cc| {
                let mut slot = creator_state
                    .lock()
                    .map_err(|_| ui_error("call UI state lock poisoned"))?;
                let input = slot
                    .take()
                    .ok_or_else(|| ui_error("call UI state already consumed"))?;
                drop(slot);
                app::App::new(
                    cc,
                    input.assets,
                    input.inbox,
                    input.backlog,
                    input.locale,
                    creator_title,
                )
                .map(|app| Box::new(app) as Box<dyn eframe::App>)
                .map_err(|error| {
                    Box::new(std::io::Error::other(error))
                        as Box<dyn std::error::Error + Send + Sync>
                })
            }),
        );
        match result {
            Ok(()) => return Ok(()),
            Err(error) => {
                last_error = error.to_string();
                let consumed = shared.lock().map_or(true, |slot| slot.is_none());
                crate::logging::log(format_args!(
                    "[zcall-ui] eframe glow attempt {acceleration:?} failed: {last_error}"
                ));
                if consumed {
                    break;
                }
            }
        }
    }
    Err(last_error)
}

#[cfg(test)]
mod title_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn window_title_uses_the_latest_state_name() {
        let peer = "Test Peer";
        let backlog = vec![
            Outbound::Json(json!({"type":"state","name":"Old Name"})),
            Outbound::Json(json!({"type":"state","name":peer})),
        ];
        assert_eq!(initial_title(&backlog), format!("Zalo Call - {peer}"));
        assert_eq!(initial_title(&[]), "Zalo Call - Zalo");
    }
}

#[cfg(test)]
#[path = "../tests/ui/window_kind.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/ui/mod.rs"]
mod transport_tests;
