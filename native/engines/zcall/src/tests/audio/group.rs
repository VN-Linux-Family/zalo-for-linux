#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "audio test fixtures use small, known sample-rate and PCM values"
)]

use super::*;
use crate::audio::codec::OpusEncoder;
use crate::audio::{CHANNELS, SAMPLE_RATE};

fn encoded_silence() -> Vec<u8> {
    let pcm = [0i16; FRAME_SAMPLES];
    let mut encoder = OpusEncoder::new(16_000, 1, 24_000).unwrap();
    let mut encoded_packet = [0u8; 256];
    let length = encoder.encode(&pcm, &mut encoded_packet).unwrap();
    encoded_packet[..length].to_vec()
}

struct Talker {
    encoder: OpusEncoder,
    phase: f32,
    frequency: f32,
    amplitude: f32,
    sequence: u16,
}

impl Talker {
    fn new(frequency: f32, first_sequence: u16) -> Self {
        Self {
            encoder: OpusEncoder::new(SAMPLE_RATE.cast_signed(), CHANNELS.cast_signed(), 32_000)
                .unwrap(),
            phase: 0.0,
            frequency,
            amplitude: 8_000.0,
            sequence: first_sequence,
        }
    }

    fn packet(&mut self) -> (u16, Vec<u8>) {
        let step = 2.0 * std::f32::consts::PI * self.frequency / 16_000.0;
        let mut pcm = vec![0i16; FRAME_SAMPLES];
        for sample in &mut pcm {
            *sample = (self.phase.sin() * self.amplitude) as i16;
            self.phase = (self.phase + step) % (2.0 * std::f32::consts::PI);
        }
        let mut encoded = [0u8; 1024];
        let length = self.encoder.encode(&pcm, &mut encoded).unwrap();
        let sequence = self.sequence;
        self.sequence = self.sequence.wrapping_add(1);
        (sequence, encoded[..length].to_vec())
    }
}

#[test]
fn keeps_sequence_rollover_state_per_member() {
    let mut mixer = GroupAudioMixer::new();
    let opus = encoded_silence();
    assert!(mixer.push_packet(10, 65534, 0, opus.clone()));
    assert!(mixer.push_packet(20, 7, 0, opus.clone()));
    assert_eq!(mixer.candidate_roc(10, 0), 1);
    assert_eq!(mixer.candidate_roc(20, 8), 0);
    assert!(mixer.candidate_rocs(10, 0).contains(&1));
    assert!(mixer.candidate_rocs(10, 0).contains(&0));
    assert!(mixer.push_packet(10, 0, 1, opus));
    assert_eq!(mixer.candidate_roc(10, 1), 1);
}

#[test]
fn mixes_multiple_member_decoders_into_one_frame() {
    let mut mixer = GroupAudioMixer::new();
    let opus = encoded_silence();
    for seq in 0..3 {
        assert!(mixer.push_packet(100, seq, 0, opus.clone()));
        assert!(mixer.push_packet(200, seq, 0, opus.clone()));
    }
    let mut output = [123i16; FRAME_SAMPLES];
    assert_eq!(mixer.mix_frame(&mut output), 2);
    assert!(output.iter().all(|sample| sample.abs() <= 2));
}

#[test]
fn mixes_two_live_opus_members_independently() {
    let mut mixer = GroupAudioMixer::new();
    let mut a = Talker::new(440.0, 5_000);
    let mut b = Talker::new(660.0, 120);
    let mut output = [0i16; FRAME_SAMPLES];
    let mut played = 0;

    for _ in 0..200 {
        let (seq, packet) = a.packet();
        assert!(mixer.push_packet(178_378_456, seq, 0, packet));
        let (seq, packet) = b.packet();
        assert!(mixer.push_packet(179_658_303, seq, 0, packet));
        if mixer.mix_frame(&mut output) == 2 {
            played += 1;
        }
    }

    assert_eq!(mixer.member_count(), 2);
    assert!(played >= 195, "both streams played in {played}/200 ticks");
    assert_eq!(mixer.stats().rx_packets, 400);
    assert_eq!(mixer.stats().underrun_count, 0);
}

