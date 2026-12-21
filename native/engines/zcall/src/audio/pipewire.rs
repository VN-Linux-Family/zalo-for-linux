//! Native-protocol `PipeWire` microphone capture.

use pipewire_client::{
    audio::{AudioFormatCaps, AudioSampleFormat},
    client::PipeWireClient,
    remote::{PipeWireRemote, PIPEWIRE_ID_ANY},
    AudioFrame, NegotiatedAudioFormat, PipeWireGlobal, PipeWireObject, PipeWireStream,
    StreamOptions,
};
use std::io;
use std::time::{Duration, Instant};

pub struct PipeWireRecorder {
    pub(crate) stream: PipeWireStream,
    pending: Vec<u8>,
    converted_pending: Vec<u8>,
    last_meter: Option<super::meter::AudioMeter>,
}

impl PipeWireRecorder {
    pub fn new(device: Option<&str>) -> Result<Self, String> {
        let discovery_remote = PipeWireRemote::connect_default(PIPEWIRE_ID_ANY)
            .map_err(|error| format!("connect to PipeWire socket: {error}"))?;
        let mut discovery = PipeWireClient::connect(discovery_remote)
            .map_err(|error| format!("initialize PipeWire registry client: {error}"))?;
        let globals = discovery
            .list_globals()
            .map_err(|error| format!("enumerate PipeWire audio sources: {error}"))?;
        let (default_source, _) = default_audio_names(&mut discovery, &globals);
        let selected =
            selected_audio_global(&globals, device, "Audio/Source", default_source.as_deref())?;
        let node_id = selected.id;
        let target_object = selected.target_object().map(str::to_owned);
        let target_serial = selected
            .property("object.serial")
            .unwrap_or_default()
            .to_owned();
        crate::zcall_debug!(
            "[zcall-audio] PipeWire microphone node: id={node_id}, requested={device:?}, default={default_source:?}, name={:?}, serial={target_serial:?}",
            selected.property("node.name")
        );
        drop(discovery);

        let caps = AudioFormatCaps {
            default: AudioSampleFormat::F32P,
            alternatives: vec![AudioSampleFormat::F32P],
            rate: (48_000, 48_000, 48_000),
            channels: (1, 1, 1),
        };
        let options = StreamOptions {
            name: "ZaloCall Microphone".into(),
            node_properties: vec![
                ("media.name".into(), "ZaloCall Microphone".into()),
                ("media.role".into(), "Communication".into()),
                ("audio.position".into(), "[ FL FR ]".into()),
                ("audio.channels".into(), "2".into()),
                ("stream.is-live".into(), "true".into()),
                ("node.loop.class".into(), "main".into()),
                ("node.async".into(), "true".into()),
                ("node.rate".into(), "1/48000".into()),
                ("node.latency".into(), "1024/48000".into()),
                ("node.target".into(), target_serial),
                (
                    "target.object".into(),
                    target_object.unwrap_or_else(|| node_id.to_string()),
                ),
            ],
            client_properties: vec![("application.name".into(), "ZaloCall".into())],
            auto_link: true,
            target_node_id: Some(node_id),
        };
        let remote = PipeWireRemote::connect_default(PIPEWIRE_ID_ANY)
            .map_err(|error| format!("connect PipeWire capture source: {error}"))?;
        let stream = PipeWireStream::connect_audio_with_options(remote, &caps, &options)
            .map_err(|error| format!("open PipeWire microphone stream: {error}"))?;
        crate::zcall_debug!(
            "[zcall-audio] PipeWire microphone stream ready: rate=48000, channels=2, format=F32P, target={node_id}"
        );
        Ok(Self {
            stream,
            pending: Vec::with_capacity(8192),
            converted_pending: Vec::with_capacity(2048),
            last_meter: None,
        })
    }

    /// Return the most recently captured PCM level, before downsampling.
    #[must_use]
    pub fn last_meter(&self) -> Option<&super::meter::AudioMeter> {
        self.last_meter.as_ref()
    }

