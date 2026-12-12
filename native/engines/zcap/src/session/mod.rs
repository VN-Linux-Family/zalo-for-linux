//! stdin command loop, capture worker and scroll-page stitching.

use std::{
    io::{BufRead, BufReader},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use image::RgbaImage;
use serde_json::{Value, json};

use scroll::{ScrollSession, scroll_fits, scroll_height, stitch};

mod scroll;

use async_channel::Sender;

use crate::{
    capture::{self, MonitorInfo},
    clipboard::Clipboard,
    log,
    protocol::{self, Request, Writer},
    ui::{CaptureOptions, HostFlags, OcrFlags},
};

#[derive(Debug, Default)]
pub struct OcrAvailability {
    pub enabled: bool,
    pub can_share: bool,
}

#[derive(Debug)]
pub enum UiCommand {
    /// Warm the egui event loop and asset loading while the screenshot is being taken.
    Prepare,
    Show {
        base: RgbaImage,
        monitor: MonitorInfo,
        options: CaptureOptions,
    },
    Quit,
}

pub fn spawn_reader(
    writer: Writer,
    clipboard: Clipboard,
    ui: Sender<UiCommand>,
    busy: Arc<AtomicBool>,
    ocr: Arc<Mutex<OcrAvailability>>,
) {
    std::thread::Builder::new()
        .name("zcap-stdin".into())
        .spawn(move || {
            writer.send("cap:initSuccess", json!({}));
            writer.send("cap:ocrRequest", json!({ "idReq": "ocr-0" }));
            let stdin = std::io::stdin();
            let mut scroll: Option<ScrollSession> = None;
            let activity = Arc::new(AtomicU64::new(0));
            for line in BufReader::new(stdin.lock()).lines() {
                let Ok(line) = line else { break };
                let Some(request) = protocol::parse_request(&line) else {
                    log::warn("ignoring non-JSON request line");
                    continue;
                };
                let generation = if request.cmd == "zalo:recvAck" {
                    activity.load(Ordering::Relaxed)
                } else {
                    activity.fetch_add(1, Ordering::Relaxed) + 1
                };
                if handle(&request, &writer, &clipboard, &ui, &busy, &ocr, &mut scroll) {
                    break;
                }
                match request.cmd.as_str() {
                    // The response already carries the paths/content; the pipe
                    // keeps it readable after this process exits.
                    "zalo:getDataClipboard" => std::process::exit(0),
                    // The renderer reads the selection after the response, so
                    // keep the clipboard source alive for a short grace.
                    "zalo:convertBitmap" | "zalo:changeDataClipboard" => {
                        exit_when_idle(activity.clone(), generation);
                    }
                    _ => {}
                }
            }
            let _ = ui.try_send(UiCommand::Quit);
        })
        .expect("spawn stdin thread");
}

/// Terminate once no further request arrived during the clipboard grace.
fn exit_when_idle(activity: Arc<AtomicU64>, generation: u64) {
    std::thread::Builder::new()
        .name("zcap-clipboard-exit".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            if activity.load(Ordering::Relaxed) == generation {
                log::info("clipboard request finished; helper exiting");
                std::process::exit(0);
            }
        })
        .ok();
}