#[test]
fn mixing_same_phase_talkers_increases_signal_energy() {
    let mut mixer = GroupAudioMixer::new();
    let mut a = Talker::new(440.0, 0);
    let mut b = Talker::new(440.0, 0);
    let mut single = GroupAudioMixer::new();
    let mut solo = Talker::new(440.0, 0);
    let mut mixed_output = [0i16; FRAME_SAMPLES];
    let mut solo_output = [0i16; FRAME_SAMPLES];
    let (mut mixed_energy, mut solo_energy) = (0i64, 0i64);

    for _ in 0..50 {
        let (seq, packet) = a.packet();
        assert!(mixer.push_packet(1, seq, 0, packet));
        let (seq, packet) = b.packet();
        assert!(mixer.push_packet(2, seq, 0, packet));
        let (seq, packet) = solo.packet();
        assert!(single.push_packet(1, seq, 0, packet));

        if mixer.mix_frame(&mut mixed_output) > 0 && single.mix_frame(&mut solo_output) > 0 {
            mixed_energy += mixed_output
                .iter()
                .map(|&sample| i64::from(sample).abs())
                .sum::<i64>();
            solo_energy += solo_output
                .iter()
                .map(|&sample| i64::from(sample).abs())
                .sum::<i64>();
        }
    }

    assert!(
        mixed_energy > solo_energy * 3 / 2,
        "mixed energy {mixed_energy} should exceed solo energy {solo_energy}"
    );
}

#[test]
fn mixing_applies_soft_limiter_when_combined_streams_clip() {
    let mut mixer = GroupAudioMixer::new();
    let mut a = Talker::new(440.0, 0);
    let mut b = Talker::new(440.0, 0);
    a.amplitude = 16_000.0;
    b.amplitude = 16_000.0;
    let mut output = [0i16; FRAME_SAMPLES];

    for _ in 0..20 {
        let (seq, packet) = a.packet();
        assert!(mixer.push_packet(1, seq, 0, packet));
        let (seq, packet) = b.packet();
        assert!(mixer.push_packet(2, seq, 0, packet));
        mixer.mix_frame(&mut output);
    }

    let peak = output.iter().map(|sample| sample.abs()).max().unwrap_or(0);
    assert!(
        peak > 20_000,
        "expected compressed speech peaks, got {peak}"
    );
    assert!(peak <= 32_000, "limiter peak exceeded headroom: {peak}");
}

#[test]
fn rejects_invalid_ssrc_and_empty_payload() {
    let mut mixer = GroupAudioMixer::new();
    assert!(!mixer.push_packet(0, 1, 0, vec![1]));
    assert!(!mixer.push_packet(10, 1, 0, Vec::new()));
    assert_eq!(mixer.member_count(), 0);
}

#[test]
fn refuses_to_mix_undersized_output() {
    let mut mixer = GroupAudioMixer::new();
    assert_eq!(mixer.mix_frame(&mut [0i16; FRAME_SAMPLES - 1]), 0);
}

#[test]
fn retires_idle_members_without_losing_jitter_statistics() {
    let mut mixer = GroupAudioMixer::new();
    let opus = encoded_silence();
    for seq in 0..3 {
        assert!(mixer.push_packet(100, seq, 0, opus.clone()));
    }
    let mut output = [0i16; FRAME_SAMPLES];
    assert_eq!(mixer.mix_frame(&mut output), 1);

    for _ in 0..=MEMBER_IDLE_TICKS {
        mixer.mix_frame(&mut output);
    }

    assert_eq!(mixer.member_count(), 0);
    assert_eq!(mixer.stats().rx_packets, 3);
}

#[test]
fn caps_active_member_streams_like_native_playout() {
    let mut mixer = GroupAudioMixer::new();
    let opus = encoded_silence();
    for ssrc in 1..=(MAX_GROUP_AUDIO_MEMBERS as u32 + 4) {
        assert!(mixer.push_packet(ssrc, 1, 0, opus.clone()));
    }
    assert_eq!(mixer.member_count(), MAX_GROUP_AUDIO_MEMBERS);
}

#[test]
fn exposes_playout_queue_and_prebuffer_settings() {
    let mut mixer = GroupAudioMixer::new();
    let opus = encoded_silence();
    assert_eq!(mixer.min_target(), 3);
    assert_eq!(mixer.queue_len(), 0);
    for seq in 0..2 {
        assert!(mixer.push_packet(42, seq, 0, opus.clone()));
    }
    assert_eq!(mixer.queue_len(), 2);
    assert_eq!(mixer.min_target(), 3);
}
