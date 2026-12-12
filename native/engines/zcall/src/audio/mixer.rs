//! Playout of the far end: one jitter buffer for a 1-1 call, one per member
//! (SSRC) mixed together for a group call.
//!
//! A group call gets the audio of every member on the same socket, each with
//! its own SSRC, sequence numbers and Opus stream. A single jitter buffer
//! reset itself every time the SSRC changed, so as soon as two members spoke
//! at once it was reset on nearly every packet and nothing played.

use super::jitter::JitterStats;
use super::JitterBuffer;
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
        crate::zcall_debug!(
            "[zcall-audio] adding member {key} to playout mix (active={})",
            self.streams.len()
        );
        Ok(self.streams.get_mut(&key).expect("inserted above"))
    }

    fn retire(&mut self, key: u32) {
        if let Some(s) = self.streams.remove(&key) {
            let stats = s.jb.stats();
            crate::zcall_debug!(
                "[zcall-audio] retiring member {key}: rx={}, played={}, plc={}, late_drop={}, underrun={}",
                stats.rx_packets,
                stats.played_frames,
                stats.plc_frames,
                stats.late_dropped,
                stats.underrun_count
            );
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
            Err(e) => {
                crate::zcall_log!("[zcall-audio] jitter buffer init failed for member {ssrc}: {e}");
            }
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
            super::clip_guard::apply_soft_limiter(out);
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