fn handle(
    request: &Request,
    writer: &Writer,
    clipboard: &Clipboard,
    ui: &Sender<UiCommand>,
    busy: &Arc<AtomicBool>,
    ocr: &Arc<Mutex<OcrAvailability>>,
    scroll: &mut Option<ScrollSession>,
) -> bool {
    match request.cmd.as_str() {
        "zalo:capture" => {
            let _ = ui.try_send(UiCommand::Prepare);
            handle_capture(request, writer, ui, busy, ocr)
        }
        "zalo:editPhoto" => {
            let _ = ui.try_send(UiCommand::Prepare);
            handle_edit_photo(request, ui, busy, ocr)
        }
        "zalo:captureMultiStart" => handle_multi_start(request, writer, ocr, scroll),
        "zalo:captureMultiDoneAPage" => handle_multi_page(request, writer, ui, busy, ocr, scroll),
        "zalo:getDataClipboard" => {
            let id = request_id(&request.data);
            let paths = clipboard.paths();
            log::info(format!("clipboard request {id}: {} path(s)", paths.len()));
            let payload = json!({
                "idReq": id,
                "requestId": id,
                "urls": paths,
                "content": paths.join("|"),
            });
            writer.send("cap:getClipboard", json!(payload.to_string()));
            false
        }
        "zalo:convertBitmap" => {
            let id = request_id(&request.data);
            log::info(format!("clipboard bitmap request {id}"));
            let payload = json!({ "idReq": id, "isSuccess": true });
            writer.send("cap:convertBitmap", json!(payload.to_string()));
            false
        }
        "zalo:changeDataClipboard" => {
            let data = protocol::data_value(&request.data);
            if let Some(value) = data {
                if let Some(text) = value.get("text").and_then(Value::as_str)
                    && !text.is_empty()
                {
                    clipboard.set_text(text.to_owned());
                }
                let paths: Vec<std::path::PathBuf> = ["urls", "paths", "files"]
                    .iter()
                    .find_map(|key| value.get(*key).and_then(Value::as_array))
                    .map_or_else(Vec::new, |entries| {
                        entries
                            .iter()
                            .filter_map(Value::as_str)
                            .map(|entry| {
                                std::path::PathBuf::from(
                                    entry.strip_prefix("file://").unwrap_or(entry),
                                )
                            })
                            .collect()
                    });
                clipboard.set_files(paths);
            }
            false
        }
        "zalo:recvAck" => false,
        "zalo:ocrAvailability" => {
            let data = protocol::data_value(&request.data).unwrap_or(Value::Null);
            let mut state = ocr
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(enabled) = protocol::field_bool(&data, &["enabled"]) {
                state.enabled = enabled;
            }
            if let Some(can_share) =
                protocol::field_bool(&data, &["canShareOCRContent", "can_share_ocr_content"])
            {
                state.can_share = can_share;
            }
            log::info(format!(
                "OCR enabled={} canShare={}: {data}",
                state.enabled, state.can_share
            ));
            false
        }
        "cap:quitAction" | "zalo:quit" | "zalo:quitAction" => {
            writer.send("cap:quitAction", json!(null));
            true
        }
        other => {
            log::warn(format!("unknown command {other}"));
            false
        }
    }
}

fn handle_capture(
    request: &Request,
    writer: &Writer,
    ui: &Sender<UiCommand>,
    busy: &Arc<AtomicBool>,
    ocr: &Arc<Mutex<OcrAvailability>>,
) -> bool {
    if busy.load(Ordering::Relaxed) {
        log::warn("capture requested while overlay is open");
        return false;
    }
    writer.send("cap:running", json!(null));
    busy.store(true, Ordering::Relaxed);
    let started = std::time::Instant::now();
    match capture::capture_active() {
        Ok(capture) => {
            log::info(format!("screen captured in {:?}", started.elapsed()));
            let mut options = options_from(&request.data);
            apply_ocr(&mut options, ocr);
            let _ = ui.try_send(UiCommand::Show {
                base: capture.image,
                monitor: capture.monitor,
                options,
            });
        }
        Err(error) => {
            busy.store(false, Ordering::Relaxed);
            report_capture_error(writer, &error);
            // The UI may already be warming up for this request; leave no idle
            // helper behind once the task is over.
            let _ = ui.try_send(UiCommand::Quit);
        }
    }
    false
}

