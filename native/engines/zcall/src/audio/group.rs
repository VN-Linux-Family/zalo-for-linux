//! Per-member group audio jitter buffers and software mixer.

use super::clip_guard::apply_soft_limiter;
use super::jitter::JitterStats;
use super::{JitterBuffer, FRAME_SAMPLES};
use std::collections::HashMap;

/// Match the native zcall-audio playout cap; the SFU normally forwards fewer
/// simultaneous speakers than this.
const MAX_GROUP_AUDIO_MEMBERS: usize = 16;
/// Retire a member after 3 seconds (150 × 20 ms) without a packet.
const MEMBER_IDLE_TICKS: u32 = 150;
const GROUP_JITTER_DEPTH: usize = 10;
const GROUP_MIN_TARGET: usize = 3;

struct MemberAudio {
    jitter: JitterBuffer,
    roc: u32,
    last_seq: Option<u16>,
    idle_ticks: u32,
    primed: bool,
}

/// Maintains an independent sequence/ROC and Opus decoder for each RTP SSRC,
/// then mixes one decoded frame from each active member into a mono output.
pub struct GroupAudioMixer {
    members: HashMap<u32, MemberAudio>,
    acc: Vec<i32>,
    scratch: Vec<i16>,
    idle: Vec<u32>,
    retired: JitterStats,
}

impl GroupAudioMixer {
    #[must_use]
    pub fn new() -> Self {
        Self {
            members: HashMap::new(),
            acc: vec![0; FRAME_SAMPLES],
            scratch: vec![0; FRAME_SAMPLES],
            idle: Vec::new(),
            retired: JitterStats::default(),
        }
    }

    /// Estimate the SRTP rollover counter for an incoming sequence number.
    /// Call `push_packet` only after packet authentication succeeds.
    #[must_use]
    pub fn candidate_roc(&self, ssrc: u32, seq: u16) -> u32 {
        let Some(member) = self.members.get(&ssrc) else {
            return 0;
        };
        let Some(last) = member.last_seq else {
            return member.roc;
        };
        if seq < last && last.wrapping_sub(seq) > 0x8000 {
            member.roc.wrapping_add(1)
        } else if seq > last && seq.wrapping_sub(last) > 0x8000 && member.roc > 0 {
            member.roc - 1
        } else {
            member.roc
        }
    }

    /// Candidate order follows PR #220: guessed ROC first, then ROC 0 and
    /// adjacent rollover values. SRTP HMAC decides which candidate is valid.
    #[must_use]
    pub fn candidate_rocs(&self, ssrc: u32, seq: u16) -> Vec<u32> {
        let guessed = self.candidate_roc(ssrc, seq);
        let mut values = vec![guessed, 0, guessed.wrapping_add(1)];
        if guessed > 0 {
            values.push(guessed - 1);
        }
        let mut seen = std::collections::HashSet::new();
        values.retain(|value| seen.insert(*value));
        values
    }

    /// Queue one authenticated/decoded RTP payload. Returns false for an
    /// invalid payload or when a new member's decoder cannot be initialized.
    pub fn push_packet(&mut self, ssrc: u32, seq: u16, roc: u32, opus: Vec<u8>) -> bool {
        if ssrc == 0 || opus.is_empty() {
            return false;
        }
        if !self.members.contains_key(&ssrc) && self.members.len() >= MAX_GROUP_AUDIO_MEMBERS {
            // Make room by dropping the member that has been silent longest.
            if let Some(oldest) = self
                .members
                .iter()
                .max_by_key(|(_, member)| member.idle_ticks)
                .map(|(&key, _)| key)
            {
                self.retire(oldest);
            }
        }
        let is_new = !self.members.contains_key(&ssrc);
        if is_new {
            crate::zcall_debug!(
                "[zcall-audio] group member {ssrc} joining the mixer (members={})",
                self.members.len() + 1
            );
        }
        let member = if let Some(member) = self.members.get_mut(&ssrc) {
            member
        } else {
            let Ok(mut jitter) = JitterBuffer::new(16_000, 1, GROUP_JITTER_DEPTH) else {
                crate::zcall_log!("[zcall-audio] group member {ssrc}: jitter buffer init failed");
                return false;
            };
            jitter.set_min_target(GROUP_MIN_TARGET);
            self.members.entry(ssrc).or_insert(MemberAudio {
                jitter,
                roc: 0,
                last_seq: None,
                idle_ticks: 0,
                primed: false,
            })
        };
        member.jitter.push((roc << 16) | u32::from(seq), opus);
        if let Some(last) = member.last_seq {
            let previous = (u64::from(member.roc) << 16) | u64::from(last);
            let next = (u64::from(roc) << 16) | u64::from(seq);
            if next > previous || previous - next > 100 {
                member.roc = roc;
                member.last_seq = Some(seq);
            }
        } else {
            member.roc = roc;
            member.last_seq = Some(seq);
        }
        member.idle_ticks = 0;
        member.primed |= member.jitter.is_ready();
        true
    }

