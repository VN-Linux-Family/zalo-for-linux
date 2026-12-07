//! Native Linux device discovery and call-device preferences.
//!
//! Device discovery, preference storage, and Zalo device-list formatting live here;
//! host frontends render the returned lists and forward a user's selection.
use crate::audio::backend::{pulse_device_inventory, PulseAudioDevice};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CameraBackend {
    #[default]
    Auto,
    V4l2,
    #[serde(rename = "pipewire")]
    PipeWire,
    Portal,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AudioBackend {
    #[default]
    Auto,
    Pulse,
    #[serde(rename = "pipewire")]
    PipeWire,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DevicePrefs {
    pub mic: String,
    pub speaker: String,
    pub camera: Option<CameraPref>,
    #[serde(rename = "cameraBackend")]
    pub camera_backend: CameraBackend,
    #[serde(rename = "audioBackend")]
    pub audio_backend: AudioBackend,
    #[serde(rename = "noMicBlock")]
    pub no_mic_block: bool,
    #[serde(rename = "noSpeakerBlock")]
    pub no_speaker_block: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CameraPref {
    pub id: String,
    pub label: String,
}

fn prefs_path() -> Option<PathBuf> {
    std::env::var_os("ZALO_USER_DATA_DIR")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(crate::config::default_user_data_dir)
        .map(|dir| dir.join("zcall-devices.json"))
}

#[must_use]
pub fn load_prefs() -> DevicePrefs {
    prefs_path().map_or_else(DevicePrefs::default, |path| load_prefs_from(&path))
}

fn load_prefs_from(path: &Path) -> DevicePrefs {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save_prefs(prefs: &DevicePrefs) -> Result<(), String> {
    let Some(path) = prefs_path() else {
        return Err("ZALO_USER_DATA_DIR is not configured".into());
    };
    save_prefs_to(&path, prefs)
}

fn save_prefs_to(path: &Path, prefs: &DevicePrefs) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "device preference path has no parent".to_string())?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let bytes = serde_json::to_vec_pretty(prefs).map_err(|error| error.to_string())?;
    let temp = path.with_extension("json.tmp");
    fs::write(&temp, bytes).map_err(|error| error.to_string())?;
    fs::rename(&temp, path).map_err(|error| error.to_string())
}

fn audio_devices(devices: &[PulseAudioDevice]) -> Vec<Value> {
    devices
        .iter()
        .filter(|device| {
            !device.id.ends_with(".monitor")
                && !device.id.starts_with("zcall_ec_")
                && !device.id.starts_with("raop_sink.")
                && device.label != "(null)"
        })
        .map(|device| json!({"id": device.id, "label": device.label}))
        .collect()
}

pub(crate) fn camera_device_paths() -> Vec<(String, String)> {
    crate::camera::v4l2::camera_device_paths()
}

fn camera_devices() -> Vec<Value> {
    camera_device_paths()
        .into_iter()
        .map(|(id, label)| json!({"id":id,"label":label}))
        .collect()
}

fn preferred_device<'a>(
    devices: &'a [Value],
    preference: &str,
    default: &str,
) -> Option<&'a Value> {
    if !preference.is_empty() {
        if let Some(device) = devices
            .iter()
            .find(|device| device["id"].as_str() == Some(preference))
        {
            return Some(device);
        }
    }
    if !default.is_empty() {
        if let Some(device) = devices
            .iter()
            .find(|device| device["id"].as_str() == Some(default))
        {
            return Some(device);
        }
    }
    devices.first()
}

fn selected_camera<'a>(cameras: &'a [Value], preference: Option<&str>) -> Option<&'a Value> {
    preference
        .filter(|id| !id.is_empty())
        .and_then(|id| {
            cameras
                .iter()
                .find(|camera| camera["id"].as_str() == Some(id))
        })
        .or_else(|| cameras.first())
}

#[must_use]
pub fn list_devices() -> Value {
    let inventory = pulse_device_inventory().unwrap_or_default();
    let mics = audio_devices(&inventory.sources);
    let speakers = audio_devices(&inventory.sinks);
    let cameras = camera_devices();
    let default_mic = inventory.default_source;
    let default_speaker = inventory.default_sink;
    let prefs = load_prefs();
    crate::zcall_debug!(
        "[zcall-devices] list_devices: mics={}, speakers={}, cameras={}, default_mic={}, default_speaker={}, prefs_mic={}, prefs_speaker={}, prefs_camera={}",
        mics.len(),
        speakers.len(),
        cameras.len(),
        default_mic,
        default_speaker,
        prefs.mic,
        prefs.speaker,
        prefs
            .camera
            .as_ref()
            .map_or_else(|| "none".to_string(), |camera| camera.id.clone())
    );

    json!({
        "mics":mics,
        "speakers":speakers,
        "cameras":cameras,
        "defaultMic":default_mic,
        "defaultSpeaker":default_speaker,
        "prefs":prefs
    })
}

