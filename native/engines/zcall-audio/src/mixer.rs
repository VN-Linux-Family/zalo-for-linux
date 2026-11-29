//! Playout of the far end: one jitter buffer for a 1-1 call, one per member
//! (SSRC) mixed together for a group call.
//!
//! A group call gets the audio of every member on the same socket, each with
//! its own SSRC, sequence numbers and Opus stream. A single jitter buffer
//! reset itself every time the SSRC changed, so as soon as two members spoke
//! at once it was reset on nearly every packet and nothing played.

use crate::jitter_buffer::{JitterBuffer, JitterStats};
use std::collections::HashMap;

/// Members kept at once. The SFU forwards far fewer speakers than that.
const MAX_STREAMS: usize = 16;
/// A member's buffer is dropped after this many 20 ms ticks without a packet.
const IDLE_TICKS: u32 = 150; // 3 s

struct Stream {
    jb: JitterBuffer,
    idle_ticks: u32,
}

pub struct Playout {
    mix: bool,
    sample_rate: i32,
    channels: i32,
    depth_frames: usize,
    min_target: usize,
    streams: HashMap<u32, Stream>,
    scratch: Vec<i16>,
    acc: Vec<i32>,
    /// Counters of the buffers already dropped, so the totals never go back.
    retired: JitterStats,
}

impl Playout {
    pub fn new(
        mix: bool,
        sample_rate: i32,
        channels: i32,
        depth_frames: usize,
        min_target: usize,
    ) -> Result<Self, String> {
        let mut playout = Self {
            mix,
            sample_rate,
            channels,
            depth_frames,
            min_target,
            streams: HashMap::new(),
            scratch: Vec::new(),
            acc: Vec::new(),
            retired: JitterStats::default(),
        };
        // Fail at start rather than at the first packet if Opus is unusable.
        playout.stream(0)?;
        if mix {
            playout.streams.clear();
        }
        Ok(playout)
    }

    fn stream(&mut self, key: u32) -> Result<&mut Stream, String> {
        if !self.streams.contains_key(&key) {
            if self.streams.len() >= MAX_STREAMS {
                // Make room by dropping the member silent for the longest.
                if let Some(&oldest) = self
                    .streams
                    .iter()
                    .max_by_key(|(_, s)| s.idle_ticks)
                    .map(|(k, _)| k)
                {
                    self.retire(oldest);
                }
            }
            let mut jb = JitterBuffer::new(self.sample_rate, self.channels, self.depth_frames)?;
            jb.set_min_target(self.min_target);
            self.streams.insert(key, Stream { jb, idle_ticks: 0 });
        }
        Ok(self.streams.get_mut(&key).expect("inserted above"))
    }

    fn retire(&mut self, key: u32) {
        if let Some(s) = self.streams.remove(&key) {
            let st = s.jb.stats();
            self.retired.rx_packets += st.rx_packets;
            self.retired.played_frames += st.played_frames;
            self.retired.plc_frames += st.plc_frames;
            self.retired.late_dropped += st.late_dropped;
            self.retired.underrun_count += st.underrun_count;
        }
    }

    pub fn push(&mut self, idx: u32, ssrc: u32, opus_data: Vec<u8>) {
        if !self.mix {
            // 1-1: one stream; a new SSRC (the peer restarted) resets it.
            if let Ok(s) = self.stream(0) {
                s.jb.push_with_ssrc(idx, ssrc, opus_data);
            }
            return;
        }
        match self.stream(ssrc) {
            Ok(s) => {
                s.idle_ticks = 0;
                s.jb.push(idx, opus_data);
            }
            Err(e) => eprintln!("[audio-io] fault: speaker: jitter buffer init failed: {e}"),
        }
    }