fn handle_edit_photo(
    request: &Request,
    ui: &Sender<UiCommand>,
    busy: &Arc<AtomicBool>,
    ocr: &Arc<Mutex<OcrAvailability>>,
) -> bool {
    let data = protocol::data_value(&request.data).unwrap_or(Value::Null);
    let local = protocol::field_str(&data, &["localImg", "filePath", "path"])
        .filter(|value| !value.is_empty());
    let Some(local) = local else {
        log::warn("editPhoto without a local image");
        if !busy.load(Ordering::Relaxed) {
            let _ = ui.try_send(UiCommand::Quit);
        }
        return false;
    };
    let path = local.strip_prefix("file://").unwrap_or(&local);
    match image::open(path) {
        Ok(image) => {
            if busy.load(Ordering::Relaxed) {
                return false;
            }
            busy.store(true, Ordering::Relaxed);
            let monitor = capture::active_monitor_info().unwrap_or(MonitorInfo {
                id: 0,
                name: "screen".into(),
                x: 0,
                y: 0,
                width: 1,
                height: 1,
                scale: 1.0,
                primary: true,
            });
            let mut options = options_from(&data);
            apply_ocr(&mut options, ocr);
            let _ = ui.try_send(UiCommand::Show {
                base: image.to_rgba8(),
                monitor,
                options,
            });
        }
        Err(error) => {
            log::error(format!("editPhoto open failed: {error:#}"));
            if !busy.load(Ordering::Relaxed) {
                let _ = ui.try_send(UiCommand::Quit);
            }
        }
    }
    false
}

fn handle_multi_start(
    request: &Request,
    writer: &Writer,
    ocr: &Arc<Mutex<OcrAvailability>>,
    scroll: &mut Option<ScrollSession>,
) -> bool {
    writer.send("cap:running", json!(null));
    let data = protocol::data_value(&request.data).unwrap_or(Value::Null);
    let region = data.get("region").unwrap_or(&data);
    let object = region.as_object();
    let id = protocol::field_str(&data, &["idReq", "id", "sessionId"])
        .unwrap_or_else(|| format!("scroll-{}", crate::save::epoch_seconds()));
    let monitor = capture::active_monitor_info().ok();
    let x = number(object, &["x"]).unwrap_or(0.0) as i32;
    let y = number(object, &["y"]).unwrap_or(0.0) as i32;
    let w = number(object, &["w", "width"])
        .or_else(|| monitor.as_ref().map(|m| f64::from(m.width) as f32))
        .unwrap_or(1.0)
        .max(1.0) as u32;
    let h = number(object, &["h", "height"])
        .or_else(|| monitor.as_ref().map(|m| f64::from(m.height) as f32))
        .unwrap_or(1.0)
        .max(1.0) as u32;
    let scale = monitor
        .as_ref()
        .map_or(1.0, |m| if m.width == 0 { 1.0 } else { m.scale });
    let mut options = options_from(&data);
    apply_ocr(&mut options, ocr);
    *scroll = Some(ScrollSession {
        id: id.clone(),
        x,
        y,
        w,
        h,
        scale,
        pages: Vec::new(),
        options,
    });
    writer.send("cap:captureAPage", json!({ "idReq": id }));
    false
}