    pub fn read(&mut self, output: &mut [u8]) -> Result<(), String> {
        const INPUT_FRAME_BYTES: usize = 960 * 8; // 20 ms, 48 kHz, stereo F32LE
        let deadline = Instant::now() + Duration::from_secs(2);
        while self.converted_pending.len() < output.len() {
            while self.pending.len() < INPUT_FRAME_BYTES {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err("timed out waiting for PipeWire microphone PCM".into());
                }
                match self
                    .stream
                    .next_audio_frame(remaining)
                    .map_err(|error| format!("read PipeWire microphone stream: {error}"))?
                {
                    Some(AudioFrame { data, format }) => {
                        if format
                            != (NegotiatedAudioFormat {
                                sample_format: AudioSampleFormat::F32Le,
                                rate: 48_000,
                                channels: 2,
                            })
                        {
                            return Err(format!(
                                "PipeWire negotiated unsupported microphone format: {format:?}"
                            ));
                        }
                        self.last_meter =
                            Some(super::meter::AudioMeter::measure(&data, format).map_err(
                                |error| format!("measure PipeWire microphone level: {error}"),
                            )?);
                        self.pending.extend_from_slice(&data);
                    }
                    None => return Err("PipeWire microphone stream timed out".into()),
                }
            }
            let input: Vec<u8> = self.pending.drain(..INPUT_FRAME_BYTES).collect();
            // Low-pass/downsample 48 kHz mono to the call pipeline's 16 kHz mono.
            let (input_frames, _) = input.as_chunks::<24>();
            for samples in input_frames {
                let (samples, _) = samples.as_chunks::<4>();
                let average = samples
                    .iter()
                    .map(|sample| f32::from_le_bytes(*sample))
                    .sum::<f32>()
                    / 6.0;
                let mono = (average * f32::from(i16::MAX))
                    .round()
                    .clamp(f32::from(i16::MIN), f32::from(i16::MAX))
                    as i16;
                self.converted_pending
                    .extend_from_slice(&mono.to_le_bytes());
            }
        }
        output.copy_from_slice(&self.converted_pending[..output.len()]);
        self.converted_pending.drain(..output.len());
        Ok(())
    }
}

fn connect_control_client() -> Result<(PipeWireClient, Vec<PipeWireGlobal>), String> {
    let remote = PipeWireRemote::connect_default(PIPEWIRE_ID_ANY)
        .map_err(|error| format!("connect PipeWire control socket: {error}"))?;
    let mut client = PipeWireClient::connect(remote)
        .map_err(|error| format!("initialize PipeWire control client: {error}"))?;
    let globals = client
        .list_globals()
        .map_err(|error| format!("enumerate PipeWire control globals: {error}"))?;
    Ok((client, globals))
}

/// Resolve the session's default audio source and sink names from the native
/// `default` metadata object (`default.audio.source` / `default.audio.sink`).
fn default_audio_names(
    client: &mut PipeWireClient,
    globals: &[PipeWireGlobal],
) -> (Option<String>, Option<String>) {
    let Some(metadata) = globals.iter().find(|global| {
        global.interface == "PipeWire:Interface:Metadata"
            && global.property("metadata.name") == Some("default")
    }) else {
        return (None, None);
    };
    let Ok(properties) =
        client.read_metadata_timeout(metadata, std::time::Duration::from_millis(150))
    else {
        return (None, None);
    };
    let name = |key: &str| {
        properties
            .iter()
            .find(|property| property.subject == 0 && property.key == key)
            .and_then(|property| property.value.as_deref())
            .and_then(default_audio_name)
    };
    (name("default.audio.source"), name("default.audio.sink"))
}

fn default_audio_name(value: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(value)
        .ok()?
        .get("name")?
        .as_str()
        .map(str::to_owned)
}

fn selected_audio_global<'a>(
    globals: &'a [PipeWireGlobal],
    device: Option<&str>,
    media_class: &str,
    default_name: Option<&str>,
) -> Result<&'a PipeWireGlobal, String> {
    let matches = |global: &&PipeWireGlobal| {
        global.interface == "PipeWire:Interface:Node"
            && global.property("media.class") == Some(media_class)
    };
    if let Some(device) = device.filter(|value| !value.is_empty()) {
        return globals
            .iter()
            .filter(matches)
            .find(|global| {
                global.property("node.name") == Some(device)
                    || global.property("object.serial") == Some(device)
                    || global.id.to_string() == device
            })
            .ok_or_else(|| format!("PipeWire audio node '{device}' was not found"));
    }
    if let Some(default_name) = default_name.filter(|value| !value.is_empty()) {
        if let Some(global) = globals.iter().filter(matches).find(|global| {
            global.property("node.name") == Some(default_name)
                || global.property("object.serial") == Some(default_name)
        }) {
            return Ok(global);
        }
    }
    globals
        .iter()
        .filter(matches)
        .max_by_key(|global| {
            global
                .property("priority.session")
                .and_then(|value| value.parse::<u32>().ok())
                .unwrap_or(0)
        })
        .ok_or_else(|| format!("PipeWire has no {media_class} nodes"))
}

