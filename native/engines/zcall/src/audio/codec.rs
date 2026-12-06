//! Pure-Rust Opus adapter preserving zcall's interleaved s16 API.

use rusty_opus::{
    Application, OpusDecoder as RustOpusDecoder, OpusEncoder as RustOpusEncoder, SignalType,
};

pub struct OpusEncoder {
    inner: RustOpusEncoder,
    channels: usize,
    pcm_f32: Vec<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpusOptions {
    pub bitrate_bps: i32,
    pub complexity: i32,
    pub inband_fec: bool,
}

impl Default for OpusOptions {
    fn default() -> Self {
        Self {
            bitrate_bps: 32_000,
            complexity: 10,
            inband_fec: true,
        }
    }
}

#[must_use]
pub fn options_from_config(config: &serde_json::Value) -> OpusOptions {
    let mut options = OpusOptions::default();
    if let Some(bitrate) = integer_config(config, "audioBitrate").filter(|value| *value > 0) {
        options.bitrate_bps =
            i32::try_from(bitrate.saturating_mul(1000).clamp(6_000, 510_000)).unwrap_or(32_000);
    }
    if let Some(complexity) = integer_config(config, "opusComplex") {
        options.complexity = i32::try_from(complexity.clamp(0, 10)).unwrap_or(10);
    }
    if let Some(fec) = boolean_config(config, "audioFecInband") {
        options.inband_fec = fec;
    }
    options
}

fn integer_config(config: &serde_json::Value, name: &str) -> Option<i64> {
    let value = config.get(name)?;
    match value {
        serde_json::Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_u64().and_then(|value| i64::try_from(value).ok())),
        serde_json::Value::String(text) => text.trim().parse::<i64>().ok(),
        serde_json::Value::Bool(flag) => Some(i64::from(*flag)),
        _ => None,
    }
}

fn boolean_config(config: &serde_json::Value, name: &str) -> Option<bool> {
    let value = config.get(name)?;
    match value {
        serde_json::Value::Bool(flag) => Some(*flag),
        serde_json::Value::Number(number) => number.as_i64().map(|value| value != 0),
        serde_json::Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
            "0" | "false" | "off" => Some(false),
            "1" | "true" | "on" => Some(true),
            _ => None,
        },
        _ => None,
    }
}

impl OpusEncoder {
    pub fn new(sample_rate: i32, channels: i32, bitrate_bps: i32) -> Result<Self, String> {
        Self::with_options(
            sample_rate,
            channels,
            OpusOptions {
                bitrate_bps,
                ..OpusOptions::default()
            },
        )
    }

    pub fn with_options(
        sample_rate: i32,
        channels: i32,
        options: OpusOptions,
    ) -> Result<Self, String> {
        let channels =
            usize::try_from(channels).map_err(|_| "invalid Opus channel count".to_string())?;
        if channels == 0 {
            return Err("invalid Opus channel count".into());
        }
        let mut inner = RustOpusEncoder::new(sample_rate, channels, Application::Voip)
            .map_err(|error| format!("opus encoder create failed: {error:?}"))?;
        inner.bitrate_bps = options.bitrate_bps;
        inner.complexity = options.complexity;
        inner.signal_type = Some(SignalType::Voice);
        inner.use_inband_fec = options.inband_fec;
        inner.lsb_depth = 16;
        Ok(Self {
            inner,
            channels,
            pcm_f32: Vec::new(),
        })
    }

    pub fn encode(&mut self, pcm: &[i16], out_buf: &mut [u8]) -> Result<usize, String> {
        if pcm.is_empty() || !pcm.len().is_multiple_of(self.channels) {
            return Err("invalid Opus PCM frame length".into());
        }
        self.pcm_f32.clear();
        self.pcm_f32
            .extend(pcm.iter().map(|&sample| f32::from(sample) / 32768.0));
        self.inner
            .encode(&self.pcm_f32, pcm.len() / self.channels, out_buf)
            .map_err(|error| format!("opus encode failed: {error:?}"))
    }
}

pub struct OpusDecoder {
    inner: RustOpusDecoder,
    channels: usize,
    pcm_f32: Vec<f32>,
}

impl OpusDecoder {
    pub fn new(sample_rate: i32, channels: i32) -> Result<Self, String> {
        let channels =
            usize::try_from(channels).map_err(|_| "invalid Opus channel count".to_string())?;
        if channels == 0 {
            return Err("invalid Opus channel count".into());
        }
        let inner = RustOpusDecoder::new(sample_rate, channels)
            .map_err(|error| format!("opus decoder create failed: {error:?}"))?;
        Ok(Self {
            inner,
            channels,
            pcm_f32: Vec::new(),
        })
    }

    pub fn decode(
        &mut self,
        payload: &[u8],
        out_pcm: &mut [i16],
        decode_fec: bool,
    ) -> Result<usize, String> {
        if out_pcm.is_empty() || !out_pcm.len().is_multiple_of(self.channels) {
            return Err("invalid Opus output buffer length".into());
        }
        let frame_size = out_pcm.len() / self.channels;
        self.pcm_f32.resize(out_pcm.len(), 0.0);
        let decoded = if decode_fec && !payload.is_empty() {
            self.inner
                .decode_fec(payload, frame_size, &mut self.pcm_f32)
        } else {
            self.inner.decode(payload, frame_size, &mut self.pcm_f32)
        }
        .map_err(|error| format!("opus decode failed: {error:?}"))?;
        let samples = decoded.saturating_mul(self.channels).min(out_pcm.len());
        for (dst, &src) in out_pcm.iter_mut().zip(self.pcm_f32.iter()).take(samples) {
            *dst = (src * 32768.0)
                .round()
                .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
        }
        Ok(decoded)
    }
}

#[cfg(test)]
#[path = "../tests/audio/codec.rs"]
mod tests;