    /// Decode and sum one frame per primed member using a wide accumulator,
    /// then apply the same soft limiter as the native zcall-audio mixer.
    /// Returns the number of member streams mixed into this frame.
    pub fn mix_frame(&mut self, output: &mut [i16]) -> usize {
        if output.len() < FRAME_SAMPLES {
            return 0;
        }
        output[..FRAME_SAMPLES].fill(0);
        self.acc.fill(0);
        let mut mixed = 0usize;
        self.idle.clear();
        for (&ssrc, member) in &mut self.members {
            member.idle_ticks = member.idle_ticks.saturating_add(1);
            if !member.primed {
                member.primed = member.jitter.is_ready();
                if !member.primed {
                    if member.idle_ticks > MEMBER_IDLE_TICKS {
                        self.idle.push(ssrc);
                    }
                    continue;
                }
            }
            if !member.jitter.pop_frame(&mut self.scratch) {
                if member.idle_ticks > MEMBER_IDLE_TICKS {
                    self.idle.push(ssrc);
                }
                continue;
            }
            mixed += 1;
            for (sum, sample) in self.acc.iter_mut().zip(self.scratch.iter()) {
                *sum += i32::from(*sample);
            }
        }
        while let Some(ssrc) = self.idle.pop() {
            self.retire(ssrc);
        }
        for (out, sum) in output[..FRAME_SAMPLES].iter_mut().zip(self.acc.iter()) {
            *out = (*sum).clamp(-32767, 32767) as i16;
        }
        if mixed > 1 {
            apply_soft_limiter(&mut output[..FRAME_SAMPLES]);
        }
        mixed
    }

    #[must_use]
    pub fn member_count(&self) -> usize {
        self.members.len()
    }

    /// Configured prebuffer target shared by every member's jitter buffer.
    #[must_use]
    pub const fn min_target(&self) -> usize {
        GROUP_MIN_TARGET
    }

    /// Deepest member queue, matching the native playout diagnostics.
    #[must_use]
    pub fn queue_len(&self) -> usize {
        self.members
            .values()
            .map(|member| member.jitter.queue_len())
            .max()
            .unwrap_or(0)
    }

    /// Totals include members already retired from the active mixer.
    #[must_use]
    pub fn stats(&self) -> JitterStats {
        let mut total = self.retired.clone();
        for member in self.members.values() {
            let stats = member.jitter.stats();
            total.rx_packets += stats.rx_packets;
            total.played_frames += stats.played_frames;
            total.plc_frames += stats.plc_frames;
            total.late_dropped += stats.late_dropped;
            total.underrun_count += stats.underrun_count;
        }
        total
    }

    fn retire(&mut self, ssrc: u32) {
        if let Some(member) = self.members.remove(&ssrc) {
            let stats = member.jitter.stats();
            crate::zcall_debug!(
                "[zcall-audio] group member {ssrc} left the mixer: rx={}, played={}, plc={}, late_drop={}, underrun={}, remaining={}",
                stats.rx_packets,
                stats.played_frames,
                stats.plc_frames,
                stats.late_dropped,
                stats.underrun_count,
                self.members.len()
            );
            self.retired.rx_packets += stats.rx_packets;
            self.retired.played_frames += stats.played_frames;
            self.retired.plc_frames += stats.plc_frames;
            self.retired.late_dropped += stats.late_dropped;
            self.retired.underrun_count += stats.underrun_count;
        }
    }
}

impl Default for GroupAudioMixer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[path = "../tests/audio/group.rs"]
mod tests;
