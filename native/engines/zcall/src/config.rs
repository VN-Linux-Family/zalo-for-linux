//! `zalocall_config.ini` overlay for the call media settings.
//!
//! `ZaloCall` reads a user INI beside its call log and merges it under the
//! per-call `zrtcConfig`; per-call values win. Unknown keys are ignored so a
//! file written for another helper cannot change this engine by accident.

use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

/// Zalo's Electron `userData` directory on Linux, used when the host does not
/// export `ZALO_USER_DATA_DIR` (the JS plugin no longer does).
#[must_use]
pub fn default_user_data_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(dir).join("Zalo"));
    }
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(|home| PathBuf::from(home).join(".config").join("Zalo"))
}

const FILE_NAME: &str = "zalocall_config.ini";

const INT_KEYS: &[&str] = &[
    "maxWidth",
    "maxHeight",
    "codecMaxFps",
    "maxBitrate",
    "minBitrate",
    "startupBitrate",
    "keyFrameIntervalMs",
    "audioBitrate",
    "opusComplex",
    "maxAudioDelayMs",
    "audioJitterMax",
    "maxShrScreenBr",
    "minShrScreenBr",
    "shrScreenFps",
    "maxRetryInitZRTP",
    "timeSecTryNewZRTP",
    "poorSignalTime",
];

const BOOL_KEYS: &[&str] = &[
    "audioEchoCancellation",
    "audioNoiseSuppression",
    "audioHighPassFilter",
    "audioGainControl",
    "audioFecInband",
    "videoNack",
    "audioNack",
    "rembPacket",
];

#[derive(Debug, Clone, Default)]
pub struct CallConfig {
    overrides: Value,
    path: Option<PathBuf>,
}

impl CallConfig {
    #[must_use]
    pub fn empty() -> Self {
        Self {
            overrides: json!({}),
            path: None,
        }
    }

    #[must_use]
    pub fn from_overrides(overrides: Value) -> Self {
        Self {
            overrides: if overrides.is_object() {
                overrides
            } else {
                json!({})
            },
            path: None,
        }
    }

    /// Load the INI beside `log_path`, else from `ZALO_USER_DATA_DIR`.
    #[must_use]
    pub fn load(log_path: Option<&str>) -> Self {
        let base = log_path
            .filter(|path| !path.is_empty())
            .and_then(|path| Path::new(path).parent())
            .map(Path::to_path_buf)
            .or_else(|| {
                std::env::var_os("ZALO_USER_DATA_DIR")
                    .filter(|value| !value.is_empty())
                    .map(PathBuf::from)
                    .or_else(default_user_data_dir)
            });
        base.map_or_else(Self::empty, |base| {
            Self::load_from_path(&base.join(FILE_NAME))
        })
    }

    #[must_use]
    pub fn load_from_path(path: &Path) -> Self {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) => {
                if error.kind() != std::io::ErrorKind::NotFound {
                    crate::zcall_log!(
                        "[zcall-config] cannot read {}: {error}",
                        crate::logging::redact_path(&path.to_string_lossy())
                    );
                }
                return Self {
                    overrides: json!({}),
                    path: Some(path.to_path_buf()),
                };
            }
        };
        let overrides = parse_ini(&text);
        let key_count = overrides.as_object().map_or(0, Map::len);
        crate::zcall_log!(
            "[zcall-config] loaded {key_count} key(s) from {}",
            crate::logging::redact_path(&path.to_string_lossy())
        );
        Self {
            overrides,
            path: Some(path.to_path_buf()),
        }
    }

    /// Merge the file under the per-call settings; the call wins.
    #[must_use]
    pub fn effective(&self, session: &Value) -> Value {
        let mut merged = self.overrides.clone();
        merge_top_level(&mut merged, session);
        merged
    }

    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }
}

fn parse_ini(text: &str) -> Value {
    let mut map = Map::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty()
            || line.starts_with(';')
            || line.starts_with('#')
            || line.starts_with('[')
        {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        let Some(parsed) = parse_value(key, value) else {
            continue;
        };
        map.insert(key.to_string(), parsed);
    }
    Value::Object(map)
}

fn parse_value(key: &str, value: &str) -> Option<Value> {
    if BOOL_KEYS.contains(&key) {
        return match value.to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Some(Value::Bool(true)),
            "0" | "false" | "no" | "off" => Some(Value::Bool(false)),
            _ => None,
        };
    }
    if INT_KEYS.contains(&key) {
        return value.parse::<i64>().ok().map(Value::from);
    }
    None
}

fn merge_top_level(target: &mut Value, update: &Value) {
    if let (Some(target), Some(update)) = (target.as_object_mut(), update.as_object()) {
        for (key, value) in update {
            target.insert(key.clone(), value.clone());
        }
    }
}

#[cfg(test)]
#[path = "tests/config.rs"]
mod tests;
