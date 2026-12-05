//! `ZaloCap` wire protocol: newline JSON in, framed JSON out.

use std::{
    io::Write,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const RESP_PREFIX: &str = "@cap_resp@";
pub const RESP_SUFFIX: &str = "@end_cap_resp@";

#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    pub cmd: String,
    #[serde(default)]
    pub data: Value,
}

#[derive(Debug, Serialize)]
struct Envelope {
    id: u64,
    data: String,
}

/// Serialize one response line. The inner `{cmd,data}` JSON is a string field
/// of the outer envelope, exactly like Zalo's own helper writes it.
#[must_use]
pub fn frame_line(id: u64, cmd: &str, data: &Value) -> String {
    let inner = json!({ "cmd": cmd, "data": data });
    let envelope = Envelope {
        id,
        data: inner.to_string(),
    };
    format!(
        "{RESP_PREFIX}{}{RESP_SUFFIX}\n",
        serde_json::to_string(&envelope).unwrap_or_default()
    )
}

/// Parse a request line. Non-JSON lines are ignored by the caller.
#[must_use]
pub fn parse_request(line: &str) -> Option<Request> {
    serde_json::from_str(line).ok()
}

/// `data` may be an object, a string holding JSON, or a plain value.
#[must_use]
pub fn data_value(value: &Value) -> Option<Value> {
    match value {
        Value::String(text) => serde_json::from_str(text)
            .ok()
            .or_else(|| Some(Value::String(text.clone()))),
        Value::Null => None,
        other => Some(other.clone()),
    }
}

#[must_use]
pub fn field_str(value: &Value, keys: &[&str]) -> Option<String> {
    let object = data_value(value)?;
    let object = object.as_object()?;
    keys.iter().find_map(|key| {
        object.get(*key).and_then(|v| match v {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
    })
}

#[must_use]
pub fn field_bool(value: &Value, keys: &[&str]) -> Option<bool> {
    let object = data_value(value)?;
    let object = object.as_object()?;
    keys.iter().find_map(|key| {
        object.get(*key).and_then(|v| match v {
            Value::Bool(b) => Some(*b),
            Value::Number(n) => n.as_i64().map(|n| n != 0),
            _ => None,
        })
    })
}

/// Thread-safe synchronous stdout writer. Each call writes one complete
/// framed line, so the GUI thread and the reader thread never interleave.
#[derive(Clone)]
pub struct Writer {
    out: Arc<Mutex<Box<dyn Write + Send>>>,
    next_id: Arc<AtomicU64>,
    last_write: Arc<Mutex<Option<Instant>>>,
    paced: bool,
}

impl Writer {
    #[must_use]
    pub fn stdout() -> Self {
        Self {
            out: Arc::new(Mutex::new(Box::new(std::io::stdout()))),
            next_id: Arc::new(AtomicU64::new(1)),
            last_write: Arc::new(Mutex::new(None)),
            paced: true,
        }
    }

    #[cfg(test)]
    #[must_use]
    pub fn buffer() -> (Self, Arc<Mutex<Vec<u8>>>) {
        struct Shared(Arc<Mutex<Vec<u8>>>);
        impl Write for Shared {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let buffer = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                out: Arc::new(Mutex::new(Box::new(Shared(buffer.clone())))),
                next_id: Arc::new(AtomicU64::new(1)),
                last_write: Arc::new(Mutex::new(None)),
                paced: false,
            },
            buffer,
        )
    }

    pub fn send(&self, cmd: &str, data: Value) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let line = frame_line(id, cmd, &data);
        drop(data);
        if let Ok(mut out) = self.out.lock() {
            let _ = out.write_all(line.as_bytes());
            let _ = out.flush();
            if self.paced {
                // Electron takes only the first frame in each stdout chunk, so
                // frames written back-to-back need a gap. A lone frame has
                // nothing to separate and is sent immediately.
                let mut last_write = self.last_write.lock().expect("writer timestamp");
                if let Some(previous) = *last_write {
                    let gap = Duration::from_millis(8);
                    if let Some(remaining) = gap.checked_sub(previous.elapsed()) {
                        std::thread::sleep(remaining);
                    }
                }
                *last_write = Some(Instant::now());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_plain_request() {
        let request = parse_request(r#"{"cmd":"zalo:capture","data":{"language":"_en"}}"#).unwrap();
        assert_eq!(request.cmd, "zalo:capture");
        assert_eq!(
            field_str(&request.data, &["language"]).as_deref(),
            Some("_en")
        );
    }

    #[test]
    fn parses_stringified_data() {
        let request = parse_request(r#"{"cmd":"zalo:recvAck","data":"1"}"#).unwrap();
        assert_eq!(data_value(&request.data), Some(json!(1)));
    }

    #[test]
    fn frame_has_exact_markers_and_inner_json_string() {
        let line = frame_line(7, "cap:acceptScrs", &json!("w=10#h=20"));
        assert!(line.starts_with(RESP_PREFIX));
        assert!(line.trim_end().ends_with(RESP_SUFFIX));
        let body = line
            .trim_end()
            .strip_prefix(RESP_PREFIX)
            .unwrap()
            .strip_suffix(RESP_SUFFIX)
            .unwrap();
        let envelope: Value = serde_json::from_str(body).unwrap();
        assert_eq!(envelope["id"], 7);
        let inner: Value = serde_json::from_str(envelope["data"].as_str().unwrap()).unwrap();
        assert_eq!(inner["cmd"], "cap:acceptScrs");
        assert_eq!(inner["data"], "w=10#h=20");
    }

    #[test]
    fn writer_increments_ids() {
        let (writer, buffer) = Writer::buffer();
        writer.send("cap:initSuccess", json!({}));
        writer.send("cap:cancelScrs", json!(null));
        let bytes = buffer.lock().unwrap().clone();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("\"id\":1"));
        assert!(text.contains("\"id\":2"));
        assert_eq!(text.lines().count(), 2);
    }
}
