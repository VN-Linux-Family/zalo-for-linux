use super::*;

#[test]
fn audio_meter_reports_peak_and_rms() {
    let format = NegotiatedAudioFormat {
        sample_format: AudioSampleFormat::S16Le,
        rate: 48_000,
        channels: 2,
    };
    let data = [i16::MIN, 16_384, 0, -16_384]
        .into_iter()
        .flat_map(i16::to_le_bytes)
        .collect::<Vec<_>>();
    let meter = AudioMeter::measure(&data, format).unwrap();
    assert_eq!(meter.peak, 1.0);
    assert!((meter.rms - (1.5_f32 / 4.0).sqrt()).abs() < 0.0001);
}

#[test]
fn audio_meter_exposes_per_channel_peak_rms_and_dbfs() {
    let format = NegotiatedAudioFormat {
        sample_format: AudioSampleFormat::F32Le,
        rate: 48_000,
        channels: 2,
    };
    let samples = [0.5_f32, 0.25, -0.5, -0.25];
    let data = samples
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    let meter = AudioMeter::measure(&data, format).unwrap();
    assert_eq!(meter.frames, 2);
    assert_eq!(meter.channels.len(), 2);
    assert_eq!(meter.peak, 0.5);
    assert!((meter.rms - 0.395_284_7).abs() < 0.0001);
    assert!((meter.channels[0].rms - 0.5).abs() < 0.0001);
    assert!((meter.channels[1].rms - 0.25).abs() < 0.0001);
    assert!((meter.peak_dbfs - -6.0206).abs() < 0.001);
    assert!((meter.rms_dbfs - 20.0 * meter.rms.log10()).abs() < 0.0001);
    assert!((meter.level() - meter.rms).abs() < f32::EPSILON);
}

#[test]
fn audio_meter_reports_silence_as_negative_infinity_dbfs() {
    let format = NegotiatedAudioFormat {
        sample_format: AudioSampleFormat::S16Le,
        rate: 16_000,
        channels: 1,
    };
    let meter = AudioMeter::measure(&[0; 4], format).unwrap();
    assert_eq!(meter.peak, 0.0);
    assert_eq!(meter.rms, 0.0);
    assert_eq!(meter.peak_dbfs, f32::NEG_INFINITY);
    assert_eq!(meter.rms_dbfs, f32::NEG_INFINITY);
    assert_eq!(meter.level(), 0.0);
}

#[test]
fn audio_meter_rejects_partial_frames_and_non_finite_samples() {
    let stereo = NegotiatedAudioFormat {
        sample_format: AudioSampleFormat::F32Le,
        rate: 48_000,
        channels: 2,
    };
    assert!(AudioMeter::measure(&[0; 4], stereo).is_err());
    assert!(AudioMeter::measure(&f32::NAN.to_le_bytes().repeat(2), stereo).is_err());
}