fn handle_multi_page(
    request: &Request,
    writer: &Writer,
    ui: &Sender<UiCommand>,
    busy: &Arc<AtomicBool>,
    ocr: &Arc<Mutex<OcrAvailability>>,
    scroll: &mut Option<ScrollSession>,
) -> bool {
    let data = protocol::data_value(&request.data).unwrap_or(Value::Null);
    let last = protocol::field_bool(&data, &["isLastPage"]).unwrap_or(true);
    let Some(session) = scroll.as_mut() else {
        log::warn("page ready without a scroll session");
        return false;
    };
    match capture::capture_region(session.x, session.y, session.w, session.h, session.scale) {
        Ok(page) => {
            if !scroll_fits(&session.pages, &page) {
                log::warn(format!(
                    "scroll capture limit reached: {} pages, {}px",
                    session.pages.len(),
                    scroll_height(&session.pages, 0)
                ));
                writer.send("cap:cancelScrs", json!(null));
                *scroll = None;
                return false;
            }
            session.pages.push(page);
        }
        Err(error) => {
            log::error(format!("scroll page capture failed: {error:#}"));
            writer.send("cap:cancelScrs", json!(null));
            *scroll = None;
            return false;
        }
    }
    if last {
        let session = scroll.take().expect("session checked above");
        let stitched = stitch(session.pages);
        let (width, height) = stitched.dimensions();
        busy.store(true, Ordering::Relaxed);
        let monitor = capture::active_monitor_info().unwrap_or_else(|_| MonitorInfo {
            id: 0,
            name: "screen".into(),
            x: session.x,
            y: session.y,
            width: session.w,
            height: session.h,
            scale: session.scale,
            primary: true,
        });
        let mut options = session.options.clone();
        apply_ocr(&mut options, ocr);
        let _ = ui.try_send(UiCommand::Show {
            base: stitched,
            monitor,
            options,
        });
        writer.send(
            "cap:captureMultiDone",
            json!({ "idReq": session.id, "w": width, "h": height }),
        );
    } else {
        writer.send("cap:captureAPage", json!({ "idReq": session.id }));
    }
    false
}

fn request_id(data: &Value) -> String {
    protocol::field_str(data, &["idReq", "requestId", "id"])
        .or_else(|| match data {
            Value::String(text) => Some(text.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .unwrap_or_default()
}

fn options_from(data: &Value) -> CaptureOptions {
    let language = protocol::field_str(data, &["language"]).unwrap_or_else(|| "_vn".into());
    CaptureOptions {
        locale: if language.contains("en") {
            "en".into()
        } else {
            "vi".into()
        },
        host: HostFlags {
            send2me: protocol::field_bool(data, &["enableSend2Me"]).unwrap_or(true),
            accept: protocol::field_bool(data, &["enableAccept"]).unwrap_or(true),
        },
        ocr: OcrFlags {
            enabled: true,
            can_share: true,
        },
        vi_my_cloud: protocol::field_str(data, &["viMyCloud"]).unwrap_or_default(),
        en_my_cloud: protocol::field_str(data, &["enMyCloud"]).unwrap_or_default(),
    }
}

fn apply_ocr(options: &mut CaptureOptions, ocr: &Arc<Mutex<OcrAvailability>>) {
    let state = ocr
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    options.ocr.enabled = state.enabled;
    options.ocr.can_share = state.can_share;
}

fn number(object: Option<&serde_json::Map<String, Value>>, keys: &[&str]) -> Option<f32> {
    let object = object?;
    keys.iter().find_map(|key| {
        object.get(*key).and_then(|value| match value {
            Value::Number(n) => n.as_f64().map(|v| v as f32),
            Value::String(s) => s.parse().ok(),
            _ => None,
        })
    })
}

fn report_capture_error(writer: &Writer, error: &anyhow::Error) {
    let text = format!("{error:#}");
    log::error(format!("capture failed: {text}"));
    if text.to_ascii_lowercase().contains("permission")
        || text.to_ascii_lowercase().contains("denied")
        || text.to_ascii_lowercase().contains("not allowed")
    {
        writer.send("cap:noPermission", json!(null));
    } else {
        writer.send("cap:cancelScrs", json!({ "reason": text }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_ids_come_from_objects_and_plain_values() {
        assert_eq!(request_id(&json!({ "idReq": "17" })), "17");
        assert_eq!(request_id(&json!("18")), "18");
        assert_eq!(request_id(&json!(19)), "19");
    }

    #[test]
    fn options_read_zalo_flags() {
        let options = options_from(&json!({
            "language": "_en",
            "enableSend2Me": 1,
            "enableAccept": 0
        }));
        assert_eq!(options.locale, "en");
        assert!(options.host.send2me);
        assert!(!options.host.accept);
    }
}
