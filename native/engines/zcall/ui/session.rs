//! The single background thread: a Tokio current-thread runtime for the UI socket.
//!
//! Control messages are JSON lines; video frames are picked up from the shared
//! memory file written by the engine-side transport and handed to egui as raw
//! RGBA bytes.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::Arc;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

use crate::gui::command::{Action, UiCommand};
use crate::gui::events::{Devices, Event, FrameData, Message, NetworkState, ScreenSource};
use crate::gui::state::CallState;

const EVENT_QUEUE: usize = 32;

pub struct Session {
    commands: tokio::sync::mpsc::UnboundedSender<UiCommand>,
    events: Receiver<Event>,
}

impl Session {
    pub fn start(socket: PathBuf, ctx: egui::Context) -> Result<Self, String> {
        let (command_tx, command_rx) = tokio::sync::mpsc::unbounded_channel();
        let (event_tx, event_rx) = sync_channel(EVENT_QUEUE);
        std::thread::Builder::new()
            .name("zcall-ui-ipc".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_io()
                    .enable_time()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        crate::zcall_log!(
                            "[zcall-ui] cannot start current-thread runtime: {error}"
                        );
                        return;
                    }
                };
                runtime.block_on(ipc_loop(socket, command_rx, event_tx, ctx));
            })
            .map_err(|error| format!("cannot start UI IPC thread: {error}"))?;
        Ok(Self {
            commands: command_tx,
            events: event_rx,
        })
    }

    pub fn send(&self, command: UiCommand) {
        let _ = self.commands.send(command);
    }

    #[must_use]
    pub fn try_recv(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
}

async fn ipc_loop(
    socket: PathBuf,
    mut commands: tokio::sync::mpsc::UnboundedReceiver<UiCommand>,
    events: SyncSender<Event>,
    ctx: egui::Context,
) {
    let Some(stream) = connect(&socket).await else {
        crate::zcall_log!(
            "[zcall-ui] engine UI socket disappeared: {}",
            socket.display()
        );
        return;
    };
    let (read_half, mut write_half) = stream.into_split();
    let writer = tokio::spawn(async move {
        while let Some(command) = commands.recv().await {
            let bytes = encode(command);
            if write_half.write_all(&bytes).await.is_err() {
                break;
            }
            if write_half.write_all(b"\n").await.is_err() {
                break;
            }
        }
    });

    emit(&events, &ctx, Event::Connected);
    let mut reader = BufReader::new(read_half);
    let mut line = String::with_capacity(1024);
    loop {
        line.clear();
        match reader.read_line(&mut line).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if let Ok(value) = serde_json::from_str::<Value>(&line) {
                    dispatch(&value, &events, &ctx);
                }
            }
        }
    }
    writer.abort();
    emit(&events, &ctx, Event::Disconnected);
}