fn with_audio_node<T>(
    device: Option<&str>,
    media_class: &str,
    action: impl FnOnce(&mut PipeWireClient, &PipeWireObject, u32) -> io::Result<T>,
) -> Result<T, String> {
    let (mut client, globals) = connect_control_client()?;
    let (default_source, default_sink) = default_audio_names(&mut client, &globals);
    let default = if media_class == "Audio/Source" {
        default_source.as_deref()
    } else {
        default_sink.as_deref()
    };
    let global = selected_audio_global(&globals, device, media_class, default)?;
    let channels = global
        .property("audio.channels")
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|channels| (1..=64).contains(channels))
        .unwrap_or(2);
    let object = client
        .bind_global(global)
        .map_err(|error| format!("bind PipeWire audio node: {error}"))?;
    action(&mut client, &object, channels)
        .map_err(|error| format!("PipeWire audio node control failed: {error}"))
}

/// Current `PipeWire` source controls, converted to the percentage scale used by zcall.
pub fn pipewire_get_source_info(source: Option<&str>) -> Option<super::pulse::PulseSourceInfo> {
    let controls = with_audio_node(source, "Audio/Source", |client, object, _channels| {
        client.get_audio_controls(object)
    })
    .ok()
    .flatten()?;
    Some(super::pulse::PulseSourceInfo {
        pct: controls.volume.map_or(100, |volume| {
            (volume.cbrt() * 100.0).round().clamp(0.0, 150.0) as u8
        }),
        muted: controls.mute.unwrap_or(false),
        resolved_name: source.map(str::to_owned),
    })
}

pub fn pipewire_set_source_volume(source: Option<&str>, percent: u8) -> Result<(), String> {
    let ratio = f32::from(percent.min(100)) / 100.0;
    let volume = ratio * ratio * ratio;
    with_audio_node(source, "Audio/Source", |client, object, channels| {
        client.set_audio_controls(object, channels, Some(volume), None)
    })
}

pub fn pipewire_set_source_mute(source: Option<&str>, mute: bool) -> Result<(), String> {
    with_audio_node(source, "Audio/Source", |client, object, channels| {
        client.set_audio_controls(object, channels, None, Some(mute))
    })
}

/// Current `PipeWire` output sink volume and mute state.
pub fn pipewire_get_sink_info(sink: Option<&str>) -> Option<super::pulse::PulseSourceInfo> {
    let controls = with_audio_node(sink, "Audio/Sink", |client, object, _channels| {
        client.get_audio_controls(object)
    })
    .ok()
    .flatten()?;
    Some(super::pulse::PulseSourceInfo {
        pct: controls.volume.map_or(100, |volume| {
            (volume.cbrt() * 100.0).round().clamp(0.0, 150.0) as u8
        }),
        muted: controls.mute.unwrap_or(false),
        resolved_name: sink.map(str::to_owned),
    })
}

pub fn pipewire_set_sink_volume(sink: Option<&str>, percent: u8) -> Result<(), String> {
    let ratio = f32::from(percent.min(100)) / 100.0;
    let volume = ratio * ratio * ratio;
    with_audio_node(sink, "Audio/Sink", |client, object, channels| {
        client.set_audio_controls(object, channels, Some(volume), None)
    })
}

pub fn pipewire_set_sink_mute(sink: Option<&str>, mute: bool) -> Result<(), String> {
    with_audio_node(sink, "Audio/Sink", |client, object, channels| {
        client.set_audio_controls(object, channels, None, Some(mute))
    })
}

pub fn pipewire_device_inventory() -> Option<super::pulse::PulseDeviceInventory> {
    let (mut client, globals) = connect_control_client().ok()?;
    let (default_source, default_sink) = default_audio_names(&mut client, &globals);
    drop(client);
    Some(pipewire_inventory_from_globals(
        &globals,
        default_source.as_deref(),
        default_sink.as_deref(),
    ))
}

fn pipewire_inventory_from_globals(
    globals: &[PipeWireGlobal],
    default_source: Option<&str>,
    default_sink: Option<&str>,
) -> super::pulse::PulseDeviceInventory {
    let mut sources = Vec::new();
    let mut sinks = Vec::new();
    for global in globals
        .iter()
        .filter(|global| global.interface == "PipeWire:Interface:Node")
    {
        let class = global.property("media.class");
        if !matches!(class, Some("Audio/Source" | "Audio/Sink")) {
            continue;
        }
        let id = global
            .property("node.name")
            .or_else(|| global.property("object.serial"))
            .map_or_else(|| global.id.to_string(), str::to_owned);
        let label = global
            .property("node.description")
            .or_else(|| global.property("node.nick"))
            .unwrap_or(&id)
            .to_owned();
        let device = super::pulse::PulseAudioDevice { id, label };
        if class == Some("Audio/Source") {
            sources.push(device);
        } else {
            sinks.push(device);
        }
    }
    super::pulse::PulseDeviceInventory {
        sources,
        sinks,
        default_source: default_source.unwrap_or_default().to_owned(),
        default_sink: default_sink.unwrap_or_default().to_owned(),
    }
}