    /// Fills `out` with the next 20 ms of every member mixed. False when no
    /// member had anything to play.
    pub fn pop_frame(&mut self, out: &mut [i16]) -> bool {
        if !self.mix {
            return self
                .streams
                .get_mut(&0)
                .is_some_and(|s| s.jb.pop_frame(out));
        }

        self.scratch.resize(out.len(), 0);
        self.acc.clear();
        self.acc.resize(out.len(), 0);
        let mut playing = 0usize;
        let mut idle = Vec::new();
        for (&key, s) in &mut self.streams {
            s.idle_ticks = s.idle_ticks.saturating_add(1);
            if s.jb.pop_frame(&mut self.scratch) {
                playing += 1;
                for (a, &v) in self.acc.iter_mut().zip(self.scratch.iter()) {
                    *a += i32::from(v);
                }
            } else if s.idle_ticks > IDLE_TICKS {
                idle.push(key);
            }
        }
        for key in idle {
            self.retire(key);
        }

        if playing == 0 {
            return false;
        }
        for (o, &a) in out.iter_mut().zip(self.acc.iter()) {
            *o = a.clamp(-32767, 32767) as i16;
        }
        if playing > 1 {
            crate::apply_soft_limiter(out);
        }
        true
    }

    pub fn min_target(&self) -> usize {
        self.streams
            .values()
            .next()
            .map_or(self.min_target, |s| s.jb.min_target())
    }

    /// Deepest member queue.
    pub fn queue_len(&self) -> usize {
        self.streams
            .values()
            .map(|s| s.jb.queue_len())
            .max()
            .unwrap_or(0)
    }

    pub fn streams(&self) -> usize {
        self.streams.len()
    }