#[must_use]
pub fn zalo_device_list() -> Value {
    let devices = list_devices();
    let prefs = load_prefs();
    let mics = devices["mics"].as_array().cloned().unwrap_or_default();
    let speakers = devices["speakers"].as_array().cloned().unwrap_or_default();
    let cameras = devices["cameras"].as_array().cloned().unwrap_or_default();
    let default_mic = devices["defaultMic"].as_str().unwrap_or_default();
    let default_speaker = devices["defaultSpeaker"].as_str().unwrap_or_default();

    let to_zalo_item = |item: &Value| {
        let id = item["id"].as_str().unwrap_or_default();
        let label = item["label"].as_str().unwrap_or(id);
        json!({"id":id,"name":label,"guid":id})
    };
    let to_zalo = |items: &[Value]| -> Vec<Value> { items.iter().map(to_zalo_item).collect() };
    let other_mics = to_zalo(&mics);
    let other_speakers = to_zalo(&speakers);
    let other_cameras = to_zalo(&cameras);
    let selected_mic = preferred_device(&mics, &prefs.mic, default_mic).map(to_zalo_item);
    let selected_speaker =
        preferred_device(&speakers, &prefs.speaker, default_speaker).map(to_zalo_item);
    // Zalo's camera dropdown has no "default device" entry, so a null
    // defaultVidDevice leaves it unselected even when a camera exists.
    let selected_camera =
        selected_camera(&cameras, prefs.camera.as_ref().map(|pref| pref.id.as_str()))
            .map(to_zalo_item);

    json!({
        "autoAudioInput":prefs.mic.is_empty(),
        "autoAudioOutput":prefs.speaker.is_empty(),
        "defaultAudInputDevice":selected_mic,
        "defaultAudOutputDevice":selected_speaker,
        "defaultVidDevice":selected_camera,
        "otherAudInputDevice":other_mics,
        "otherAudOutputDevice":other_speakers,
        "otherVidDevice":other_cameras
    })
}

pub fn update_from_zalo(data: &Value) -> Result<(), String> {
    let Some(path) = prefs_path() else {
        return Err("ZALO_USER_DATA_DIR is not configured".into());
    };
    update_from_zalo_at(&path, data)
}

fn update_from_zalo_at(path: &Path, data: &Value) -> Result<(), String> {
    let mut prefs = load_prefs_from(path);
    apply_zalo_device_config(&mut prefs, data);
    save_prefs_to(path, &prefs)
}

fn apply_zalo_device_config(prefs: &mut DevicePrefs, data: &Value) {
    if let Some(auto) = data.get("autoAudioInput").and_then(Value::as_bool) {
        prefs.mic = if auto {
            String::new()
        } else {
            data["defaultAudInputDevice"]["id"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        };
    } else if let Some(id) = data["defaultAudInputDevice"]["id"].as_str() {
        prefs.mic = id.to_string();
    }
    if let Some(auto) = data.get("autoAudioOutput").and_then(Value::as_bool) {
        prefs.speaker = if auto {
            String::new()
        } else {
            data["defaultAudOutputDevice"]["id"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        };
    } else if let Some(id) = data["defaultAudOutputDevice"]["id"].as_str() {
        prefs.speaker = id.to_string();
    }
    if let Some(device) = data.get("defaultVidDevice") {
        if device.is_null() {
            // Zalo's "no explicit camera" means the helper follows the
            // system default; a stale preference must not override it.
            prefs.camera = None;
        } else if let Some(id) = device
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        {
            prefs.camera = Some(CameraPref {
                id: id.to_string(),
                label: device
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            });
        }
    }
}

pub fn update_advanced_options(data: &Value) -> Result<(), String> {
    let Some(path) = prefs_path() else {
        return Err("ZALO_USER_DATA_DIR is not configured".into());
    };
    update_advanced_options_at(&path, data)
}

fn update_advanced_options_at(path: &Path, data: &Value) -> Result<(), String> {
    let mut prefs = load_prefs_from(path);
    apply_advanced_options(&mut prefs, data)?;
    save_prefs_to(path, &prefs)
}

fn apply_advanced_options(prefs: &mut DevicePrefs, data: &Value) -> Result<(), String> {
    let mut updated = prefs.clone();
    if let Some(value) = data.get("cameraBackend").and_then(Value::as_str) {
        updated.camera_backend = match value {
            "auto" => CameraBackend::Auto,
            "v4l2" => CameraBackend::V4l2,
            "pipewire" => CameraBackend::PipeWire,
            "portal" => CameraBackend::Portal,
            _ => return Err(format!("unknown camera backend: {value}")),
        };
    }
    if let Some(value) = data.get("audioBackend").and_then(Value::as_str) {
        updated.audio_backend = match value {
            "auto" => AudioBackend::Auto,
            "pulse" => AudioBackend::Pulse,
            "pipewire" => AudioBackend::PipeWire,
            _ => return Err(format!("unknown audio backend: {value}")),
        };
    }
    if let Some(value) = data
        .get("receiveCallWhileNoMicrophoneDetected")
        .and_then(Value::as_bool)
    {
        updated.no_mic_block = !value;
    }
    if let Some(value) = data
        .get("receiveCallWhileNoSpeakerDetected")
        .and_then(Value::as_bool)
    {
        updated.no_speaker_block = !value;
    }
    *prefs = updated;
    Ok(())
}

pub fn set_device(kind: &str, id: &str) -> Result<(), String> {
    crate::zcall_debug!("[zcall-devices] set_device kind={kind} id={id:?}");
    let mut prefs = load_prefs();
    match kind {
        "mic" => prefs.mic = id.to_string(),
        "speaker" => prefs.speaker = id.to_string(),
        "camera" => {
            prefs.camera = if id.is_empty() {
                None
            } else {
                Some(CameraPref {
                    id: id.to_string(),
                    label: id.to_string(),
                })
            }
        }
        _ => return Err(format!("unknown device kind: {kind}")),
    }
    save_prefs(&prefs)
}

#[must_use]
pub fn should_block_incoming() -> bool {
    let prefs = load_prefs();
    if !prefs.no_mic_block && !prefs.no_speaker_block {
        return false;
    }
    let devices = list_devices();
    (prefs.no_mic_block
        && devices["mics"]
            .as_array()
            .is_none_or(std::vec::Vec::is_empty))
        || (prefs.no_speaker_block
            && devices["speakers"]
                .as_array()
                .is_none_or(std::vec::Vec::is_empty))
}

#[cfg(test)]
#[path = "tests/devices.rs"]
mod tests;
