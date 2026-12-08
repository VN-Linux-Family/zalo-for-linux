//! The single background thread: a Tokio current-thread runtime over the
//! in-process engine channels. Control messages arrive as JSON values; H.264
//! frames are decoded here and handed to egui as raw RGBA bytes.

use std::collections::BTreeMap;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::Arc;

use openh264::decoder::Decoder;
use openh264::formats::YUVSource;
use serde_json::{json, Value};

use crate::ui::command::{Action, UiCommand};
use crate::ui::events::{Devices, Event, FrameData, Message, NetworkState, ScreenSource};
use crate::ui::state::CallState;
use crate::ui::{Outbound, UiAction, UiInbox};

const EVENT_QUEUE: usize = 32;

pub struct Session {
    commands: tokio::sync::mpsc::UnboundedSender<UiCommand>,
    events: Receiver<Event>,
}

impl Session {
    pub fn start(
        inbox: UiInbox,
        backlog: Vec<Outbound>,
        ctx: egui::Context,
    ) -> Result<Self, String> {
        let (command_tx, command_rx) = tokio::sync::mpsc::unbounded_channel();
        let (event_tx, event_rx) = sync_channel(EVENT_QUEUE);
        std::thread::Builder::new()
            .name("zcall-ui-session".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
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
                runtime.block_on(session_loop(inbox, backlog, command_rx, event_tx, ctx));
            })
            .map_err(|error| format!("cannot start UI session thread: {error}"))?;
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

async fn session_loop(
    mut inbox: UiInbox,
    backlog: Vec<Outbound>,
    mut commands: tokio::sync::mpsc::UnboundedReceiver<UiCommand>,
    events: SyncSender<Event>,
    ctx: egui::Context,
) {
    emit(&events, &ctx, Event::Connected);
    let mut streams: BTreeMap<(bool, u32), VideoStream> = BTreeMap::new();
    for message in backlog {
        if let Outbound::Json(value) = message {
            dispatch(&value, &events, &ctx);
        }
    }
    loop {
        while let Ok(command) = commands.try_recv() {
            let Some(value) = command_json(command) else {
                continue;
            };
            match serde_json::from_value::<UiAction>(value) {
                Ok(action) => inbox.send_action(action),
                Err(error) => crate::zcall_debug!("[zcall-ui] malformed UI action: {error}"),
            }
        }
        match tokio::time::timeout(std::time::Duration::from_millis(20), inbox.recv()).await {
            Ok(Some(Outbound::Json(value))) => dispatch(&value, &events, &ctx),
            Ok(Some(Outbound::Video { local, data, src })) => {
                if let Some(frame) = decode_frame(&mut streams, local, &data, src) {
                    emit(&events, &ctx, Event::Frame(frame));
                }
            }
            Ok(None) => break,
            Err(_) => {}
        }
    }
    emit(&events, &ctx, Event::Disconnected);
}

struct VideoStream {
    decoder: Decoder,
    width: usize,
    height: usize,
    pixels: Vec<u8>,
    sequence: u64,
}

fn decode_frame(
    streams: &mut BTreeMap<(bool, u32), VideoStream>,
    local: bool,
    data: &[u8],
    src: Option<u32>,
) -> Option<FrameData> {
    let key = (local, src.unwrap_or(0));
    let stream = match streams.entry(key) {
        std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
        std::collections::btree_map::Entry::Vacant(entry) => match Decoder::new() {
            Ok(decoder) => entry.insert(VideoStream {
                decoder,
                width: 0,
                height: 0,
                pixels: Vec::new(),
                sequence: 0,
            }),
            Err(error) => {
                crate::zcall_log!("[zcall-ui] cannot create H.264 decoder: {error}");
                return None;
            }
        },
    };
    let mut produced = false;
    for unit in openh264::nal_units(data) {
        match stream.decoder.decode(unit) {
            Ok(Some(yuv)) => {
                let (width, height) = yuv.dimensions();
                let needed = yuv.rgba8_len();
                if width == 0 || height == 0 || needed > 3840 * 2160 * 4 {
                    continue;
                }
                if stream.pixels.len() != needed {
                    stream.pixels.resize(needed, 0);
                }
                yuv.write_rgba8(&mut stream.pixels);
                stream.width = width;
                stream.height = height;
                produced = true;
            }
            Ok(None) => {}
            Err(error) => {
                crate::zcall_debug!("[zcall-ui] H.264 decode skipped a corrupt unit: {error}");
            }
        }
    }
    if !produced {
        return None;
    }
    stream.sequence = stream.sequence.wrapping_add(1);
    Some(FrameData {
        local,
        src: key.1,
        width: stream.width,
        height: stream.height,
        sequence: stream.sequence,
        pixels: std::mem::take(&mut stream.pixels),
    })
}

fn command_json(command: UiCommand) -> Option<Value> {
    match command {
        UiCommand::Raw(bytes) => serde_json::from_slice(&bytes).ok(),
        UiCommand::Action(action) => Some(action_json(action)),
    }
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
#[path = "../tests/ui/session.rs"]
mod tests;