    /// Totals over every member, including the ones already dropped.
    pub fn stats(&self) -> JitterStats {
        let mut t = self.retired.clone();
        for s in self.streams.values() {
            let st = s.jb.stats();
            t.rx_packets += st.rx_packets;
            t.played_frames += st.played_frames;
            t.plc_frames += st.plc_frames;
            t.late_dropped += st.late_dropped;
            t.underrun_count += st.underrun_count;
        }
        t
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::cast_possible_wrap,
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "test helpers: small audio constants"
    )]
    use super::*;
    use crate::opus_codec::OpusEncoder;
    use crate::protocol::{CHANNELS, FRAME_SAMPLES, SAMPLE_RATE};

    struct Talker {
        enc: OpusEncoder,
        phase: f32,
        freq: f32,
        seq: u32,
    }

    impl Talker {
        fn new(freq: f32, first_seq: u32) -> Self {
            Self {
                enc: OpusEncoder::new(SAMPLE_RATE as i32, CHANNELS as i32, 32000).unwrap(),
                phase: 0.0,
                freq,
                seq: first_seq,
            }
        }

        fn packet(&mut self) -> (u32, Vec<u8>) {
            let step = 2.0 * std::f32::consts::PI * self.freq / SAMPLE_RATE as f32;
            let mut pcm = vec![0i16; FRAME_SAMPLES];
            for s in &mut pcm {
                *s = (self.phase.sin() * 8000.0) as i16;
                self.phase = (self.phase + step) % (2.0 * std::f32::consts::PI);
            }
            let mut buf = vec![0u8; 1024];
            let n = self.enc.encode(&pcm, &mut buf).unwrap();
            let seq = self.seq;
            self.seq = self.seq.wrapping_add(1);
            (seq, buf[..n].to_vec())
        }
    }

    fn group() -> Playout {
        Playout::new(true, SAMPLE_RATE as i32, CHANNELS as i32, 10, 3).unwrap()
    }

    #[test]
    fn two_members_talking_at_once_both_play() {
        // Interleaved packets from two SSRCs with unrelated sequence numbers,
        // as in the 3-person call of 2026-11-28 (178378456 and 179658303).
        let mut p = group();
        let mut a = Talker::new(440.0, 5000);
        let mut b = Talker::new(660.0, 120);
        let mut out = vec![0i16; FRAME_SAMPLES];
        let mut played = 0;
        for _ in 0..200 {
            let (seq, pkt) = a.packet();
            p.push(seq, 178_378_456, pkt);
            let (seq, pkt) = b.packet();
            p.push(seq, 179_658_303, pkt);
            if p.pop_frame(&mut out) {
                played += 1;
            }
        }
        assert_eq!(p.streams(), 2);
        let st = p.stats();
        assert_eq!(st.rx_packets, 400);
        // Every tick after priming plays, and each tick plays both members.
        assert!(played >= 195, "played {played} of 200 ticks");
        assert!(
            st.played_frames >= 390,
            "played {} frames",
            st.played_frames
        );
        assert_eq!(st.underrun_count, 0);
    }

    #[test]
    fn the_mix_carries_both_members() {
        let mut p = group();
        let mut a = Talker::new(440.0, 0);
        let mut b = Talker::new(440.0, 0);
        let mut alone = Playout::new(true, SAMPLE_RATE as i32, CHANNELS as i32, 10, 3).unwrap();
        let mut a2 = Talker::new(440.0, 0);
        let mut out = vec![0i16; FRAME_SAMPLES];
        let mut out_alone = vec![0i16; FRAME_SAMPLES];
        let (mut both, mut one) = (0i64, 0i64);
        for _ in 0..50 {
            let (s, pkt) = a.packet();
            p.push(s, 1, pkt);
            let (s, pkt) = b.packet();
            p.push(s, 2, pkt);
            let (s, pkt) = a2.packet();
            alone.push(s, 1, pkt);
            if p.pop_frame(&mut out) && alone.pop_frame(&mut out_alone) {
                both += out.iter().map(|&v| i64::from(v).abs()).sum::<i64>();
                one += out_alone.iter().map(|&v| i64::from(v).abs()).sum::<i64>();
            }
        }
        // Two members saying the same thing in phase add up to about twice one.
        assert!(both > one * 3 / 2, "mix {both} vs one member {one}");
    }

    #[test]
    fn a_member_who_stops_is_dropped_and_counts_stay() {
        let mut p = group();
        let mut a = Talker::new(440.0, 0);
        let mut b = Talker::new(660.0, 0);
        let mut out = vec![0i16; FRAME_SAMPLES];
        for _ in 0..20 {
            let (s, pkt) = a.packet();
            p.push(s, 1, pkt);
            let (s, pkt) = b.packet();
            p.push(s, 2, pkt);
            p.pop_frame(&mut out);
        }
        let before = p.stats();
        // Member 2 leaves; member 1 keeps talking.
        for _ in 0..(IDLE_TICKS + 10) {
            let (s, pkt) = a.packet();
            p.push(s, 1, pkt);
            assert!(p.pop_frame(&mut out));
        }
        assert_eq!(p.streams(), 1);
        let after = p.stats();
        assert!(after.rx_packets >= before.rx_packets);
        assert!(after.played_frames >= before.played_frames);
    }

    #[test]
    fn one_to_one_keeps_a_single_buffer_reset_on_a_new_ssrc() {
        let mut p = Playout::new(false, SAMPLE_RATE as i32, CHANNELS as i32, 10, 2).unwrap();
        let mut a = Talker::new(440.0, 100);
        let mut out = vec![0i16; FRAME_SAMPLES];
        for _ in 0..5 {
            let (s, pkt) = a.packet();
            p.push(s, 7, pkt);
        }
        assert!(p.pop_frame(&mut out));
        // The peer restarts with a new SSRC: the same buffer starts over.
        let mut b = Talker::new(440.0, 9000);
        let (s, pkt) = b.packet();
        p.push(s, 8, pkt);
        assert_eq!(p.streams(), 1);
        assert_eq!(p.queue_len(), 1);
    }

    #[test]
    fn caps_the_number_of_members() {
        let mut p = group();
        let mut out = vec![0i16; FRAME_SAMPLES];
        let mut t = Talker::new(440.0, 0);
        for ssrc in 1..=(MAX_STREAMS as u32 + 4) {
            let (s, pkt) = t.packet();
            p.push(s, ssrc, pkt);
            p.pop_frame(&mut out);
        }
        assert_eq!(p.streams(), MAX_STREAMS);
    }
}
