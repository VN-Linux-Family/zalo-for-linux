//! Shared per-call Rust logger. Main, engine, transport and capture workers
//! all write to the same append-only native-engine log.
//!
//! Every line has the same shape: `<unix>.<ms> [zcall] <area> <event>`.
//! `ZCALL_LOG_LEVEL` selects the verbosity (`off`, `info`, `debug`, `trace`).
//! `ZCALL_VERBOSE` without a level implies `debug`; the default is `debug` so
//! a call log keeps the full transport/device trace.
use std::fmt;
use std::fs::File;
use std::io::Write;
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

static LOG_FILE: OnceLock<Mutex<Option<File>>> = OnceLock::new();
static LEVEL: LazyLock<u8> = LazyLock::new(configured_level);

const LEVEL_OFF: u8 = 0;
const LEVEL_INFO: u8 = 3;
const LEVEL_DEBUG: u8 = 4;
const LEVEL_TRACE: u8 = 5;

fn configured_level() -> u8 {
    if let Ok(value) = std::env::var("ZCALL_LOG_LEVEL") {
        match value.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "silent" => return LEVEL_OFF,
            "info" => return LEVEL_INFO,
            "debug" => return LEVEL_DEBUG,
            "trace" => return LEVEL_TRACE,
            _ => {}
        }
    }
    if std::env::var("ZCALL_VERBOSE").is_ok_and(|value| !value.is_empty() && value != "0") {
        LEVEL_DEBUG
    } else {
        LEVEL_DEBUG
    }
}

/// Human-readable current level, for startup logging.
#[must_use]
pub fn level_name() -> &'static str {
    match *LEVEL {
        LEVEL_OFF => "off",
        LEVEL_DEBUG => "debug",
        LEVEL_TRACE => "trace",
        _ => "info",
    }
}

#[must_use]
pub fn debug_enabled() -> bool {
    *LEVEL >= LEVEL_DEBUG
}

#[must_use]
pub fn trace_enabled() -> bool {
    *LEVEL >= LEVEL_TRACE
}

/// Stable, non-reversible short fingerprint for an identifier (account ID,
/// group ID, session ID, token). Never put the original value in a log line.
#[must_use]
pub fn fingerprint(value: &str) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{:016x}", hash)
}

/// Redacted identifier: length plus fingerprint, enough to correlate events
/// without exposing the account/group/session/token value.
#[must_use]
pub fn redact(value: &str) -> String {
    if value.is_empty() {
        "none".to_string()
    } else {
        format!("redacted(len={},fp={})", value.len(), fingerprint(value))
    }
}

/// Redacted byte string (session IDs, tokens, raw key material).
#[must_use]
pub fn redact_bytes(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        "none".to_string()
    } else {
        let text = hex_fingerprint(bytes);
        format!("redacted(len={},fp={text})", bytes.len())
    }
}

/// Hide the user's home directory in a filesystem path while keeping the
/// relative part useful for diagnostics.
#[must_use]
pub fn redact_path(path: &str) -> String {
    let Ok(home) = std::env::var("HOME") else {
        return path.to_string();
    };
    if home.is_empty() {
        return path.to_string();
    }
    if path == home {
        return "~".to_string();
    }
    let prefix = format!("{home}/");
    path.strip_prefix(&prefix)
        .map_or_else(|| path.to_string(), |rest| format!("~/{rest}"))
}

fn hex_fingerprint(bytes: &[u8]) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

pub fn init(file: Option<File>) {
    let slot = LOG_FILE.get_or_init(|| Mutex::new(None));
    if let Ok(mut current) = slot.lock() {
        *current = file;
    }
}

pub fn log(message: fmt::Arguments<'_>) {
    if *LEVEL >= LEVEL_INFO {
        write_line(None, message);
    }
}

/// Detailed state transitions and per-session diagnostics.
pub fn debug(message: fmt::Arguments<'_>) {
    if debug_enabled() {
        write_line(Some("debug"), message);
    }
}

/// Per-packet / per-frame data. Only enabled at `ZCALL_LOG_LEVEL=trace`.
pub fn trace(message: fmt::Arguments<'_>) {
    if trace_enabled() {
        write_line(Some("trace"), message);
    }
}

fn write_line(level: Option<&str>, message: fmt::Arguments<'_>) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let tag = level.map_or_else(String::new, |level| format!("[{level}] "));
    let line = format!(
        "{}.{:03} [zcall] {}{}\n",
        now.as_secs(),
        now.subsec_millis(),
        tag,
        message
    );
    if let Some(slot) = LOG_FILE.get() {
        if let Ok(mut file) = slot.lock() {
            if let Some(file) = file.as_mut() {
                let _ = file.write_all(line.as_bytes());
                let _ = file.flush();
                return;
            }
        }
    }
    eprint!("{line}");
}

#[cfg(test)]
#[path = "tests/logging.rs"]
mod tests;
