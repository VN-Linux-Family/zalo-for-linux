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
mod events;
mod i18n;
mod layout;
mod paint;
mod session;
mod state;
mod theme;

use eframe::egui;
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
        match self {
            Self::Incoming { video, no_answer } => {
                let size = layout::incoming_size(video, no_answer);
                [size.x, size.y]
            }
            Self::Voice => {
                let size = layout::voice_size(egui::vec2(1920.0, 1080.0));
                [size.x, size.y]
            }
            Self::Video => {
                let size = layout::video_size(egui::vec2(1920.0, 1080.0));
                [size.x, size.y]
            }
        }
    }
}

/// Run the one window the first call state asked for.
pub fn run(
    inbox: UiInbox,
    backlog: Vec<Outbound>,
    kind: WindowKind,
    locale: Locale,
) -> Result<(), String> {
    let assets = assets::Assets::locate(None)
        .ok_or_else(|| "call UI assets were not found next to the executable".to_string())?;
    let incoming = matches!(kind, WindowKind::Incoming { .. });
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(kind.size())
            .with_decorations(!incoming)
            .with_resizable(false)
            .with_always_on_top()
            .with_title(if incoming { "Zalo" } else { "Zalo Call" }),
        renderer: eframe::Renderer::Glow,
        multisampling: 0,
        depth_buffer: 0,
        stencil_buffer: 0,
        centered: false,
        persist_window: false,
        system_font_fallback: false,
        dithering: false,
        glow_options: eframe::egui_glow::GlowConfiguration {
            vsync: true,
            hardware_acceleration: eframe::egui_glow::HardwareAcceleration::Required,
            ..Default::default()
        },
        ..Default::default()
    };
    eframe::run_native(
        "Zalo Call",
        options,
        Box::new(move |cc| {
            app::App::new(cc, assets, inbox, backlog, locale)
                .map(|app| Box::new(app) as Box<dyn eframe::App>)
                .map_err(|error| {
                    Box::new(std::io::Error::other(error))
                        as Box<dyn std::error::Error + Send + Sync>
                })
        }),
    )
    .map_err(|error| error.to_string())
}

#[cfg(test)]
#[path = "../tests/ui/window_kind.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/ui/mod.rs"]
mod transport_tests;