async fn connect(path: &Path) -> Option<UnixStream> {
    for _ in 0..100 {
        if let Ok(stream) = UnixStream::connect(path).await {
            return Some(stream);
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    None
}

fn emit(events: &SyncSender<Event>, ctx: &egui::Context, event: Event) {
    match events.try_send(event) {
        Ok(()) => ctx.request_repaint(),
        Err(TrySendError::Full(event)) => {
            if matches!(event, Event::Frame(_)) {
                return;
            }
            if events.send(event).is_ok() {
                ctx.request_repaint();
            }
        }
        Err(TrySendError::Disconnected(_)) => {}
    }
}

fn dispatch(value: &Value, events: &SyncSender<Event>, ctx: &egui::Context) {
    let Some(kind) = value.get("type").and_then(Value::as_str) else {
        return;
    };
    match kind {
        "state" | "language" | "devices" => dispatch_state(value, events, ctx),
        "frame" => dispatch_frame(value, events, ctx),
        "screenSources"
        | "screenSourceMode"
        | "screenCaptureAccepted"
        | "screenStarted"
        | "screenStopped"
        | "screenError" => dispatch_screen(value, kind, events, ctx),
        _ => dispatch_call(value, kind, events, ctx),
    }
}

fn dispatch_state(value: &Value, events: &SyncSender<Event>, ctx: &egui::Context) {
    match value.get("type").and_then(Value::as_str) {
        Some("state") => emit(
            events,
            ctx,
            Event::State(Box::new(CallState::from_json(value))),
        ),
        Some("language") => {
            if let Some(locale) = value.get("locale").and_then(Value::as_str) {
                emit(
                    events,
                    ctx,
                    Event::Message(Message::Language(locale.to_owned())),
                );
            }
        }
        Some("devices") => {
            let data = value.get("data").cloned().unwrap_or(Value::Null);
            emit(
                events,
                ctx,
                Event::Message(Message::Devices(Devices::from_json(&data))),
            );
        }
        _ => {}
    }
}

fn dispatch_frame(value: &Value, events: &SyncSender<Event>, ctx: &egui::Context) {
    let Some(path) = value.get("path").and_then(Value::as_str) else {
        return;
    };
    let width = value
        .get("width")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(0);
    let height = value
        .get("height")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(0);
    if width == 0 || height == 0 || width.saturating_mul(height) > 3840 * 2160 {
        return;
    }
    let Ok(pixels) = std::fs::read(path) else {
        return;
    };
    if pixels.len() != width * height * 4 {
        return;
    }
    emit(
        events,
        ctx,
        Event::Frame(FrameData {
            local: value.get("local").and_then(Value::as_bool).unwrap_or(false),
            src: value
                .get("src")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0),
            width,
            height,
            sequence: value.get("seq").and_then(Value::as_u64).unwrap_or(0),
            pixels,
        }),
    );
}

fn dispatch_screen(value: &Value, kind: &str, events: &SyncSender<Event>, ctx: &egui::Context) {
    let message = match kind {
        "screenSources" => Message::ScreenSources(screen_sources(value)),
        "screenSourceMode" => Message::ScreenSourceMode(
            value
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or("window")
                .to_owned(),
        ),
        "screenCaptureAccepted" => Message::ScreenCaptureAccepted {
            request_id: request_id(value),
        },
        "screenStarted" => Message::ScreenStarted {
            request_id: request_id(value),
            camera_was_on: value
                .get("cameraWasOn")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        },
        "screenStopped" => Message::ScreenStopped {
            request_id: request_id(value),
        },
        "screenError" => Message::ScreenError {
            request_id: request_id(value),
            message: value
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("screen sharing failed")
                .to_owned(),
        },
        _ => return,
    };
    emit(events, ctx, Event::Message(message));
}

fn dispatch_call(value: &Value, kind: &str, events: &SyncSender<Event>, ctx: &egui::Context) {
    let message = match kind {
        "close" => Message::Close {
            status_code: value
                .get("statusCode")
                .and_then(Value::as_str)
                .unwrap_or("ended")
                .to_owned(),
            status_params: value.get("statusParams").cloned().unwrap_or(Value::Null),
        },
        "hide" => Message::Hide,
        "focus" => Message::Focus,
        "audioFault" => Message::AudioFault(
            value
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("mic")
                .to_owned(),
        ),
        "speaking" => Message::Speaking {
            src: value
                .get("uid")
                .or_else(|| value.get("src"))
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0),
            on: value.get("on").and_then(Value::as_bool).unwrap_or(false),
        },
        "micLevel" => Message::MicLevel(level(value.get("level"))),
        "micVolume" => Message::MicVolume(level(value.get("volume"))),
        "cameraError" => Message::CameraError(
            value
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("camera failed")
                .to_owned(),
        ),
        "cameraReady" => Message::CameraReady,
        "networkNotice" => Message::Network(match value.get("state").and_then(Value::as_str) {
            Some("unstable") => NetworkState::Unstable,
            Some("switching") => NetworkState::Switching,
            _ => NetworkState::Stable,
        }),
        "notice" => {
            let Some(code) = value.get("code").and_then(Value::as_str) else {
                return;
            };
            Message::Notice(code.to_owned())
        }
        _ => return,
    };
    emit(events, ctx, Event::Message(message));
}