/// Native `PipeWire` PCM playback using an output `ClientNode` and SPA buffers.
pub struct PipeWirePlayer {
    stream: PipeWireStream,
    converted: Vec<u8>,
}

impl PipeWirePlayer {
    pub fn new(device: Option<&str>) -> Result<Self, String> {
        let (mut discovery, globals) = connect_control_client()?;
        let (_, default_sink) = default_audio_names(&mut discovery, &globals);
        let selected =
            selected_audio_global(&globals, device, "Audio/Sink", default_sink.as_deref())?;
        let node_id = selected.id;
        crate::zcall_debug!(
            "[zcall-audio] PipeWire playback node: id={node_id}, requested={device:?}, default={default_sink:?}, name={:?}",
            selected.property("node.name")
        );
        let target_object = selected
            .target_object()
            .map_or_else(|| node_id.to_string(), str::to_owned);
        let target_serial = selected
            .property("object.serial")
            .unwrap_or_default()
            .to_owned();
        drop(discovery);

        let caps = AudioFormatCaps {
            default: AudioSampleFormat::F32P,
            alternatives: vec![AudioSampleFormat::F32P],
            rate: (48_000, 48_000, 48_000),
            channels: (1, 1, 1),
        };
        let options = StreamOptions {
            name: "ZaloCall Playback".into(),
            node_properties: vec![
                ("media.name".into(), "ZaloCall Playback".into()),
                ("media.role".into(), "Communication".into()),
                ("audio.position".into(), "[ MONO ]".into()),
                ("audio.channels".into(), "1".into()),
                ("stream.is-live".into(), "true".into()),
                ("node.loop.class".into(), "main".into()),
                ("node.async".into(), "false".into()),
                ("node.rate".into(), "1/48000".into()),
                ("node.latency".into(), "960/48000".into()),
                ("node.force-quantum".into(), "960".into()),
                ("node.target".into(), target_serial),
                ("target.object".into(), target_object),
            ],
            client_properties: vec![("application.name".into(), "ZaloCall".into())],
            auto_link: true,
            target_node_id: Some(node_id),
        };
        let remote = PipeWireRemote::connect_default(node_id)
            .map_err(|error| format!("connect PipeWire playback: {error}"))?;
        let stream = PipeWireStream::connect_audio_playback(remote, &caps, &options)
            .map_err(|error| format!("open PipeWire playback stream: {error}"))?;
        crate::zcall_debug!(
            "[zcall-audio] PipeWire playback stream ready: rate=48000, channels=1, format=F32P, target={node_id}"
        );
        Ok(Self {
            stream,
            converted: Vec::with_capacity(3_840),
        })
    }

    pub fn write(&mut self, buffer: &[u8]) -> Result<(), String> {
        if buffer.is_empty() {
            return Ok(());
        }
        if !buffer.len().is_multiple_of(2) {
            return Err("PipeWire playback received a partial S16 sample".into());
        }
        // The call pipeline runs at 16 kHz; the playback graph runs at 48 kHz.
        // Upsample with linear interpolation so PipeWire does not have to
        // resample the linked stream port.
        let input = buffer.as_chunks::<2>().0;
        self.converted.clear();
        self.converted.reserve(input.len().saturating_mul(12));
        for (index, pair) in input.iter().enumerate() {
            let current = f32::from(i16::from_le_bytes(*pair)) / 32_768.0;
            let next = input.get(index + 1).map_or(current, |pair| {
                f32::from(i16::from_le_bytes(*pair)) / 32_768.0
            });
            for position in [0.0_f32, 1.0 / 3.0, 2.0 / 3.0] {
                let sample = current + (next - current) * position;
                self.converted.extend_from_slice(&sample.to_le_bytes());
            }
        }
        if self
            .stream
            .queue_audio_stereo_frame(&self.converted, &self.converted, Duration::from_millis(100))
            .map_err(|error| format!("PipeWire playback write failed: {error}"))?
        {
            Ok(())
        } else {
            Err("PipeWire playback timed out waiting for an output buffer".into())
        }
    }

    #[must_use]
    pub const fn latency_ms() -> Option<u64> {
        None
    }
}

#[cfg(test)]
#[path = "../tests/audio/pipewire.rs"]
mod tests;
