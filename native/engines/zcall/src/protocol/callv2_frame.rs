//! Frame parser and chunker for the call-v2 socket transport.

use crate::crypto::callv2::{decrypt, encrypt};
use std::collections::BTreeMap;

const MAX_BUFFER_BYTES: usize = 8 * 1024 * 1024;
const MAX_FRAME_HEX_BYTES: usize = 8 * 1024 * 1024;
const MAX_CHUNKS: usize = MAX_FRAME_HEX_BYTES / 4000 + 1;
const MAX_PARTIAL_CHUNKS: usize = 4;

struct PartialFrame {
    total: usize,
    received: usize,
    parts: Vec<Option<String>>,
}

pub struct FrameParser {
    key: [u8; 16],
    buf: String,
    partial: BTreeMap<u64, PartialFrame>,
}

#[derive(Debug)]
pub enum FrameEvent {
    Json(serde_json::Value),
    Raw(String),
    Error(String),
}

impl FrameParser {
    #[must_use]
    pub fn new(key: [u8; 16]) -> Self {
        Self {
            key,
            buf: String::new(),
            partial: BTreeMap::new(),
        }
    }

    pub fn push(&mut self, chunk: &[u8]) -> Vec<FrameEvent> {
        let mut events = Vec::new();
        // The socket carries ascii/latin1 hex strings ending in `$`.
        self.buf.push_str(&String::from_utf8_lossy(chunk));

        while let Some(pos) = self.buf.find('$') {
            let raw = self.buf[..pos].trim().to_string();
            self.buf.drain(..=pos);

            if raw.is_empty() {
                continue;
            }
            if raw.contains('#') {
                self.push_chunk(&raw, &mut events);
            } else {
                self.decode_frame(&raw, &mut events);
            }
        }

        if self.buf.len() > MAX_BUFFER_BYTES {
            self.buf.clear();
            self.partial.clear();
            events.push(FrameEvent::Error(
                "call-v2 receive buffer exceeded limit".into(),
            ));
        }
        events
    }

    /// Reassemble one `hex#counter#total#index#` piece; the message is
    /// decoded only after every piece of its counter has arrived.
    fn push_chunk(&mut self, raw: &str, events: &mut Vec<FrameEvent>) {
        let fields: Vec<&str> = raw.split('#').collect();
        if fields.len() != 5 || !fields[4].is_empty() {
            events.push(FrameEvent::Error("invalid call-v2 chunk header".into()));
            return;
        }
        let hex = fields[0];
        let header = (|| {
            Some((
                fields[1].parse::<u64>().ok()?,
                fields[2].parse::<usize>().ok()?,
                fields[3].parse::<usize>().ok()?,
            ))
        })();
        let Some((counter, total, index)) = header else {
            events.push(FrameEvent::Error("invalid call-v2 chunk header".into()));
            return;
        };
        if total == 0 || total > MAX_CHUNKS || index >= total || hex.len() > 4000 || !valid_hex(hex)
        {
            events.push(FrameEvent::Error("invalid call-v2 chunk payload".into()));
            return;
        }

        while !self.partial.contains_key(&counter) && self.partial.len() >= MAX_PARTIAL_CHUNKS {
            let Some(stale) = self.partial.keys().next().copied() else {
                break;
            };
            self.partial.remove(&stale);
        }
        let entry = self.partial.entry(counter).or_insert_with(|| PartialFrame {
            total,
            received: 0,
            parts: vec![None; total],
        });
        if entry.total != total {
            // A reused counter starts a new message; the old pieces cannot
            // belong to it.
            *entry = PartialFrame {
                total,
                received: 0,
                parts: vec![None; total],
            };
        }
        if entry.parts[index].is_none() {
            entry.parts[index] = Some(hex.to_string());
            entry.received += 1;
        }

        let complete = entry.received == entry.total;
        if !complete {
            return;
        }
        let Some(partial) = self.partial.remove(&counter) else {
            return;
        };
        let Some(full) = partial.parts.into_iter().collect::<Option<String>>() else {
            return;
        };
        self.decode_frame(&full, events);
    }

    fn decode_frame(&self, hex: &str, events: &mut Vec<FrameEvent>) {
        if !valid_hex(hex) {
            events.push(FrameEvent::Error(
                "invalid or oversized call-v2 frame".into(),
            ));
            return;
        }
        match decrypt(hex, &self.key) {
            Ok(bytes) => {
                if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                    events.push(FrameEvent::Json(val));
                } else if let Ok(s) = String::from_utf8(bytes) {
                    events.push(FrameEvent::Raw(s));
                }
            }
            Err(e) => {
                events.push(FrameEvent::Error(format!(
                    "{}: {}",
                    e,
                    &hex[..std::cmp::min(hex.len(), 60)]
                )));
            }
        }
    }
}

fn valid_hex(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_FRAME_HEX_BYTES
        && value.len().is_multiple_of(2)
        && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[must_use]
pub fn format_outgoing_frames(value: &serde_json::Value, key: &[u8; 16]) -> Vec<u8> {
    let json_bytes = serde_json::to_vec(value).unwrap_or_default();
    let hex = encrypt(&json_bytes, key);
    let mut out = Vec::with_capacity(hex.len() + 1);
    out.extend_from_slice(hex.as_bytes());
    out.push(b'$');
    out
}

#[cfg(test)]
#[path = "../tests/protocol/callv2_frame.rs"]
mod tests;