fn screen_sources(value: &Value) -> Vec<ScreenSource> {
    value
        .get("windows")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |items| {
            items
                .iter()
                .map(|item| ScreenSource {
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
}

fn request_id(value: &Value) -> String {
    value
        .get("requestId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn level(value: Option<&Value>) -> u8 {
    value
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
        .map_or(0, |value| value.clamp(0.0, 100.0) as u8)
}

fn encode(command: UiCommand) -> Vec<u8> {
    match command {
        UiCommand::Raw(bytes) => bytes.to_vec(),
        UiCommand::Action(action) => action_json(action).to_string().into_bytes(),
    }
}

fn action_json(action: Action) -> Value {
    match action {
        Action::Hangup => json!({"action":"hangup"}),
        Action::Mute { on } => json!({"action":"mute","on":on}),
        Action::Camera { on } => json!({"action":"camera","on":on}),
        Action::Speaker { off } => json!({"action":"speaker","on":off}),
        Action::InviteMembers => json!({"action":"inviteMembers"}),
        Action::Accept { cam_off } => json!({"action":"accept","camStartOff":cam_off}),
        Action::Reject => json!({"action":"reject"}),
        Action::ScreenStartMonitor { request } => json!({
            "action":"screen","on":true,"source":"monitor","requestId":request.to_string()
        }),
        Action::ScreenStop => json!({"action":"screen","on":false}),
        Action::ListScreenSources => json!({"action":"listScreenSources"}),
        Action::Tile { src, width } => {
            json!({"action":"tile","src":src,"width":width})
        }
        Action::Keyframe => json!({"action":"keyframe"}),
        Action::ListDevices => json!({"action":"listDevices","requestId":"ui-devices"}),
        Action::MicVolume { value } => json!({"action":"micVolume","value":value}),
        Action::MicAutoGain { on } => json!({"action":"micAutoGain","on":on}),
        Action::Log(text) => json!({"action":"log","text":text}),
    }
}

#[must_use]
pub fn device_action(kind: &str, id: &str, label: &str) -> Vec<u8> {
    json!({"action":"device","kind":kind,"id":id,"label":label})
        .to_string()
        .into_bytes()
}

#[must_use]
pub fn screen_window_action(id: &str, request: u32) -> Vec<u8> {
    json!({
        "action":"screen","on":true,"source":id,"requestId":request.to_string()
    })
    .to_string()
    .into_bytes()
}

#[must_use]
pub fn raw_action(value: &Value) -> UiCommand {
    UiCommand::Raw(Arc::from(value.to_string().into_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_controls_map_to_engine_actions() {
        assert_eq!(action_json(Action::Hangup)["action"], "hangup");
        assert_eq!(action_json(Action::Mute { on: true })["on"], true);
        assert_eq!(action_json(Action::Camera { on: false })["on"], false);
        assert_eq!(action_json(Action::Speaker { off: true })["on"], true);
        assert_eq!(
            action_json(Action::Accept { cam_off: true })["camStartOff"],
            true
        );
        assert_eq!(action_json(Action::Reject)["action"], "reject");
        assert_eq!(
            action_json(Action::InviteMembers)["action"],
            "inviteMembers"
        );
        assert_eq!(action_json(Action::ScreenStop)["on"], false);
        assert_eq!(action_json(Action::MicVolume { value: 42 })["value"], 42);
        assert_eq!(action_json(Action::MicAutoGain { on: false })["on"], false);
        assert_eq!(action_json(Action::Tile { src: 7, width: 640 })["src"], 7);
        assert_eq!(
            action_json(Action::ScreenStartMonitor { request: 3 })["source"],
            "monitor"
        );
    }
}
