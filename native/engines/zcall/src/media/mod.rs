//! Media transport backend implementing ZRTP over UDP with SRTP and Opus audio.

pub mod rate;

use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::audio::backend::{
    get_source_volume, probe_audio_hardware, pulse_get_source_info, pulse_normalize_own_stream,
    set_source_mute, set_source_volume,
};
use crate::audio::{
    clip_guard::{apply_soft_limiter, ClipGuard},
    compute_rfc6464_level,
    group::GroupAudioMixer,
    leveler::MicLeveler,
    Apm, AudioPlayer, AudioRecorder, JitterBuffer, OpusEncoder, FRAME_BYTES, FRAME_SAMPLES,
    SAMPLE_RATE,
};
use crate::crypto::srtp::{
    hmac_sha1, master_from_sess_id, parse_rtp_header_len, protect_rtp, protect_rtp_no_seq,
    session_keys, unprotect_rtp_no_seq, unprotect_rtp_with_profile, SrtpKeys,
};
use crate::media::rate::{max_reported_loss, RateTotals, SendRateController, VideoProfile};
use crate::protocol::group::{
    build_group_init_zrtp_packet, build_group_video_quality_config,
    build_group_video_quality_request, build_share_init_zrtp_packet, build_share_zavi_ping_packet,
    group_video_plan as parse_group_video_plan, parse_group_video_quality_request,
    parse_room_updated, select_group_video_quality, GroupInitLayout, GroupVideoLayer,
    GroupVideoPlan, GroupVideoQualityRequest,
};
use crate::protocol::rtcp::{
    build_nack_many, build_tmmbn, NackFeedback, NackTracker, RtcpEvents, RtcpFeedback, Tmmbr,
};
use crate::protocol::rtp::{
    build_audio_rtp_header, build_group_audio_rtp_header, build_group_video_rtp_header,
    parse_rfc6464_audio_level, GroupVideoHeader,
};

use crate::protocol::zrtp::{
    build_change_address_packet, build_end_call_packet, build_init_zrtp_packet, build_ping_packet,
    build_req_forward_packet, build_zavi_ping_packet, msg_types, p2p, parse_server_reply,
    wrap_media_packet,
};

use crate::video::{packetize_frame, VideoAssembler, VideoFrame, VIDEO_PT_INTER, VIDEO_PT_KEY};

const GROUP_SRTP_PROFILE_DISCOVERY_LIMIT: u8 = 4;

struct PlayoutWriteContext<'a> {
    player: &'a mut Option<AudioPlayer>,
    apm: Option<&'a Apm>,
    far_active: &'a AtomicBool,
    last_far_speech: &'a mut Instant,
    speaker_fault_reported: &'a mut bool,
    media_events: &'a Mutex<VecDeque<GroupMediaEvent>>,
    last_reopen: &'a mut Instant,
    write_block_ms: &'a mut u64,
    write_count: &'a mut u32,
    max_write_ms: &'a mut u64,
    non_blocking_streak: &'a mut u32,
}

struct PlayoutAudioDiagnostics<'a> {
    params: &'a Mutex<Option<MediaSessionParams>>,
    jitter_buffer: Option<&'a Arc<Mutex<JitterBuffer>>>,
    group_audio: &'a Arc<Mutex<GroupAudioMixer>>,
}

impl PlayoutWriteContext<'_> {
    fn write_frame(
        &mut self,
        pcm_out: &[i16; FRAME_SAMPLES],
        silence: &[u8],
        has_frame: bool,
        muted: bool,
    ) -> bool {
        let Some(output) = self.player.as_mut() else {
            return false;
        };
        let started = Instant::now();
        let result = if muted || !has_frame {
            if !muted {
                self.far_active.store(false, Ordering::Relaxed);
            }
            output.write(silence)
        } else {
            if let Some(apm) = self.apm {
                apm.process_render(pcm_out);
            }
            let sum_sq: i64 = pcm_out
                .iter()
                .map(|&sample| i64::from(sample) * i64::from(sample))
                .sum();
            let mean_sq = sum_sq / i64::try_from(FRAME_SAMPLES).unwrap_or(i64::MAX);
            if mean_sq > 100_000 {
                *self.last_far_speech = Instant::now();
                self.far_active.store(true, Ordering::Relaxed);
            }
            output.write(bytemuck::cast_slice(pcm_out))
        };
        let elapsed_ms = started.elapsed().as_millis() as u64;
        match result {
            Ok(()) => {
                if *self.speaker_fault_reported {
                    if let Ok(mut events) = self.media_events.lock() {
                        events.push_back(GroupMediaEvent::AudioRecovered("speaker".into()));
                    }
                    *self.speaker_fault_reported = false;
                }
                *self.write_block_ms += elapsed_ms;
                *self.write_count = self.write_count.saturating_add(1);
                *self.max_write_ms = (*self.max_write_ms).max(elapsed_ms);
                if elapsed_ms == 0 {
                    *self.non_blocking_streak = self.non_blocking_streak.saturating_add(1);
                } else {
                    *self.non_blocking_streak = 0;
                }
                true
            }
            Err(error) => {
                crate::zcall_log!("[zcall-media] audio playback write failed; reopening: {error}");
                if !*self.speaker_fault_reported {
                    if let Ok(mut events) = self.media_events.lock() {
                        events.push_back(GroupMediaEvent::AudioFault("speaker".into()));
                    }
                    *self.speaker_fault_reported = true;
                }
                *self.player = None;
                *self.last_reopen = Instant::now();
                false
            }
        }
    }
}

fn log_playout_diagnostics(
    last_diag: &mut Instant,
    audio: &PlayoutAudioDiagnostics<'_>,
    player: Option<&AudioPlayer>,
    mic_volume: u8,
    write_block_ms: &mut u64,
    write_count: &mut u32,
    max_write_ms: &mut u64,
) {
    if last_diag.elapsed() < Duration::from_secs(5) {
        return;
    }
    let is_group = audio
        .params
        .lock()
        .ok()
        .and_then(|params| {
            params
                .as_ref()
                .map(|params| params.kind == MediaKind::Group)
        })
        .unwrap_or(false);
    let jitter_diag = if is_group {
        audio.group_audio.lock().ok().map(|mixer| {
            let stats = mixer.stats();
            format!(
                "group streams={} rx={} play={} q={}/{} plc={} late_drop={} under={}",
                mixer.member_count(),
                stats.rx_packets,
                stats.played_frames,
                mixer.queue_len(),
                mixer.min_target(),
                stats.plc_frames,
                stats.late_dropped,
                stats.underrun_count
            )
        })
    } else if let Some(jitter) = audio.jitter_buffer {
        jitter.lock().ok().map(|jitter| {
            let stats = jitter.stats();
            format!(
                "rx={} play={} q={}/{} plc={} late_drop={} under={}",
                stats.rx_packets,
                stats.played_frames,
                jitter.queue_len(),
                jitter.min_target(),
                stats.plc_frames,
                stats.late_dropped,
                stats.underrun_count
            )
        })
    } else {
        None
    }
    .unwrap_or_else(|| "audio stats unavailable".into());
    let average_write = if *write_count > 0 {
        *write_block_ms / u64::from(*write_count)
    } else {
        0
    };
    let latency = player.and_then(AudioPlayer::latency_ms).unwrap_or_default();
    crate::zcall_log!(
        "[zcall-media] playout: [{jitter_diag} write={}ms max={}ms pa_lat={}ms] mic={}% ",
        average_write,
        *max_write_ms,
        latency,
        mic_volume
    );
    *last_diag = Instant::now();
    *write_block_ms = 0;
    *write_count = 0;
    *max_write_ms = 0;
}

fn open_playback_device(
    speaker_device: Option<&str>,
    media_events: &Mutex<VecDeque<GroupMediaEvent>>,
    speaker_fault_reported: &mut bool,
) -> Option<AudioPlayer> {
    match AudioPlayer::new(speaker_device) {
        Ok(player) => {
            crate::zcall_log!(
                "[zcall-media] speaker output active: device={speaker_device:?}, backend={}",
                player.backend_name()
            );
            if *speaker_fault_reported {
                if let Ok(mut events) = media_events.lock() {
                    events.push_back(GroupMediaEvent::AudioRecovered("speaker".into()));
                }
                *speaker_fault_reported = false;
            }
            Some(player)
        }
        Err(error) => {
            crate::zcall_log!("[zcall-media] audio playback open failed: {error}");
            if !*speaker_fault_reported {
                if let Ok(mut events) = media_events.lock() {
                    events.push_back(GroupMediaEvent::AudioFault("speaker".into()));
                }
                *speaker_fault_reported = true;
            }
            None
        }
    }
}

fn reopen_playback_if_needed(
    player: &mut Option<AudioPlayer>,
    speaker_device: &mut Option<String>,
    devices: &Mutex<(Option<String>, Option<String>)>,
    last_reopen: &mut Instant,
    non_blocking_streak: &mut u32,
    media_events: &Mutex<VecDeque<GroupMediaEvent>>,
    speaker_fault_reported: &mut bool,
) {
    if player.is_none() && last_reopen.elapsed() >= Duration::from_millis(500) {
        *last_reopen = Instant::now();
        let selected = speaker_device.clone();
        let mut reopened = AudioPlayer::new(selected.as_deref()).ok();
        if let Some(player) = reopened.as_ref() {
            crate::zcall_log!(
                "[zcall-media] speaker output reopened: device={selected:?}, backend={}",
                player.backend_name()
            );
        }
        if reopened.is_none() && selected.is_some() {
            crate::zcall_log!(
                "[zcall-media] selected speaker unavailable; falling back to the default"
            );
            if let Ok(mut devices) = devices.lock() {
                devices.1 = None;
            }
            *speaker_device = None;
            reopened = AudioPlayer::new(None).ok();
        }
        if let Some(reopened) = reopened {
            crate::zcall_log!("[zcall-media] audio playback stream recovered");
            if *speaker_fault_reported {
                if let Ok(mut events) = media_events.lock() {
                    events.push_back(GroupMediaEvent::AudioRecovered("speaker".into()));
                }
                *speaker_fault_reported = false;
            }
            *player = Some(reopened);
            *non_blocking_streak = 0;
        }
    }
}

fn playout_has_frame(
    params: &Mutex<Option<MediaSessionParams>>,
    jitter_buffer: Option<&Arc<Mutex<JitterBuffer>>>,
    group_audio: &Mutex<GroupAudioMixer>,
    pcm_out: &mut [i16; FRAME_SAMPLES],
) -> bool {
    let is_group = params
        .lock()
        .ok()
        .and_then(|params| {
            params
                .as_ref()
                .map(|params| params.kind == MediaKind::Group)
        })
        .unwrap_or(false);
    if is_group {
        group_audio
            .lock()
            .is_ok_and(|mut mixer| mixer.mix_frame(pcm_out) > 0)
    } else {
        jitter_buffer
            .and_then(|jitter| {
                jitter
                    .lock()
                    .ok()
                    .map(|mut jitter| jitter.pop_frame(pcm_out))
            })
            .unwrap_or(false)
    }
}

struct PlayoutWorker {
    running: Arc<AtomicBool>,
    audio_enabled: Arc<AtomicBool>,
    devices: Arc<Mutex<(Option<String>, Option<String>)>>,
    device_generation: Arc<AtomicU64>,
    speaker_off: Arc<AtomicBool>,
    params: Arc<Mutex<Option<MediaSessionParams>>>,
    jitter_buffer: Option<Arc<Mutex<JitterBuffer>>>,
    group_audio: Arc<Mutex<GroupAudioMixer>>,
    apm: Option<Arc<Apm>>,
    far_active: Arc<AtomicBool>,
    mic_volume: Arc<AtomicU8>,
    media_events: Arc<Mutex<VecDeque<GroupMediaEvent>>>,
}

struct PlayoutDeviceRefresh<'a> {
    player: &'a mut Option<AudioPlayer>,
    speaker_device: &'a mut Option<String>,
    devices: &'a Arc<Mutex<(Option<String>, Option<String>)>>,
    speaker_fault_reported: &'a mut bool,
    active_generation: &'a mut u64,
    non_blocking_streak: &'a mut u32,
    last_reopen: &'a mut Instant,
    media_events: &'a Arc<Mutex<VecDeque<GroupMediaEvent>>>,
    generation: u64,
}

fn refresh_playout_device(context: PlayoutDeviceRefresh<'_>) {
    let PlayoutDeviceRefresh {
        player,
        speaker_device,
        devices,
        speaker_fault_reported,
        active_generation,
        non_blocking_streak,
        last_reopen,
        media_events,
        generation,
    } = context;
    *speaker_device = devices.lock().map_or(None, |devices| devices.1.clone());
    *player = open_playback_device(
        speaker_device.as_deref(),
        media_events,
        speaker_fault_reported,
    );
    if player.is_none() && speaker_device.is_some() {
        crate::zcall_log!(
            "[zcall-media] selected speaker unavailable; falling back to the default"
        );
        *speaker_device = None;
        if let Ok(mut devices) = devices.lock() {
            devices.1 = None;
        }
        *player = open_playback_device(None, media_events, speaker_fault_reported);
    }
    *active_generation = generation;
    *non_blocking_streak = 0;
    *last_reopen = Instant::now();
}

fn spawn_playout_worker(worker: PlayoutWorker) {
    let PlayoutWorker {
        running,
        audio_enabled,
        devices,
        device_generation,
        speaker_off,
        params,
        jitter_buffer,
        group_audio,
        apm,
        far_active,
        mic_volume,
        media_events,
    } = worker;
    let _ = thread::Builder::new()
        .name("zcall-playout".into())
        .spawn(move || {
            let mut speaker_device: Option<String> = None;
            let mut player: Option<AudioPlayer> = None;
            let mut speaker_fault_reported = false;
            let mut active_generation = u64::MAX;
            let mut last_reopen = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
            let mut last_far_speech = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
            let mut last_diag = Instant::now();
            let mut write_block_ms = 0u64;
            let mut write_count = 0u32;
            let mut max_write_ms = 0u64;
            let mut non_blocking_streak = 0u32;
            let mut pcm_out = [0i16; FRAME_SAMPLES];
            let silence = vec![0u8; FRAME_BYTES];
            let tick = Duration::from_millis(20);

            while running.load(Ordering::Relaxed) {
                if !audio_enabled.load(Ordering::Acquire) {
                    player = None;
                    active_generation = u64::MAX;
                    far_active.store(false, Ordering::Relaxed);
                    thread::sleep(tick);
                    continue;
                }
                let loop_start = Instant::now();
                let generation = device_generation.load(Ordering::Acquire);
                if generation != active_generation {
                    refresh_playout_device(PlayoutDeviceRefresh {
                        player: &mut player,
                        speaker_device: &mut speaker_device,
                        devices: &devices,
                        speaker_fault_reported: &mut speaker_fault_reported,
                        active_generation: &mut active_generation,
                        non_blocking_streak: &mut non_blocking_streak,
                        last_reopen: &mut last_reopen,
                        media_events: &media_events,
                        generation,
                    });
                }

                reopen_playback_if_needed(
                    &mut player,
                    &mut speaker_device,
                    &devices,
                    &mut last_reopen,
                    &mut non_blocking_streak,
                    &media_events,
                    &mut speaker_fault_reported,
                );

                let has_frame =
                    playout_has_frame(&params, jitter_buffer.as_ref(), &group_audio, &mut pcm_out);

                let muted = speaker_off.load(Ordering::Relaxed);
                let write_ok = PlayoutWriteContext {
                    player: &mut player,
                    apm: apm.as_deref(),
                    far_active: &far_active,
                    last_far_speech: &mut last_far_speech,
                    speaker_fault_reported: &mut speaker_fault_reported,
                    media_events: &media_events,
                    last_reopen: &mut last_reopen,
                    write_block_ms: &mut write_block_ms,
                    write_count: &mut write_count,
                    max_write_ms: &mut max_write_ms,
                    non_blocking_streak: &mut non_blocking_streak,
                }
                .write_frame(&pcm_out, &silence, has_frame, muted);

                if last_far_speech.elapsed() >= Duration::from_millis(300) {
                    far_active.store(false, Ordering::Relaxed);
                }

                log_playout_diagnostics(
                    &mut last_diag,
                    &PlayoutAudioDiagnostics {
                        params: &params,
                        jitter_buffer: jitter_buffer.as_ref(),
                        group_audio: &group_audio,
                    },
                    player.as_ref(),
                    mic_volume.load(Ordering::Relaxed).min(100),
                    &mut write_block_ms,
                    &mut write_count,
                    &mut max_write_ms,
                );

                pace_playout(loop_start, write_ok, non_blocking_streak, tick);
            }
        });
}

// pa_simple_write follows the device's hardware clock. Sleep only when no
// device is available or a virtual sink returns immediately.
fn pace_playout(loop_start: Instant, write_ok: bool, non_blocking_streak: u32, tick: Duration) {
    if !write_ok || non_blocking_streak > 6 {
        let elapsed = loop_start.elapsed();
        if elapsed < tick {
            thread::sleep(tick.checked_sub(elapsed).unwrap());
        }
    }
}

fn ring_ping_interval() -> Duration {
    let value = std::env::var("ZCALL_PING_MS").ok();
    ring_ping_interval_from(value.as_deref())
}

fn ring_ping_interval_from(value: Option<&str>) -> Duration {
    let millis = value
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| (20..=60_000).contains(value))
        .unwrap_or(6_000);
    Duration::from_millis(millis)
}

fn handle_group_share_incoming(
    share_state: &Arc<Mutex<Option<GroupSharePeer>>>,
    events: &Arc<Mutex<VecDeque<GroupMediaEvent>>>,
    active: &Arc<AtomicBool>,
    packet: &[u8],
    from: SocketAddr,
) -> bool {
    let server = share_state
        .lock()
        .ok()
        .and_then(|peer| peer.as_ref().map(|peer| peer.server));
    if server != Some(from) {
        return false;
    }
    if let Some(reply) = parse_server_reply(packet) {
        media_debug(&format!(
            "group share reply cmd={} result={:?} token_present={}",
            reply.cmd,
            reply.result,
            reply.server_token.is_some_and(|token| token != 0)
        ));
        if reply.cmd == crate::protocol::zrtp::commands::END_CALL {
            // The share socket is dedicated to one SFU peer. Some servers
            // address the end reply with the local account UID instead of the
            // allocated share UID, so do not require an exact uid match here.
            if share_state
                .lock()
                .ok()
                .and_then(|peer| peer.as_ref().map(|_| ()))
                .is_some()
            {
                if let Ok(mut queue) = events.lock() {
                    queue.push_back(GroupMediaEvent::ShareFailed(
                        "group share peer ended by the SFU".into(),
                    ));
                }
                active.store(false, Ordering::Release);
            }
        } else if matches!(
            reply.cmd,
            crate::protocol::zrtp::commands::INIT_CALL_CALLER
                | crate::protocol::zrtp::commands::INIT_CALL_CALLEE
        ) {
            if let Ok(mut guard) = share_state.lock() {
                if let Some(peer) = guard.as_mut() {
                    if peer.token != 0 {
                        return true;
                    }
                    // The dedicated share socket only ever sends this one
                    // InitZRTP. Live SFUs address the reply with the local
                    // account UID (or zero), not the allocated shareScreenId;
                    // requiring equality here left token=0 forever and dropped
                    // every screen keyframe.
                    if peer.uid != reply.uid {
                        media_debug(&format!(
                            "group share InitZRTP reply uid={} share_uid={}",
                            reply.uid, peer.uid
                        ));
                    }
                    if reply.result == Some(0) && reply.server_token.is_some_and(|token| token != 0)
                    {
                        peer.token = reply.server_token.unwrap_or(0);
                        peer.started_at = Some(Instant::now());
                        peer.last_ping =
                            Instant::now().checked_sub(Duration::from_secs(6)).unwrap();
                        if let Ok(mut queue) = events.lock() {
                            queue.push_back(GroupMediaEvent::ShareReady);
                        }
                    } else {
                        if let Ok(mut queue) = events.lock() {
                            queue.push_back(GroupMediaEvent::ShareFailed(format!(
                                "share InitZRTP refused: {:?}",
                                reply.result
                            )));
                        }
                        peer.active.store(false, Ordering::Release);
                    }
                }
            }
        }
    } else if packet.first() == Some(&msg_types::VIDEO_FEC) && packet.len() > 5 {
        let target_uid = share_state
            .lock()
            .ok()
            .and_then(|peer| peer.as_ref().map(|peer| peer.uid));
        if target_uid.is_some_and(|uid| rtcp_requests_keyframe(&packet[5..], uid)) {
            if let Ok(mut queue) = events.lock() {
                queue.push_back(GroupMediaEvent::ShareKeyframeRequested);
            }
        }
    }
    true
}

fn collect_group_share_outbound(
    share_state: &Arc<Mutex<Option<GroupSharePeer>>>,
    events: &Arc<Mutex<VecDeque<GroupMediaEvent>>>,
    init_packet: &[u8],
    init_tries: &mut u8,
    last_init: &mut Instant,
) -> Vec<(Vec<u8>, SocketAddr)> {
    let mut outbound = Vec::new();
    if let Ok(mut guard) = share_state.lock() {
        if let Some(peer) = guard.as_mut() {
            if peer.token == 0 && last_init.elapsed() >= Duration::from_secs(1) {
                if *init_tries >= 3 {
                    if let Ok(mut queue) = events.lock() {
                        queue.push_back(GroupMediaEvent::ShareFailed(
                            "group share peer received no InitZRTP response".into(),
                        ));
                    }
                    peer.active.store(false, Ordering::Release);
                } else {
                    *init_tries += 1;
                    *last_init = Instant::now();
                    outbound.push((init_packet.to_vec(), peer.server));
                }
            } else if peer.token != 0 && peer.last_ping.elapsed() >= Duration::from_secs(6) {
                let ping = build_share_zavi_ping_packet(
                    peer.uid,
                    peer.token,
                    peer.control_seq,
                    &peer.sess_id,
                );
                peer.control_seq = peer.control_seq.wrapping_add(1);
                outbound.push((ping, peer.server));
                if peer.width > 0 && peer.height > 0 {
                    let layer = GroupVideoLayer {
                        id: 0,
                        bitrate_kbps: peer.max_shr_screen_br,
                        width: peer.width,
                        height: peer.height,
                    };
                    let config = build_group_video_quality_config(
                        peer.uid,
                        peer.token,
                        peer.control_seq,
                        &[layer],
                    );
                    peer.control_seq = peer.control_seq.wrapping_add(1);
                    outbound.push((config, peer.server));
                }
                peer.last_ping = Instant::now();
            }
            for _ in 0..8 {
                let Some(packet) = peer.queue.pop_front() else {
                    break;
                };
                outbound.push((packet, peer.server));
            }
        }
    }
    outbound
}

fn group_share_worker(
    socket: &Arc<UdpSocket>,
    share_state: &Arc<Mutex<Option<GroupSharePeer>>>,
    events: &Arc<Mutex<VecDeque<GroupMediaEvent>>>,
    running: &Arc<AtomicBool>,
    active: &Arc<AtomicBool>,
    init_packet: &[u8],
) {
    let mut init_tries = 1u8;
    let mut last_init = Instant::now();
    let mut buf = [0u8; 4096];
    while running.load(Ordering::Acquire) && active.load(Ordering::Acquire) {
        match recv_from_normalized(socket, &mut buf) {
            Ok((len, from)) if len > 0 => {
                if !handle_group_share_incoming(share_state, events, active, &buf[..len], from) {
                    continue;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => {
                if let Ok(mut queue) = events.lock() {
                    queue.push_back(GroupMediaEvent::ShareFailed(format!(
                        "group share socket receive failed: {error}"
                    )));
                }
                break;
            }
            _ => {}
        }
        for (packet, server) in collect_group_share_outbound(
            share_state,
            events,
            init_packet,
            &mut init_tries,
            &mut last_init,
        ) {
            send_udp_logged(socket, &packet, server, "media datagram");
        }
        thread::sleep(Duration::from_millis(1));
    }
}

fn rtcp_requests_keyframe(packet: &[u8], target_uid: u32) -> bool {
    let mut offset = 0usize;
    while offset + 12 <= packet.len() {
        if packet[offset] >> 6 != 2 {
            return false;
        }
        let length =
            (u16::from_be_bytes([packet[offset + 2], packet[offset + 3]]) as usize + 1) * 4;
        if length < 12 || offset + length > packet.len() {
            return false;
        }
        let format = packet[offset] & 0x1f;
        if packet[offset + 1] == 206 && format == 1 {
            let uid =
                u32::from_be_bytes(packet[offset + 8..offset + 12].try_into().unwrap_or([0; 4]));
            if uid == target_uid {
                return true;
            }
        } else if packet[offset + 1] == 206 && format == 4 && length >= 16 {
            let uid = u32::from_be_bytes(
                packet[offset + 12..offset + 16]
                    .try_into()
                    .unwrap_or([0; 4]),
            );
            if uid == target_uid {
                return true;
            }
        }
        offset += length;
    }
    false
}

fn group_event_from_reply(
    reply: &crate::protocol::zrtp::ServerReply,
    local_uid: u32,
) -> Option<GroupMediaEvent> {
    use crate::protocol::zrtp::commands;

    match reply.cmd {
        commands::ROOM_UPDATED if reply.uid == local_uid => {
            let mut members = parse_room_updated(&reply.payload)?;
            members.retain(|uid| *uid != 0 && *uid != local_uid);
            Some(GroupMediaEvent::Roster(members))
        }
        commands::END_CALL if reply.uid == local_uid && matches!(reply.sub_cmd, 1 | 2) => {
            Some(GroupMediaEvent::PeerEnd(reply.sub_cmd))
        }
        commands::END_CALL if reply.uid != 0 && reply.uid != local_uid => {
            Some(GroupMediaEvent::MemberLeft(reply.uid, reply.sub_cmd))
        }
        _ => None,
    }
}

/// Authenticated RFC 3711 rollover tracking with recovery for a peer that
/// restarts its RTP sequence/ROC after a network handover.
#[derive(Debug, Clone, Default)]
struct RocTracker {
    last: Option<u16>,
    roc: u32,
}

impl RocTracker {
    const fn guess(&self, seq: u16) -> u32 {
        let Some(last) = self.last else {
            return self.roc;
        };
        if seq < last && last.wrapping_sub(seq) > 0x8000 {
            self.roc.wrapping_add(1)
        } else if seq > last && seq.wrapping_sub(last) > 0x8000 && self.roc > 0 {
            self.roc - 1
        } else {
            self.roc
        }
    }

    fn candidates(&self, seq: u16) -> Vec<u32> {
        let guessed = self.guess(seq);
        let mut values = vec![guessed, 0, guessed.wrapping_add(1)];
        if guessed > 0 {
            values.push(guessed - 1);
        }
        let mut seen = HashSet::new();
        values.retain(|value| seen.insert(*value));
        values
    }

    /// Update only on forward movement or a large backwards jump. Call this
    /// only after SRTP authentication succeeds.
    fn update(&mut self, seq: u16, roc: u32) {
        let Some(last) = self.last else {
            self.last = Some(seq);
            self.roc = roc;
            return;
        };
        let previous = (u64::from(self.roc) << 16) | u64::from(last);
        let next = (u64::from(roc) << 16) | u64::from(seq);
        if next > previous || previous - next > 100 {
            self.last = Some(seq);
            self.roc = roc;
        }
    }
}

// Diagnostic-only compatibility probe. It never accepts/decrypts a packet;
// it reports whether the live tag matches common RTP header/tag/ROC layouts.
fn probe_srtp_auth_layout(rtp: &[u8], keys: &SrtpKeys) -> String {
    if rtp.len() < 16 {
        return "packet-too-short".into();
    }
    let Some(header_len) = parse_rtp_header_len(rtp) else {
        return "invalid-rtp-header".into();
    };
    // Diagnostic-only probe for the SFU's `srtpNoSeq` mode. Try the standard
    // SRTP authenticated region first, then explicitly test whether the peer
    // excludes RTP sequence bytes, zeroes them, or omits ROC. A match here is
    // reported only; it is never accepted as media until a matching strict
    // unprotect path and a regression test are added.
    let header = &rtp[..header_len];
    let mut header_without_seq = Vec::with_capacity(header_len.saturating_sub(2));
    header_without_seq.extend_from_slice(&header[..2]);
    header_without_seq.extend_from_slice(&header[4..]);
    let mut header_zero_seq = header.to_vec();
    header_zero_seq[2..4].fill(0);

    for tag_len in (4usize..=20).rev() {
        if rtp.len() < header_len + tag_len {
            continue;
        }
        let tag_start = rtp.len() - tag_len;
        let tag = &rtp[tag_start..];
        for mki_len in 0..=16 {
            if tag_start < header_len + mki_len {
                continue;
            }
            let body_end = tag_start - mki_len;
            let body = &rtp[header_len..body_end];
            for roc in [Some(0u32), Some(1), Some(2), Some(3), None] {
                let roc_big_endian = roc.map(u32::to_be_bytes);
                let roc_little_endian = roc.map(u32::to_le_bytes);
                let check = |mode: &str, digest: [u8; 20]| -> Option<String> {
                    (digest[..tag_len] == *tag).then(|| {
                        format!(
                            "match:mode={mode}:roc={}:header={header_len}:mki={mki_len}:tag={tag_len}",
                            roc.map_or_else(|| "none".into(), |value| value.to_string())
                        )
                    })
                };
                if let Some(roc_bytes) = roc_big_endian.as_ref() {
                    if let Some(result) = check(
                        "standard-be",
                        hmac_sha1(&keys.auth, &[header, body, roc_bytes]),
                    ) {
                        return result;
                    }
                    if let Some(result) = check(
                        "without-rtp-seq-be",
                        hmac_sha1(&keys.auth, &[&header_without_seq, body, roc_bytes]),
                    ) {
                        return result;
                    }
                    if let Some(result) = check(
                        "zero-rtp-seq-be",
                        hmac_sha1(&keys.auth, &[&header_zero_seq, body, roc_bytes]),
                    ) {
                        return result;
                    }
                    if let Some(result) = check(
                        "body-plus-roc-be",
                        hmac_sha1(&keys.auth, &[body, roc_bytes]),
                    ) {
                        return result;
                    }
                }
                if let Some(roc_bytes) = roc_little_endian.as_ref() {
                    if let Some(result) = check(
                        "standard-le",
                        hmac_sha1(&keys.auth, &[header, body, roc_bytes]),
                    ) {
                        return result;
                    }
                }
                if roc.is_none() {
                    if let Some(result) =
                        check("without-roc", hmac_sha1(&keys.auth, &[header, body]))
                    {
                        return result;
                    }
                    if let Some(result) = check(
                        "without-rtp-seq-and-roc",
                        hmac_sha1(&keys.auth, &[&header_without_seq, body]),
                    ) {
                        return result;
                    }
                    if let Some(result) = check(
                        "zero-rtp-seq-and-roc",
                        hmac_sha1(&keys.auth, &[&header_zero_seq, body]),
                    ) {
                        return result;
                    }
                    if let Some(result) = check("body-only", hmac_sha1(&keys.auth, &[body])) {
                        return result;
                    }
                }
            }
        }
    }
    format!("no-known-auth-layout:parsed_header={header_len}")
}

fn srtp_config_session_keys(config: &Value) -> Option<SrtpKeys> {
    let key = config
        .get("srtpKey")
        .and_then(Value::as_str)
        .filter(|key| key.len() >= 30)?;
    let master = master_from_sess_id(key.as_bytes()).ok()?;
    session_keys(&master).ok()
}

fn hex_session_keys(sess_id: &[u8]) -> Option<SrtpKeys> {
    let text = std::str::from_utf8(sess_id).ok()?;
    if text.len() < 60
        || !text.len().is_multiple_of(2)
        || !text.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    let bytes = hex::decode(text).ok()?;
    let master = master_from_sess_id(&bytes).ok()?;
    session_keys(&master).ok()
}

/// Newer `ZaloCall` builds can hand the media key to the helper in
/// `zrtcConfig.srtpKey`; when present it is the key the peer encrypts with, so
/// use it for transmit too and keep the session-derived key as a receive
/// fallback. Otherwise the session id stays primary and a hex-encoded master
/// is the fallback.
fn one_to_one_keys(
    session: SrtpKeys,
    sess_id: &[u8],
    config: &Value,
) -> (SrtpKeys, Option<SrtpKeys>) {
    if let Some(configured) = srtp_config_session_keys(config) {
        (configured, Some(session))
    } else {
        (session, hex_session_keys(sess_id))
    }
}

#[cfg(test)]
fn unprotect_with_roc_recovery(
    rtp: &[u8],
    keys: &SrtpKeys,
    tracker: &mut RocTracker,
) -> Option<(crate::crypto::srtp::UnprotectedRtp, u32)> {
    if rtp.len() < 4 {
        return None;
    }
    let seq = u16::from_be_bytes([rtp[2], rtp[3]]);
    for roc in tracker.candidates(seq) {
        if let Some(clear) = crate::crypto::srtp::unprotect_rtp(rtp, keys, roc) {
            tracker.update(seq, roc);
            return Some((clear, roc));
        }
    }
    None
}

const fn group_camera_advertised(video_enabled: bool, camera_enabled: bool) -> bool {
    video_enabled && camera_enabled
}

fn looks_like_group_h264_payload(payload: &[u8]) -> bool {
    payload.starts_with(&[0, 0, 1])
        || payload.starts_with(&[0, 0, 0, 1])
        // H.264 FU-A indicator: NAL type 28 is the low five bits;
        // the NRI bits vary with the source stream (commonly 0x7c/0x5c).
        || (payload.len() >= 2
            && payload[0] & 0x1f == 28
            && payload[1] & 0x1f != 0
            && payload[1] & 0x1f <= 23)
}

fn unprotect_group_with_candidates(
    rtp: &[u8],
    primary: Option<&SrtpKeys>,
    fallback: Option<&SrtpKeys>,
    rocs: &[u32],
    profile: Option<(usize, usize)>,
    no_seq: bool,
) -> Option<(crate::crypto::srtp::UnprotectedRtp, u32, bool, usize, usize)> {
    const TAG_LENGTHS: [usize; 6] = [10, 8, 12, 4, 16, 20];
    if no_seq {
        let (candidate, is_fallback) = if let Some(primary) = primary {
            (primary, false)
        } else {
            (fallback?, true)
        };
        let clear = unprotect_rtp_no_seq(rtp, candidate)?;
        return Some((clear, 0, is_fallback, 0, 0));
    }
    // Keep the standard HMAC-SHA1-80/no-MKI profile first. RFC 3711 makes
    // both MKI and authentication-tag lengths configurable, so discover the
    // negotiated profile on the first authenticated group packet rather
    // than assuming a short hard-coded list. The caller caches the returned
    // profile for all subsequent audio/video packets in this session.
    for (candidate, is_fallback) in [(primary, false), (fallback, true)] {
        let Some(candidate) = candidate else {
            continue;
        };
        for roc in rocs.iter().copied() {
            if let Some((mki_len, tag_len)) = profile {
                if let Some(clear) =
                    unprotect_rtp_with_profile(rtp, candidate, roc, mki_len, tag_len)
                {
                    return Some((clear, roc, is_fallback, mki_len, tag_len));
                }
                continue;
            }
            for tag_len in TAG_LENGTHS {
                for mki_len in 0..=16 {
                    if let Some(clear) =
                        unprotect_rtp_with_profile(rtp, candidate, roc, mki_len, tag_len)
                    {
                        return Some((clear, roc, is_fallback, mki_len, tag_len));
                    }
                }
            }
        }
    }
    None
}

struct AudioDeduplicator {
    seen: HashSet<(u32, u32)>,
    order: VecDeque<(u32, u32)>,
    capacity: usize,
}

impl AudioDeduplicator {
    fn new(capacity: usize) -> Self {
        Self {
            seen: HashSet::new(),
            order: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    /// Return true for the first authenticated copy of this SSRC/extended seq.
    fn accept(&mut self, ssrc: u32, extended_seq: u32) -> bool {
        let key = (ssrc, extended_seq);
        if !self.seen.insert(key) {
            return false;
        }
        self.order.push_back(key);
        while self.order.len() > self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.seen.remove(&oldest);
            }
        }
        true
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.seen.len()
    }
}

fn stop_p2p_path(
    socket: &UdpSocket,
    selected_server: Option<(SocketAddr, u32)>,
    p2p_path: &Mutex<Option<SocketAddr>>,
    p2p_enabled: &AtomicBool,
    params: &MediaSessionParams,
    notify_peer: bool,
) -> bool {
    p2p_enabled.store(false, Ordering::Release);
    let old_path = p2p_path.lock().ok().and_then(|mut path| path.take());
    if let Some(peer) = old_path {
        crate::zcall_log!(
            "[zcall-media] P2P path -> relay (peer={peer}, notify_peer={notify_peer}, call={})",
            params.call_id
        );
    }
    if notify_peer {
        for seq in 0..3u32 {
            if let Some(peer) = old_path {
                let signal = p2p::signal(params.role == MediaRole::Callee, params.call_id, 2, seq);
                send_udp_logged(socket, &signal, peer, "media datagram");
            }
            if let Some((server, token)) = selected_server {
                let request = build_req_forward_packet(params.uid, token, seq, 2, &[]);
                send_udp_logged(socket, &request, server, "media datagram");
            }
        }
    }
    old_path.is_some()
}

fn send_change_address(
    socket: &UdpSocket,
    selected_server: Option<(SocketAddr, u32)>,
    params: &MediaSessionParams,
    sequence: u32,
) {
    let Some((server, token)) = selected_server else {
        return;
    };
    let change = build_change_address_packet(params.uid, token, sequence, &params.sess_id);
    send_udp_logged(socket, &change, server, "media datagram");

    let ping = build_ping_packet(params.uid, token, sequence, &params.sess_id);
    send_udp_logged(socket, &ping, server, "media datagram");

    if params.kind != MediaKind::Group {
        let request = build_req_forward_packet(params.uid, token, 0, 8, &[4, 0, 0, 0, 0, 0, 0, 0]);
        send_udp_logged(socket, &request, server, "media datagram");
    }
}

/// A dual-stack UDP socket lets one media session reach IPv4 and IPv6 relays.
/// Kernels without IPv6 fall back to IPv4-only.
/// Send one UDP datagram and keep the outcome visible in the call log.
/// Datagram loss is normal on a congested link, so failures are `debug` and
/// successful sends are `trace`; the caller still decides whether to retry.
fn send_udp_logged(socket: &UdpSocket, packet: &[u8], target: SocketAddr, what: &str) -> bool {
    let kind = match packet.first().copied() {
        Some(crate::protocol::zrtp::msg_types::CONTROL) => "control",
        Some(crate::protocol::zrtp::msg_types::SERVER_REPLY) => "server-reply",
        Some(crate::protocol::zrtp::msg_types::AUDIO_RTP) => "audio-rtp-up",
        Some(crate::protocol::zrtp::msg_types::AUDIO_RTP_DOWN) => "audio-rtp-down",
        Some(crate::protocol::zrtp::msg_types::AUDIO_FEC) => "audio-rtcp",
        Some(crate::protocol::zrtp::msg_types::VIDEO_RTP) => "video-rtp-up",
        Some(crate::protocol::zrtp::msg_types::VIDEO_DOWN) => "video-rtp-down",
        Some(crate::protocol::zrtp::msg_types::VIDEO_FEC) => "video-rtcp",
        Some(crate::protocol::zrtp::msg_types::P2P_EXT) => "p2p",
        Some(_) => "unknown",
        None => "empty",
    };
    match socket.send_to(packet, target) {
        Ok(bytes) => {
            crate::zcall_trace!("[zcall-media] sent {what} type={kind}: {bytes} bytes to {target}");
            true
        }
        Err(error) => {
            crate::zcall_debug!(
                "[zcall-media] {what} type={kind} send to {target} failed: {error}"
            );
            false
        }
    }
}

fn bind_media_udp() -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let dual = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP)).and_then(|socket| {
        socket.set_only_v6(false)?;
        socket.bind(&SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)).into())?;
        Ok(UdpSocket::from(socket))
    });
    dual.or_else(|_| UdpSocket::bind("0.0.0.0:0"))
}

fn normalize_socket_addr(addr: SocketAddr) -> SocketAddr {
    match addr {
        SocketAddr::V6(v6) => v6
            .ip()
            .to_ipv4_mapped()
            .map_or(addr, |v4| SocketAddr::from((v4, v6.port()))),
        SocketAddr::V4(_) => addr,
    }
}

fn recv_from_normalized(
    socket: &UdpSocket,
    buf: &mut [u8],
) -> std::io::Result<(usize, SocketAddr)> {
    socket
        .recv_from(buf)
        .map(|(len, from)| (len, normalize_socket_addr(from)))
}

fn local_ipv4_addresses() -> Vec<std::net::Ipv4Addr> {
    let Ok(addresses) = nix::ifaddrs::getifaddrs() else {
        return Vec::new();
    };

    addresses
        .filter_map(|interface| {
            interface
                .address
                .as_ref()
                .and_then(|address| address.as_sockaddr_in())
                .map(nix::sys::socket::SockaddrIn::ip)
        })
        .filter(|address| !address.is_loopback() && !address.is_unspecified())
        .collect()
}

fn local_ip_signature() -> String {
    let mut addresses = local_ipv4_addresses()
        .into_iter()
        .map(|address| address.to_string())
        .chain(
            local_ipv6_addresses()
                .into_iter()
                .map(|address| address.to_string()),
        )
        .collect::<Vec<_>>();
    addresses.sort();
    addresses.dedup();
    addresses.join(",")
}

/// Global/ULA IPv6 addresses usable as P2P candidates. Link-local addresses
/// need a scope id and are not advertised without one.
/// Whether the host has a usable non-loopback IPv4 interface. Used to pick a
/// relay family when the server advertises both.
#[must_use]
pub fn local_ipv4_available() -> bool {
    !local_ipv4_addresses().is_empty()
}

fn local_ipv6_addresses() -> Vec<Ipv6Addr> {
    let Ok(addresses) = nix::ifaddrs::getifaddrs() else {
        return Vec::new();
    };
    addresses
        .filter_map(|interface| {
            interface
                .address
                .as_ref()
                .and_then(|address| address.as_sockaddr_in6())
                .map(nix::sys::socket::SockaddrIn6::ip)
        })
        .filter(|address| {
            !address.is_loopback() && !address.is_unspecified() && !address.is_unicast_link_local()
        })
        .collect()
}

fn read_plain_rtp_payload(rtp: &[u8]) -> Option<(u16, u32, Vec<u8>)> {
    if rtp.len() < 12 || rtp[0] >> 6 != 2 {
        return None;
    }
    let header_len = parse_rtp_header_len(rtp)?;
    let mut end = rtp.len();
    if rtp[0] & 0x20 != 0 {
        let padding = *rtp.last()? as usize;
        if padding == 0 || padding > end.saturating_sub(header_len) {
            return None;
        }
        end -= padding;
    }
    if end <= header_len {
        return None;
    }
    Some((
        u16::from_be_bytes([rtp[2], rtp[3]]),
        u32::from_be_bytes([rtp[8], rtp[9], rtp[10], rtp[11]]),
        rtp[header_len..end].to_vec(),
    ))
}

fn accepts_relay_source(selected: Option<SocketAddr>, from: SocketAddr, is_group: bool) -> bool {
    // The legacy group receiver accepted SFU media/control datagrams without
    // pinning them to the InitZRTP source endpoint. Relays may use another
    // port or host for downlink; SRTP authenticates encrypted media. Preserve
    // strict endpoint pinning for one-to-one calls.
    selected == Some(from) || is_group
}

fn media_debug_reset() {
    crate::zcall_debug!("[zcall-media] media debug session start");
}

fn media_debug(message: &str) {
    // Media diagnostics live in the same native log as the rest of the engine.
    crate::zcall_debug!("[zcall-media] {message}");
}

fn next_group_control_sequence(sequence: &AtomicU32) -> u32 {
    sequence.fetch_add(1, Ordering::Relaxed)
}

const fn media_receive_timed_out(last_rx_ms: u64, now_ms: u64) -> bool {
    last_rx_ms > 0 && now_ms.saturating_sub(last_rx_ms) >= MEDIA_TIMEOUT_MS
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or_default(|duration| duration.as_millis() as u64)
}

pub struct CandidateServer {
    pub addr: SocketAddr,
    pub token: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroupMediaEvent {
    Roster(Vec<u32>),
    MemberLeft(u32, u8),
    PeerEnd(u8),
    ShareReady,
    ShareKeyframeRequested,
    ShareFailed(String),
    LocalCameraRequested,
    LocalShareRequested,
    MemberAudio(u32),
    MemberVideo(u32),
    MemberSpeaking(u32, bool),
    AudioFault(String),
    AudioRecovered(String),
    NetworkStatus(&'static str),
    EarlyAudio(&'static str),
}

/// Turn an SFU-relayed cmd 32/subCmd 0x0d request into events for the layers
/// this member publishes. `0xff` means "drop this layer" and never asks for a
/// keyframe.
fn local_layer_request_events(
    packet: &[u8],
    local_uid: Option<u32>,
    share_uid: Option<u32>,
) -> Vec<GroupMediaEvent> {
    let Some((_sender, entries)) = parse_group_video_quality_request(packet) else {
        return Vec::new();
    };
    let mut events = Vec::new();
    for entry in entries {
        if entry.quality_id == 0xff {
            continue;
        }
        if Some(entry.uid) == local_uid {
            events.push(GroupMediaEvent::LocalCameraRequested);
        } else if Some(entry.uid) == share_uid {
            events.push(GroupMediaEvent::LocalShareRequested);
        }
    }
    events
}

const SPEAK_DBOV: u8 = 50;
const SPEAK_WINDOW: usize = 10;
const SPEAK_ON_FRAMES: usize = 4;
const SPEAK_HOLD: Duration = Duration::from_millis(600);
const MEDIA_TIMEOUT_MS: u64 = 20_000;

const fn early_audio_phase(
    is_caller: bool,
    is_group: bool,
    audio_enabled: bool,
    authenticated_packets: u32,
) -> Option<&'static str> {
    if !is_caller || is_group || audio_enabled {
        return None;
    }
    match authenticated_packets {
        1 => Some("first"),
        50 => Some("connect"),
        _ => None,
    }
}

#[derive(Default)]
struct MemberSpeakingTracker {
    history: VecDeque<bool>,
    active: bool,
    last_loud: Option<Instant>,
}

impl MemberSpeakingTracker {
    fn observe(&mut self, level: u8, now: Instant) -> Option<bool> {
        let loud = level <= SPEAK_DBOV;
        self.history.push_back(loud);
        if self.history.len() > SPEAK_WINDOW {
            self.history.pop_front();
        }
        if loud {
            self.last_loud = Some(now);
        }
        let next = if self.active {
            self.last_loud
                .is_some_and(|last| now.duration_since(last) < SPEAK_HOLD)
        } else {
            self.history.iter().filter(|sample| **sample).count() >= SPEAK_ON_FRAMES
        };
        if next == self.active {
            return None;
        }
        self.active = next;
        Some(next)
    }

    fn expire(&mut self, now: Instant) -> bool {
        if self.active
            && self
                .last_loud
                .is_some_and(|last| now.duration_since(last) >= SPEAK_HOLD)
        {
            self.active = false;
            self.last_loud = None;
            self.history.clear();
            true
        } else {
            false
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaRole {
    Caller,
    Callee,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    OneToOne,
    Group,
}

fn spawn_p2p_bind_worker(
    bind_params: Option<MediaSessionParams>,
    bind_socket: Arc<UdpSocket>,
    bind_running: Arc<AtomicBool>,
    bind_path: Arc<Mutex<Option<SocketAddr>>>,
    bind_enabled: Arc<AtomicBool>,
    bind_seq: Arc<AtomicU16>,
) {
    let Some(bind_params) = bind_params.filter(|params| !params.p2p_candidates.is_empty()) else {
        return;
    };
    thread::Builder::new()
        .name("zcall-p2p-bind".into())
        .spawn(move || {
            let mut attempt_started = Instant::now();
            let mut last_send = Instant::now()
                .checked_sub(Duration::from_millis(100))
                .unwrap();
            let mut was_enabled = false;
            while bind_running.load(Ordering::Relaxed) {
                let path_is_up = bind_path.lock().is_ok_and(|path| path.is_some());
                let enabled = bind_enabled.load(Ordering::Acquire);
                if !enabled {
                    was_enabled = false;
                    thread::sleep(Duration::from_millis(100));
                    continue;
                }
                if !was_enabled {
                    // P2P_BIND_GIVE_UP_MS = 15 s. Explicit subCmd 3
                    // or a fresh start signal begins another bind window.
                    attempt_started = Instant::now();
                    last_send = Instant::now()
                        .checked_sub(Duration::from_millis(100))
                        .unwrap();
                    was_enabled = true;
                }
                if path_is_up {
                    thread::sleep(Duration::from_millis(100));
                    continue;
                }
                if attempt_started.elapsed() >= Duration::from_secs(15) {
                    thread::sleep(Duration::from_millis(100));
                    continue;
                }
                let interval = if attempt_started.elapsed() < Duration::from_secs(1) {
                    Duration::from_millis(100)
                } else {
                    Duration::from_millis(400)
                };
                if last_send.elapsed() >= interval {
                    last_send = Instant::now();
                    let sequence = bind_seq.fetch_add(1, Ordering::Relaxed);
                    for (index, candidate) in bind_params.p2p_candidates.iter().enumerate() {
                        let packet = p2p::bind(
                            bind_params.role == MediaRole::Callee,
                            bind_params.call_id,
                            sequence,
                            index as u32,
                        );
                        send_udp_logged(&bind_socket, &packet, *candidate, "media datagram");
                    }
                }
                thread::sleep(Duration::from_millis(25));
            }
        })
        .ok();
}

#[derive(Default)]
struct AudioAuthDiagnostics {
    reported: bool,
    failed_reported: bool,
}

#[derive(Default)]
struct VideoAuthDiagnostics {
    reported: bool,
    failed_reported: bool,
    frame_reported: bool,
}

#[derive(Clone, Copy)]
struct AudioRtpSource {
    from: SocketAddr,
    direct: bool,
}

#[derive(Clone, Copy)]
struct VideoRtpDeliveryContext {
    source: AudioRtpSource,
    is_group: bool,
    is_share: bool,
    payload_type: u8,
    marker: bool,
}

struct DecodedVideoRtp {
    sequence: u16,
    ssrc: u32,
    roc: u32,
    payload: Vec<u8>,
}

struct VideoRtpDecode {
    packet: Option<DecodedVideoRtp>,
    fallback_key_used: bool,
    auth_profile: (usize, usize),
}

struct AudioTransmitResources {
    tx_running: Arc<AtomicBool>,
    tx_audio_packets: Arc<AtomicU64>,
    tx_socket: Arc<UdpSocket>,
    tx_keys: Arc<Mutex<Option<SrtpKeys>>>,
    tx_params: Arc<Mutex<Option<MediaSessionParams>>>,
    tx_selected: Arc<Mutex<Option<(SocketAddr, u32)>>>,
    tx_muted: Arc<AtomicBool>,
    tx_twcc: Arc<AtomicU16>,
    tx_devices: Arc<Mutex<(Option<String>, Option<String>)>>,
    tx_device_generation: Arc<AtomicU64>,
    tx_rtcp: Arc<Mutex<Option<RtcpFeedback>>>,
    tx_p2p_path: Arc<Mutex<Option<SocketAddr>>>,
    tx_rate: Arc<Mutex<Option<SendRateController>>>,
    tx_last_video: Arc<AtomicU64>,
    tx_pending_profile: Arc<Mutex<Option<VideoProfile>>>,
    tx_apm: Option<Arc<Apm>>,
    tx_far_active: Arc<AtomicBool>,
    tx_mic_volume: Arc<AtomicU8>,
    tx_mic_volume_dirty: Arc<AtomicBool>,
    tx_mic_manual: Arc<AtomicBool>,
    tx_agc_enabled: bool,
    tx_opus: crate::audio::codec::OpusOptions,
    tx_pending_mic_volume: Arc<Mutex<Option<u8>>>,
    tx_mic_level: Arc<AtomicU8>,
    tx_mic_level_dirty: Arc<AtomicBool>,
    tx_audio_enabled: Arc<AtomicBool>,
    tx_media_events: Arc<Mutex<VecDeque<GroupMediaEvent>>>,
    last_ping: Arc<Mutex<Instant>>,
    tx_group_plan: Arc<Mutex<Option<GroupVideoPlan>>>,
    tx_group_wanted: Arc<Mutex<HashMap<u32, u8>>>,
    tx_group_control_seq: Arc<AtomicU32>,
}

#[derive(Default)]
struct FaultReports {
    send_failed: bool,
    encoder_failed: bool,
}

struct AudioTransmitWorker {
    resources: AudioTransmitResources,
    recorder: Option<AudioRecorder>,
    mic_fault_reported: bool,
    clip_guard: ClipGuard,
    guard_device: Option<String>,
    leveler: MicLeveler,
    mic_gain_enabled: bool,
    last_volume_reported: u8,
    active_device_generation: u64,
    last_mic_reopen: Instant,
    last_level_at: Instant,
    encoder: Option<OpusEncoder>,
    opus_buf: Vec<u8>,
    pcm_buf: Vec<u8>,
    seq: u16,
    audio_roc: u32,
    ts: u32,
    ping_seq: u32,
    last_twcc: Instant,
    last_report: Instant,
    last_tx_summary: Instant,
    fault_reports: FaultReports,
    audio_packets: u32,
    audio_octets: u32,
}

impl AudioTransmitWorker {
    fn new(resources: AudioTransmitResources) -> Self {
        let initial_microphone = resources
            .tx_devices
            .lock()
            .map_or(None, |devices| devices.0.clone());
        let mut clip_guard =
            ClipGuard::new(initial_microphone.clone(), resources.tx_mic_volume.clone())
                .with_controls(
                    Some(resources.tx_far_active.clone()),
                    resources.tx_mic_manual.clone(),
                );
        clip_guard.initialize_device();
        let leveler = MicLeveler::new(Some(resources.tx_far_active.clone()));
        let mic_gain_enabled =
            std::env::var("ZCALL_MIC_GAIN").map_or(resources.tx_agc_enabled, |value| value != "0");
        let last_volume_reported = resources.tx_mic_volume.load(Ordering::Relaxed);
        let encoder =
            match OpusEncoder::with_options(SAMPLE_RATE.cast_signed(), 1, resources.tx_opus) {
                Ok(encoder) => Some(encoder),
                Err(err) => {
                    crate::zcall_log!("[zcall-media] Opus encoder unavailable: {err}");
                    None
                }
            };
        Self {
            resources,
            recorder: None,
            mic_fault_reported: false,
            clip_guard,
            guard_device: initial_microphone,
            leveler,
            mic_gain_enabled,
            last_volume_reported,
            active_device_generation: u64::MAX,
            last_mic_reopen: Instant::now().checked_sub(Duration::from_secs(1)).unwrap(),
            last_level_at: Instant::now()
                .checked_sub(Duration::from_millis(100))
                .unwrap(),
            encoder,
            opus_buf: vec![0u8; 1024],
            pcm_buf: vec![0u8; FRAME_BYTES],
            seq: 0,
            audio_roc: 0,
            ts: 0,
            ping_seq: 0,
            last_twcc: Instant::now(),
            last_report: Instant::now(),
            last_tx_summary: Instant::now(),
            fault_reports: FaultReports::default(),
            audio_packets: 0,
            audio_octets: 0,
        }
    }

    fn run(mut self) {
        crate::zcall_log!(
            "[zcall-media] audio transmit worker started: recorder={}, encoder={}, muted={}, mic_volume={}%, mic={:?}",
            self.recorder.is_some(),
            self.encoder.is_some(),
            self.resources.tx_muted.load(Ordering::Relaxed),
            self.resources.tx_mic_volume.load(Ordering::Relaxed),
            self.guard_device
        );
        let mut last_packets = self.resources.tx_audio_packets.load(Ordering::Relaxed);
        while self.resources.tx_running.load(Ordering::Relaxed) {
            self.apply_pending_mic_volume();

            self.refresh_microphone();

            if let Some((pcm_s16, level)) = self.capture_pcm_frame() {
                self.encode_and_send_audio(&pcm_s16, level);
            }

            // Zalo's send-side bandwidth estimator depends on regular
            // transport-wide feedback. Audio RTCP carries TWCC + SR + SDES;
            // video RTCP carries RR + SDES when we have received video.
            self.send_twcc_feedback();
            self.send_periodic_rtcp_reports();

            // Send 6-second keepalive ping
            self.send_keepalive();

            if self.last_tx_summary.elapsed() >= Duration::from_secs(5) {
                let packets = self.resources.tx_audio_packets.load(Ordering::Relaxed);
                let delta = packets.saturating_sub(last_packets);
                last_packets = packets;
                crate::zcall_log!(
                    "[zcall-media] audio tx: +{delta} packets in 5s (total={packets}), octets={}, mic_level={}, mic_volume={}%, muted={}, recorder={}, device={:?}",
                    self.audio_octets,
                    self.resources.tx_mic_level.load(Ordering::Relaxed),
                    self.resources.tx_mic_volume.load(Ordering::Relaxed),
                    self.resources.tx_muted.load(Ordering::Relaxed),
                    self.recorder.is_some(),
                    self.guard_device
                );
                self.last_tx_summary = Instant::now();
            }
        }
        crate::zcall_log!(
            "[zcall-media] audio transmit worker exited: packets={}, octets={}",
            self.resources.tx_audio_packets.load(Ordering::Relaxed),
            self.audio_octets
        );
    }

    fn apply_pending_mic_volume(&mut self) {
        if let Ok(mut pending) = self.resources.tx_pending_mic_volume.lock() {
            if let Some(percent) = pending.take() {
                if percent > 0 {
                    let _ = set_source_mute(self.guard_device.as_deref(), false);
                    pulse_normalize_own_stream();
                }
                self.clip_guard.mark_manual_write();
                if set_source_volume(self.guard_device.as_deref(), percent).is_ok() {
                    let actual = get_source_volume(self.guard_device.as_deref())
                        .map_or(percent, |value| value.min(100));
                    self.resources
                        .tx_mic_volume
                        .store(actual, Ordering::Relaxed);
                    crate::zcall_log!("[zcall-media] mic volume: {actual}%");
                } else {
                    self.resources
                        .tx_mic_volume
                        .store(percent, Ordering::Relaxed);
                    crate::zcall_log!("[zcall-media] warning: failed to apply manual mic volume");
                }
                self.last_volume_reported = self.resources.tx_mic_volume.load(Ordering::Relaxed);
                self.resources
                    .tx_mic_volume_dirty
                    .store(true, Ordering::Release);
            }
        }
    }

    fn report_mic_recovered(&mut self) {
        if self.mic_fault_reported {
            if let Ok(mut events) = self.resources.tx_media_events.lock() {
                events.push_back(GroupMediaEvent::AudioRecovered("mic".into()));
            }
            self.mic_fault_reported = false;
            crate::zcall_log!("[zcall-media] microphone capture recovered");
        }
    }

    fn refresh_microphone(&mut self) {
        let device_generation = self.resources.tx_device_generation.load(Ordering::Acquire);
        if device_generation != self.active_device_generation {
            self.switch_microphone(device_generation);
        }
        self.reopen_microphone_if_lost();
        self.reopen_microphone_after_os_volume_sync();
    }

    fn switch_microphone(&mut self, device_generation: u64) {
        let mut microphone = self
            .resources
            .tx_devices
            .lock()
            .map_or(None, |devices| devices.0.clone());
        let audio_enabled = self.resources.tx_audio_enabled.load(Ordering::Acquire);
        let try_open = |selected: Option<&str>| {
            if audio_enabled {
                AudioRecorder::new(selected).map(Some)
            } else if pulse_get_source_info(selected).is_some() {
                Ok(None)
            } else {
                Err("selected microphone source could not be resolved".to_owned())
            }
        };
        let mut switch_result = try_open(microphone.as_deref());
        if switch_result.is_err() && microphone.is_some() {
            // The selected microphone was unplugged. Follow the system
            // default for this call instead of retrying a dead device.
            crate::zcall_log!(
                "[zcall-media] selected microphone unavailable; falling back to the default"
            );
            microphone = None;
            switch_result = try_open(None);
            if switch_result.is_ok() {
                if let Ok(mut devices) = self.resources.tx_devices.lock() {
                    devices.0 = None;
                }
            }
        }

        match switch_result {
            Ok(new_recorder) => {
                self.accept_microphone_switch(new_recorder, microphone, audio_enabled);
            }
            Err(error) => {
                crate::zcall_log!(
                    "[zcall-media] microphone switch rejected; keeping previous device: {error}"
                );
                // Roll back an explicit request; a failed default has
                // nothing to roll back to.
                if microphone.is_some() {
                    if let Ok(mut devices) = self.resources.tx_devices.lock() {
                        devices.0.clone_from(&self.guard_device);
                    }
                }
                self.report_mic_fault();
            }
        }
        self.active_device_generation = device_generation;
        self.last_mic_reopen = Instant::now();
    }

    fn accept_microphone_switch(
        &mut self,
        new_recorder: Option<AudioRecorder>,
        microphone: Option<String>,
        audio_enabled: bool,
    ) {
        self.recorder = new_recorder;
        if let Some(recorder) = self.recorder.as_ref() {
            crate::zcall_log!(
                "[zcall-media] microphone active: device={microphone:?}, backend={}",
                recorder.backend_name()
            );
        }
        if audio_enabled {
            // The capture stream must exist before normalizing its
            // source-output volume/mute state in PulseAudio/PipeWire.
            pulse_normalize_own_stream();
        }
        if microphone != self.guard_device {
            self.clip_guard.set_device(microphone.clone());
            self.clip_guard.initialize_device();
            self.guard_device = microphone;
            self.resources.tx_mic_manual.store(false, Ordering::Release);
            self.leveler = MicLeveler::new(Some(self.resources.tx_far_active.clone()));
            self.last_volume_reported = self.resources.tx_mic_volume.load(Ordering::Relaxed);
            self.resources
                .tx_mic_volume_dirty
                .store(true, Ordering::Release);
        }
        if audio_enabled {
            self.report_mic_recovered();
        } else {
            self.mic_fault_reported = false;
        }
    }

    fn report_mic_fault(&mut self) {
        if self.mic_fault_reported {
            return;
        }
        if let Ok(mut events) = self.resources.tx_media_events.lock() {
            events.push_back(GroupMediaEvent::AudioFault("mic".into()));
        }
        self.mic_fault_reported = true;
    }

    fn reopen_microphone_if_lost(&mut self) {
        if self.recorder.is_some()
            || !self.resources.tx_audio_enabled.load(Ordering::Acquire)
            || self.last_mic_reopen.elapsed() < Duration::from_millis(500)
        {
            return;
        }
        self.last_mic_reopen = Instant::now();
        let microphone = self
            .resources
            .tx_devices
            .lock()
            .map_or(None, |devices| devices.0.clone());
        match AudioRecorder::new(microphone.as_deref()) {
            Ok(reopened) => {
                crate::zcall_log!(
                    "[zcall-media] microphone recovered: device={microphone:?}, backend={}",
                    reopened.backend_name()
                );
                self.recorder = Some(reopened);
                pulse_normalize_own_stream();
                self.report_mic_recovered();
            }
            Err(error) => {
                if microphone.is_some() {
                    crate::zcall_log!(
                        "[zcall-media] selected microphone unavailable; falling back to the default: {error}"
                    );
                    if let Ok(mut devices) = self.resources.tx_devices.lock() {
                        devices.0 = None;
                    }
                    self.resources
                        .tx_device_generation
                        .fetch_add(1, Ordering::AcqRel);
                } else {
                    self.report_mic_fault();
                    crate::zcall_log!("[zcall-media] Pulse microphone reopen failed: {error}");
                }
            }
        }
    }

    fn reopen_microphone_after_os_volume_sync(&mut self) {
        if !self.clip_guard.sync_os_volume() {
            return;
        }
        if let Ok(reopened) = AudioRecorder::new(None) {
            crate::zcall_log!(
                "[zcall-media] microphone reopened after OS volume sync: backend={}",
                reopened.backend_name()
            );
            self.recorder = Some(reopened);
            pulse_normalize_own_stream();
            self.report_mic_recovered();
            self.clip_guard.initialize_device();
            self.leveler = MicLeveler::new(Some(self.resources.tx_far_active.clone()));
            self.last_volume_reported = self.resources.tx_mic_volume.load(Ordering::Relaxed);
            self.resources
                .tx_mic_volume_dirty
                .store(true, Ordering::Release);
        }
    }

    fn send_twcc_feedback(&mut self) {
        if self.last_twcc.elapsed() >= Duration::from_millis(50) {
            self.last_twcc = Instant::now();
            crate::zcall_trace!("[zcall-media] transport-wide congestion feedback tick");
            let selected = *self.resources.tx_selected.lock().unwrap();
            if let Some((server, token)) = selected {
                let reports = self
                    .resources
                    .tx_rtcp
                    .lock()
                    .ok()
                    .and_then(|mut feedback| feedback.as_mut().map(RtcpFeedback::twcc_packets))
                    .unwrap_or_default();
                for report in reports {
                    let packet = wrap_media_packet(msg_types::AUDIO_FEC, token, &report);
                    send_udp_logged(&self.resources.tx_socket, &packet, server, "media datagram");
                    if let Some(peer) = self
                        .resources
                        .tx_p2p_path
                        .lock()
                        .ok()
                        .and_then(|path| *path)
                    {
                        if let Some(params) = self
                            .resources
                            .tx_params
                            .lock()
                            .ok()
                            .and_then(|params| params.clone())
                        {
                            let direct = p2p::wrap(
                                params.role == MediaRole::Callee,
                                params.call_id,
                                p2p::AUDIO_RTCP,
                                &report,
                            );
                            send_udp_logged(
                                &self.resources.tx_socket,
                                &direct,
                                peer,
                                "media datagram",
                            );
                        }
                    }
                }
            }
        }
    }

    fn send_periodic_rtcp_reports(&mut self) {
        if self.last_report.elapsed() >= Duration::from_secs(1) {
            self.last_report = Instant::now();
            crate::zcall_trace!("[zcall-media] periodic RTCP sender/receiver report tick");
            let selected = *self.resources.tx_selected.lock().unwrap();
            if let Some((server, token)) = selected {
                let reports = self.resources.tx_rtcp.lock().ok().and_then(|mut feedback| {
                    let feedback = feedback.as_mut()?;
                    let now = unix_now_ms();
                    let downlink_loss = feedback.downlink_audio_loss();
                    let audio =
                        feedback.audio_report(now, self.ts, self.audio_packets, self.audio_octets);
                    let video = feedback.video_report(now);
                    Some((audio, video, downlink_loss))
                });
                if let Some((audio_report, video_report, downlink_loss)) = reports {
                    let now = unix_now_ms();
                    let sending_video = now
                        .saturating_sub(self.resources.tx_last_video.load(Ordering::Relaxed))
                        < 1_500;
                    let changed = self
                        .resources
                        .tx_rate
                        .lock()
                        .ok()
                        .and_then(|mut controller| {
                            controller.as_mut().and_then(|controller| {
                                controller.tick(now, sending_video, downlink_loss)
                            })
                        });
                    if let Some(profile) = changed {
                        if let Ok(mut pending) = self.resources.tx_pending_profile.lock() {
                            *pending = Some(profile);
                        }
                    }
                    let packet = wrap_media_packet(msg_types::AUDIO_FEC, token, &audio_report);
                    send_udp_logged(&self.resources.tx_socket, &packet, server, "media datagram");
                    self.send_rtcp_to_peer(p2p::AUDIO_RTCP, &audio_report);
                    if let Some(video_report) = video_report {
                        let packet = wrap_media_packet(msg_types::VIDEO_FEC, token, &video_report);
                        send_udp_logged(
                            &self.resources.tx_socket,
                            &packet,
                            server,
                            "media datagram",
                        );
                        self.send_rtcp_to_peer(p2p::VIDEO_RTCP, &video_report);
                    }
                }
            }
        }
    }

    fn send_rtcp_to_peer(&self, kind: u8, report: &[u8]) {
        let Some(peer) = self
            .resources
            .tx_p2p_path
            .lock()
            .ok()
            .and_then(|path| *path)
        else {
            return;
        };
        let Some(params) = self
            .resources
            .tx_params
            .lock()
            .ok()
            .and_then(|params| params.clone())
        else {
            return;
        };
        let direct = p2p::wrap(
            params.role == MediaRole::Callee,
            params.call_id,
            kind,
            report,
        );
        send_udp_logged(&self.resources.tx_socket, &direct, peer, "media datagram");
    }

    fn send_keepalive(&mut self) {
        if self.resources.last_ping.lock().unwrap().elapsed() >= Duration::from_secs(6) {
            *self.resources.last_ping.lock().unwrap() = Instant::now();
            crate::zcall_trace!("[zcall-media] keepalive ping tick");
            let (server_opt, p_opt) = {
                let s = *self.resources.tx_selected.lock().unwrap();
                let p = self.resources.tx_params.lock().unwrap().as_ref().map(|p| {
                    (
                        p.uid,
                        p.sess_id.clone(),
                        p.kind == MediaKind::Group,
                        p.video_enabled,
                    )
                });
                (s, p)
            };
            if let (Some((server, token)), Some((uid, sess_id, is_group, video_on))) =
                (server_opt, p_opt)
            {
                let ping_pkt = if is_group {
                    let group_camera_enabled =
                        !std::env::var("ZCALL_GROUP_CAMERA").is_ok_and(|value| value == "0");
                    // The camera state is independent of SRTP mode. The
                    // encrypted group path still sends camera RTP; gating
                    // this bit on `group_plain` made the SFU advertise us
                    // as camera-off while packets were being transmitted.
                    let ping_video_on = group_camera_advertised(video_on, group_camera_enabled);
                    let group_seq =
                        next_group_control_sequence(&self.resources.tx_group_control_seq);
                    media_debug(&format!(
                        "periodic-zavi-ping seq={group_seq} video_on={ping_video_on}"
                    ));
                    build_zavi_ping_packet(uid, token, group_seq, &sess_id, ping_video_on)
                } else {
                    self.ping_seq = self.ping_seq.wrapping_add(1);
                    build_ping_packet(uid, token, self.ping_seq, &sess_id)
                };
                send_udp_logged(
                    &self.resources.tx_socket,
                    &ping_pkt,
                    server,
                    "media datagram",
                );

                if is_group {
                    let plan = self
                        .resources
                        .tx_group_plan
                        .lock()
                        .ok()
                        .and_then(|plan| plan.clone());
                    if let Some(plan) = plan.filter(|plan| !plan.send.is_empty()) {
                        let group_seq =
                            next_group_control_sequence(&self.resources.tx_group_control_seq);
                        let packet =
                            build_group_video_quality_config(uid, token, group_seq, &plan.send);
                        send_udp_logged(
                            &self.resources.tx_socket,
                            &packet,
                            server,
                            "media datagram",
                        );
                    }
                    let entries = self
                        .resources
                        .tx_group_wanted
                        .lock()
                        .map_or_default(|wanted| {
                            wanted
                                .iter()
                                .map(|(uid, quality_id)| GroupVideoQualityRequest {
                                    uid: *uid,
                                    quality_id: if std::env::var("ZCALL_GROUP_QUALITY")
                                        .is_ok_and(|value| value == "0")
                                    {
                                        0xff
                                    } else {
                                        *quality_id
                                    },
                                })
                                .collect::<Vec<_>>()
                        });
                    if !entries.is_empty() {
                        let group_seq =
                            next_group_control_sequence(&self.resources.tx_group_control_seq);
                        let packet =
                            build_group_video_quality_request(uid, token, group_seq, &entries);
                        send_udp_logged(
                            &self.resources.tx_socket,
                            &packet,
                            server,
                            "media datagram",
                        );
                    }
                }
            }
        }
    }

    fn capture_pcm_frame(&mut self) -> Option<(Vec<i16>, u8)> {
        let has_recorder = self.recorder.is_some();
        if !has_recorder {
            thread::sleep(Duration::from_millis(10));
            return None;
        }
        let read_result = self
            .recorder
            .as_mut()
            .map(|recorder| recorder.read(&mut self.pcm_buf));
        let read_error = match read_result {
            Some(Ok(())) => None,
            Some(Err(error)) => Some(error),
            None => Some("recorder disappeared".to_owned()),
        };
        if let Some(error) = read_error {
            if !self.mic_fault_reported {
                crate::zcall_log!(
                    "[zcall-media] microphone capture read failed; reopening: {error}"
                );
                if let Ok(mut events) = self.resources.tx_media_events.lock() {
                    events.push_back(GroupMediaEvent::AudioFault("mic".into()));
                }
                self.mic_fault_reported = true;
            }
            self.recorder = None;
            self.last_mic_reopen = Instant::now();
            thread::sleep(Duration::from_millis(5));
            return None;
        }

        let mut pcm_s16: Vec<i16> = self
            .pcm_buf
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| i16::from_le_bytes(*pair))
            .collect();
        if self.resources.tx_muted.load(Ordering::Relaxed) || self.clip_guard.is_os_muted() {
            pcm_s16.fill(0);
        } else {
            // ClipGuard measures unprocessed hardware PCM before APM.
            self.clip_guard.feed(&pcm_s16);
            if let Some(apm) = self.resources.tx_apm.as_ref() {
                apm.process_capture(&mut pcm_s16);
            }
            if self.mic_gain_enabled && !self.resources.tx_mic_manual.load(Ordering::Relaxed) {
                self.leveler.process(&mut pcm_s16);
            }
        }
        apply_soft_limiter(&mut pcm_s16);

        let level = compute_rfc6464_level(&pcm_s16);
        if self.last_level_at.elapsed() >= Duration::from_millis(100) {
            self.resources.tx_mic_level.store(level, Ordering::Relaxed);
            self.resources
                .tx_mic_level_dirty
                .store(true, Ordering::Release);
            self.last_level_at = Instant::now();
        }
        let current_volume = self.resources.tx_mic_volume.load(Ordering::Relaxed);
        if current_volume != self.last_volume_reported {
            self.last_volume_reported = current_volume;
            self.resources
                .tx_mic_volume_dirty
                .store(true, Ordering::Release);
        }
        Some((pcm_s16, level))
    }

    fn encode_and_send_audio(&mut self, pcm_s16: &[i16], level: u8) {
        let encoded_len = {
            let Some(encoder) = self.encoder.as_mut() else {
                return;
            };
            match encoder.encode(pcm_s16, &mut self.opus_buf) {
                Ok(encoded_len) => {
                    self.fault_reports.encoder_failed = false;
                    encoded_len
                }
                Err(error) => {
                    if !self.fault_reports.encoder_failed {
                        self.fault_reports.encoder_failed = true;
                        crate::zcall_log!("[zcall-media] Opus encode failed: {error}");
                    }
                    return;
                }
            }
        };
        let opus_data = self.opus_buf[..encoded_len].to_vec();
        self.send_audio_packet(&opus_data, encoded_len, level);
    }

    fn send_audio_packet(&mut self, opus_data: &[u8], encoded_len: usize, level: u8) {
        let (server_opt, p_opt, k_opt) = {
            let selected = *self.resources.tx_selected.lock().unwrap();
            let params = self
                .resources
                .tx_params
                .lock()
                .unwrap()
                .as_ref()
                .map(|params| {
                    (
                        params.uid,
                        params.send_udp,
                        params.call_id,
                        params.role == MediaRole::Caller,
                        params.kind == MediaKind::Group,
                        params.group_audio_no_seq(),
                    )
                });
            let keys = self
                .resources
                .tx_keys
                .lock()
                .unwrap()
                .as_ref()
                .map(|keys| (keys.enc, keys.auth, keys.salt));
            (selected, params, keys)
        };
        let (
            Some((server, token)),
            Some((uid, send_udp, call_id, is_caller, is_group, audio_no_seq)),
        ) = (server_opt, p_opt)
        else {
            return;
        };
        if !send_udp || (!is_group && k_opt.is_none()) {
            return;
        }

        let tw_seq = if is_group {
            0
        } else {
            self.resources.tx_twcc.fetch_add(1, Ordering::Relaxed)
        };
        if !is_group {
            if let Ok(mut controller) = self.resources.tx_rate.lock() {
                if let Some(controller) = controller.as_mut() {
                    controller.on_sent(tw_seq, unix_now_ms());
                }
            }
        }
        let rtp_header = if is_group {
            build_group_audio_rtp_header(self.seq, self.ts, uid, false, 112, unix_now_ms(), level)
        } else {
            build_audio_rtp_header(self.seq, self.ts, uid, tw_seq, false, 112).to_vec()
        };
        let media_payload = if let Some((enc_k, auth_k, salt_k)) = k_opt {
            let keys = SrtpKeys {
                enc: enc_k,
                auth: auth_k,
                salt: salt_k,
            };
            if is_group && audio_no_seq {
                protect_rtp_no_seq(&rtp_header, opus_data, &keys, uid)
            } else {
                protect_rtp(&rtp_header, opus_data, &keys, self.seq, uid, self.audio_roc)
            }
        } else {
            let mut plain = rtp_header;
            plain.extend_from_slice(opus_data);
            plain
        };
        let media_packet = wrap_media_packet(msg_types::AUDIO_RTP, token, &media_payload);
        let send_result = self.resources.tx_socket.send_to(&media_packet, server);
        self.report_audio_send(send_result, server, is_group);
        if self.audio_packets == 0 {
            crate::zcall_log!(
                "[zcall-media] first audio RTP packet sent: relay={server}, seq={}, opus_bytes={encoded_len}, group={is_group}, encrypted={}",
                self.seq,
                k_opt.is_some()
            );
        }
        if !is_group {
            self.send_audio_to_peer(&media_payload, is_caller, call_id);
        }
        self.audio_packets = self.audio_packets.wrapping_add(1);
        self.resources
            .tx_audio_packets
            .fetch_add(1, Ordering::Relaxed);
        self.audio_octets = self.audio_octets.wrapping_add(encoded_len as u32);
        self.seq = self.seq.wrapping_add(1);
        if self.seq == 0 {
            self.audio_roc = self.audio_roc.wrapping_add(1);
        }
        self.ts = self.ts.wrapping_add(320);
    }

    fn report_audio_send(
        &mut self,
        result: std::io::Result<usize>,
        server: SocketAddr,
        is_group: bool,
    ) {
        match result {
            Ok(_) => {
                if self.fault_reports.send_failed {
                    self.fault_reports.send_failed = false;
                    crate::zcall_log!("[zcall-media] audio RTP send recovered");
                }
            }
            Err(error) => {
                if self.fault_reports.send_failed {
                    crate::zcall_debug!("[zcall-media] audio RTP send still failing: {error}");
                } else {
                    self.fault_reports.send_failed = true;
                    crate::zcall_log!(
                        "[zcall-media] audio RTP send to {server} failed: {error} (packets={}, seq={}, group={is_group})",
                        self.audio_packets,
                        self.seq
                    );
                }
            }
        }
    }

    fn send_audio_to_peer(&self, media_payload: &[u8], is_caller: bool, call_id: u32) {
        let Some(peer) = self
            .resources
            .tx_p2p_path
            .lock()
            .ok()
            .and_then(|path| *path)
        else {
            return;
        };
        let direct = p2p::wrap(!is_caller, call_id, p2p::AUDIO, media_payload);
        if let Err(error) = self.resources.tx_socket.send_to(&direct, peer) {
            crate::zcall_debug!("[zcall-media] P2P audio send to {peer} failed: {error}");
        }
    }
}

type RelayCandidates = Vec<(SocketAddr, u32, Option<String>)>;

#[derive(Default)]
struct GroupLayoutAttempt {
    responded: HashSet<SocketAddr>,
    accepted: Vec<(SocketAddr, u32, Option<String>)>,
}

struct ReceiveWorkerSetup {
    running: Arc<AtomicBool>,
    socket: Arc<UdpSocket>,
    keys: Arc<Mutex<Option<SrtpKeys>>>,
    selected_server: Arc<Mutex<Option<(SocketAddr, u32)>>>,
    params: Arc<Mutex<Option<MediaSessionParams>>>,
    jitter_buffer: Option<Arc<Mutex<JitterBuffer>>>,
    group_audio: Arc<Mutex<GroupAudioMixer>>,
}

struct ReceiveWorker {
    rx_running: Arc<AtomicBool>,
    rx_audio_packets: Arc<AtomicU64>,
    rx_socket: Arc<UdpSocket>,
    rx_keys: Arc<Mutex<Option<SrtpKeys>>>,
    rx_fallback_keys: Arc<Mutex<Option<SrtpKeys>>>,
    rx_selected: Arc<Mutex<Option<(SocketAddr, u32)>>>,
    video_frames: Arc<Mutex<VecDeque<VideoFrame>>>,
    rx_params: Arc<Mutex<Option<MediaSessionParams>>>,
    rx_rtcp: Arc<Mutex<Option<RtcpFeedback>>>,
    rx_nack: Arc<Mutex<NackTracker>>,
    rx_keyframe_request: Arc<AtomicBool>,
    rx_p2p_path: Arc<Mutex<Option<SocketAddr>>>,
    rx_p2p_enabled: Arc<AtomicBool>,
    rx_video_history: VideoHistory,
    rx_group_events: Arc<Mutex<VecDeque<GroupMediaEvent>>>,
    rx_share_peer: Arc<Mutex<Option<GroupSharePeer>>>,
    rx_remote_share_uid: Arc<AtomicU32>,
    rx_send_rate: Arc<Mutex<Option<SendRateController>>>,
    rx_last_media_rx_ms: Arc<AtomicU64>,
    rx_audio_enabled: Arc<AtomicBool>,
    rx_tx_audio_packets: Arc<AtomicU64>,
    rx_last_video_sent_ms: Arc<AtomicU64>,
    rx_tx_video_packets: Arc<AtomicU64>,
    rx_jitter_buffer: Option<Arc<Mutex<JitterBuffer>>>,
    rx_group_audio: Arc<Mutex<GroupAudioMixer>>,
    video_assemblers: HashMap<u32, VideoAssembler>,
    audio_roc: RocTracker,
    video_rocs: HashMap<u32, RocTracker>,
    last_video_pli: HashMap<u32, Instant>,
    audio_dedup: AudioDeduplicator,
    member_audio_seen: HashSet<u32>,
    member_speaking: HashMap<u32, MemberSpeakingTracker>,
    last_audio_rx: Instant,
    last_p2p_rx: Option<Instant>,
    last_recovery: Instant,
    local_ip_sig: String,
    next_network_check: Instant,
    change_address_retries: VecDeque<(Instant, &'static str)>,
    change_addr_seq: u32,
    relay_audio_streak: u32,
    rx_audio_second: u32,
    early_audio_rx_count: u32,
    group_rx_audio_packets: u64,
    group_rx_video_packets: u64,
    group_rx_audio_decoded: u64,
    group_rx_video_decoded: u64,
    group_rx_audio_bad: u64,
    group_rx_video_bad: u64,
    rx_video_packets: u64,
    rx_video_decoded: u64,
    rx_video_bad: u64,
    rx_video_first: u8,
    group_rx_other_host: u64,
    group_rx_alt_port: u64,
    group_rx_last_summary: Instant,
    group_rx_audio_first: u8,
    group_rx_video_first: u8,
    group_audio_srtp_profile: Option<(usize, usize)>,
    group_video_srtp_profile: Option<(usize, usize)>,
    group_audio_srtp_profile_discovery_attempts: u8,
    group_video_srtp_profile_discovery_attempts: u8,
    summary_prev_audio: u64,
    summary_prev_video: u64,
    summary_prev_decoded_video: u64,
    summary_prev_tx_audio: u64,
    summary_prev_tx_video: u64,
    last_loss: Option<f64>,
    last_jitter: Option<u32>,
    video_frame_reported: bool,
    audio_auth: AudioAuthDiagnostics,
    video_auth: VideoAuthDiagnostics,
    rtcp_loss_high: bool,
    network_notice: Option<&'static str>,
}

impl ReceiveWorker {
    fn run(mut self) {
        let mut buf = [0u8; 2048];
        let params = self.rx_params.lock().ok().and_then(|params| params.clone());
        crate::zcall_log!(
            "[zcall-media] receive worker started: local={:?}, kind={:?}, role={:?}, p2p={}, audio={}, video={}",
            self.rx_socket.local_addr(),
            params.as_ref().map(|params| params.kind),
            params.as_ref().map(|params| params.role),
            params.as_ref().map_or(0, |params| params.p2p_candidates.len()),
            params.as_ref().is_some_and(|params| params.send_udp),
            params.as_ref().is_some_and(|params| params.video_enabled)
        );

        while self.rx_running.load(Ordering::Relaxed) {
            if let Ok((len, from)) = recv_from_normalized(&self.rx_socket, &mut buf) {
                let pkt = &buf[..len];
                if pkt.is_empty() {
                    continue;
                }
                if self.process_packet(pkt, from) {
                    continue;
                }
            }
            let recovery_now = Instant::now();
            self.check_network_recovery(recovery_now);

            self.expire_member_speaking();

            self.send_change_address_retries(recovery_now);

            self.log_receive_summary();

            self.poll_pending_video_nacks();
        }
    }
    fn handle_audio_rtp_down(
        &mut self,
        payload: &[u8],
        from: SocketAddr,
        direct: bool,
        params_snapshot: Option<&MediaSessionParams>,
    ) -> bool {
        if payload.len() < 12 {
            crate::zcall_debug!(
                "[zcall-media] dropping short audio RTP from {from}: {} bytes",
                payload.len()
            );
            return false;
        }
        // The relay and P2P path carry identical SRTP sequence spaces. Decode
        // first, then deliver each SSRC/ROC/sequence exactly once.
        let rtp_body = payload;
        let seq = u16::from_be_bytes([rtp_body[2], rtp_body[3]]);
        let ssrc = u32::from_be_bytes([rtp_body[8], rtp_body[9], rtp_body[10], rtp_body[11]]);
        let local_uid = params_snapshot.map_or_default(|params| params.uid);
        let is_group = params_snapshot.is_some_and(|params| params.kind == MediaKind::Group);
        if is_group {
            self.handle_group_audio_rtp(
                rtp_body,
                AudioRtpSource { from, direct },
                params_snapshot,
                ssrc,
                seq,
                local_uid,
            )
        } else {
            self.handle_peer_audio_rtp(rtp_body, from, direct, params_snapshot)
        }
    }

    fn handle_video_down(
        &mut self,
        payload: &[u8],
        from: SocketAddr,
        direct: bool,
        params_snapshot: Option<&MediaSessionParams>,
    ) -> bool {
        crate::zcall_trace!(
            "[zcall-media] video RTP down: {} bytes from {from}, direct={direct}",
            payload.len()
        );
        if payload.len() < 12 {
            return false;
        }
        let rtp_body = payload;
        let ssrc = u32::from_be_bytes([rtp_body[8], rtp_body[9], rtp_body[10], rtp_body[11]]);
        if params_snapshot
            .is_some_and(|params| params.kind == MediaKind::Group && params.uid == ssrc)
            && !std::env::var("ZCALL_CAM_LOOPBACK").is_ok_and(|value| value == "1")
        {
            return true;
        }
        let local_share_uid = self
            .rx_share_peer
            .lock()
            .ok()
            .and_then(|peer| peer.as_ref().map(|peer| peer.uid));
        let is_local_share = local_share_uid == Some(ssrc);
        let is_share = is_local_share || self.rx_remote_share_uid.load(Ordering::Acquire) == ssrc;
        if is_local_share && !std::env::var("ZCALL_SHARE_LOOPBACK").is_ok_and(|value| value == "1")
        {
            return true;
        }
        let marker = (rtp_body[1] & 0x80) != 0;
        let pt = rtp_body[1] & 0x7f;
        let is_group_video = params_snapshot.is_some_and(|params| params.kind == MediaKind::Group);
        let no_seq = params_snapshot.is_some_and(MediaSessionParams::group_video_no_seq);
        if is_group_video || (96..=127).contains(&pt) {
            let decoded = self.decode_video_rtp(rtp_body, ssrc, is_group_video, no_seq);
            self.record_video_auth_result(rtp_body, ssrc, pt, marker, is_group_video, &decoded);
            if let Some(packet) = decoded.packet {
                self.deliver_video_rtp(
                    &packet,
                    rtp_body,
                    VideoRtpDeliveryContext {
                        source: AudioRtpSource { from, direct },
                        is_group: is_group_video,
                        is_share,
                        payload_type: pt,
                        marker,
                    },
                );
            }
        }
        false
    }

    fn set_network_notice(&mut self, notice: &'static str) {
        if self.network_notice == Some(notice) {
            return;
        }
        let previous = self.network_notice.unwrap_or("stable");
        crate::zcall_log!("[zcall-media] network state {previous} -> {notice}");
        self.network_notice = Some(notice);
        if let Ok(mut events) = self.rx_group_events.lock() {
            events.push_back(GroupMediaEvent::NetworkStatus(notice));
            while events.len() > 128 {
                events.pop_front();
            }
        }
    }

    fn check_network_recovery(&mut self, recovery_now: Instant) {
        if recovery_now >= self.next_network_check {
            self.next_network_check = recovery_now + Duration::from_millis(500);
            let current_signature = local_ip_signature();
            let network_changed =
                !current_signature.is_empty() && current_signature != self.local_ip_sig;
            let previous_signature = self.local_ip_sig.clone();
            if !current_signature.is_empty() {
                self.local_ip_sig = current_signature;
            }
            let params_now = self.rx_params.lock().ok().and_then(|params| params.clone());
            let selected_now = *self.rx_selected.lock().unwrap();
            if let Some(params) = params_now.as_ref() {
                if network_changed {
                    self.handle_network_change(
                        recovery_now,
                        params,
                        selected_now,
                        &previous_signature,
                    );
                } else if self.p2p_receive_timed_out(recovery_now) {
                    self.handle_p2p_timeout(recovery_now, params, selected_now);
                } else if self.audio_receive_stalled(recovery_now, params) {
                    self.handle_audio_stall(recovery_now, params, selected_now);
                }
            }
        }
        self.clear_network_notice_if_recovered(recovery_now);
    }

    fn handle_network_change(
        &mut self,
        recovery_now: Instant,
        params: &MediaSessionParams,
        selected: Option<(SocketAddr, u32)>,
        previous_signature: &str,
    ) {
        crate::zcall_log!(
            "[zcall-media] local IP changed ({previous_signature} -> {}); stopping P2P and sending ChangeAddress",
            self.local_ip_sig
        );
        stop_p2p_path(
            &self.rx_socket,
            selected,
            &self.rx_p2p_path,
            &self.rx_p2p_enabled,
            params,
            true,
        );
        self.send_recovery_change_address(selected, params);
        self.change_address_retries.push_back((
            recovery_now + Duration::from_secs(1),
            "local-ip-change retry 1",
        ));
        self.change_address_retries.push_back((
            recovery_now + Duration::from_millis(2500),
            "local-ip-change retry 2",
        ));
        self.last_recovery = recovery_now;
        self.set_network_notice("switching");
    }

    fn p2p_receive_timed_out(&self, recovery_now: Instant) -> bool {
        self.rx_p2p_path.lock().is_ok_and(|path| path.is_some())
            && self
                .last_p2p_rx
                .is_some_and(|last| recovery_now.duration_since(last) > Duration::from_millis(2500))
    }

    fn handle_p2p_timeout(
        &mut self,
        recovery_now: Instant,
        params: &MediaSessionParams,
        selected: Option<(SocketAddr, u32)>,
    ) {
        crate::zcall_log!("[zcall-media] P2P receive timed out; requesting relay fallback");
        stop_p2p_path(
            &self.rx_socket,
            selected,
            &self.rx_p2p_path,
            &self.rx_p2p_enabled,
            params,
            true,
        );
        self.send_recovery_change_address(selected, params);
        self.relay_audio_streak = 0;
        self.last_recovery = recovery_now;
        self.set_network_notice("switching");
    }

    fn audio_receive_stalled(&self, recovery_now: Instant, params: &MediaSessionParams) -> bool {
        params.kind != MediaKind::Group
            && recovery_now.duration_since(self.last_audio_rx) > Duration::from_secs(2)
            && recovery_now.duration_since(self.last_audio_rx) < Duration::from_secs(20)
            && recovery_now.duration_since(self.last_recovery) > Duration::from_millis(2500)
    }

    fn handle_audio_stall(
        &mut self,
        recovery_now: Instant,
        params: &MediaSessionParams,
        selected: Option<(SocketAddr, u32)>,
    ) {
        crate::zcall_log!(
            "[zcall-media] audio receive stalled; requesting relay fallback and ChangeAddress"
        );
        stop_p2p_path(
            &self.rx_socket,
            selected,
            &self.rx_p2p_path,
            &self.rx_p2p_enabled,
            params,
            true,
        );
        self.send_recovery_change_address(selected, params);
        self.relay_audio_streak = 0;
        self.last_recovery = recovery_now;
        self.set_network_notice("unstable");
    }

    fn send_recovery_change_address(
        &mut self,
        selected: Option<(SocketAddr, u32)>,
        params: &MediaSessionParams,
    ) {
        send_change_address(&self.rx_socket, selected, params, self.change_addr_seq);
        self.change_addr_seq = self.change_addr_seq.wrapping_add(1);
    }

    fn clear_network_notice_if_recovered(&mut self, recovery_now: Instant) {
        if self.network_notice == Some("unstable")
            && !self.rtcp_loss_high
            && recovery_now.duration_since(self.last_audio_rx) < Duration::from_secs(1)
        {
            self.set_network_notice("stable");
        }
    }

    fn expire_member_speaking(&mut self) {
        let speaking_now = Instant::now();
        for (uid, tracker) in &mut self.member_speaking {
            if tracker.expire(speaking_now) {
                if let Ok(mut events) = self.rx_group_events.lock() {
                    events.push_back(GroupMediaEvent::MemberSpeaking(*uid, false));
                }
            }
        }
    }
    fn send_change_address_retries(&mut self, recovery_now: Instant) {
        while self
            .change_address_retries
            .front()
            .is_some_and(|(due, _)| recovery_now >= *due)
        {
            if let Some((_, reason)) = self.change_address_retries.pop_front() {
                if let Some(params) = self.rx_params.lock().ok().and_then(|params| params.clone()) {
                    let selected = *self.rx_selected.lock().unwrap();
                    crate::zcall_log!("[zcall-media] sending {reason}");
                    send_change_address(&self.rx_socket, selected, &params, self.change_addr_seq);
                    self.change_addr_seq = self.change_addr_seq.wrapping_add(1);
                }
            }
        }
    }
    fn log_receive_summary(&mut self) {
        let summary_mode = self.rx_params.lock().ok().and_then(|params| {
            params.as_ref().map(|params| {
                if params.kind == MediaKind::Group {
                    "group"
                } else {
                    "one-to-one"
                }
            })
        });
        if let Some(mode) = summary_mode {
            if self.group_rx_last_summary.elapsed() >= Duration::from_secs(5) {
                let audio_rx = self.rx_audio_packets.load(Ordering::Relaxed);
                let video_rx = self
                    .rx_video_packets
                    .saturating_add(self.group_rx_video_packets);
                let video_decoded = self
                    .rx_video_decoded
                    .saturating_add(self.group_rx_video_decoded);
                let tx_audio = self.rx_tx_audio_packets.load(Ordering::Relaxed);
                let tx_video = self.rx_tx_video_packets.load(Ordering::Relaxed);
                let path = self
                    .rx_p2p_path
                    .lock()
                    .ok()
                    .and_then(|path| *path)
                    .map_or_else(|| "relay".to_string(), |peer| format!("p2p:{peer}"));
                let last_rx = self.rx_last_media_rx_ms.load(Ordering::Relaxed);
                let last_rx_age_ms = if last_rx == 0 {
                    0
                } else {
                    unix_now_ms().saturating_sub(last_rx)
                };
                let loss = self
                    .last_loss
                    .map_or_else(|| "n/a".to_string(), |loss| format!("{:.2}%", loss * 100.0));
                let network = self.network_notice.unwrap_or("stable");
                let line = format!(
                    "summary mode={mode} audio_rx={} (+{}) video_rx={} (+{}) video_decoded={} (+{}) tx_audio={} (+{}) tx_video={} (+{}) bad_audio={} bad_video={} peer_loss={loss} peer_jitter_rtp={:?} network={network} path={path} last_rx_age_ms={last_rx_age_ms} last_video_tx_ms={} other_host={} same_host_alt_port={} video_sources={}",
                    audio_rx,
                    audio_rx.saturating_sub(self.summary_prev_audio),
                    video_rx,
                    video_rx.saturating_sub(self.summary_prev_video),
                    video_decoded,
                    video_decoded.saturating_sub(self.summary_prev_decoded_video),
                    tx_audio,
                    tx_audio.saturating_sub(self.summary_prev_tx_audio),
                    tx_video,
                    tx_video.saturating_sub(self.summary_prev_tx_video),
                    self.group_rx_audio_bad.saturating_add(self.rx_video_bad),
                    self.group_rx_video_bad,
                    self.last_jitter,
                    self.rx_last_video_sent_ms.load(Ordering::Relaxed),
                    self.group_rx_other_host,
                    self.group_rx_alt_port,
                    self.video_assemblers.len()
                );
                media_debug(&line);
                crate::zcall_log!("[zcall-media] flow {line}");
                self.summary_prev_audio = audio_rx;
                self.summary_prev_video = video_rx;
                self.summary_prev_decoded_video = video_decoded;
                self.summary_prev_tx_audio = tx_audio;
                self.summary_prev_tx_video = tx_video;
                self.group_rx_last_summary = Instant::now();
            }
        }
    }
    fn poll_pending_video_nacks(&mut self) {
        if let Ok(mut tracker) = self.rx_nack.lock() {
            let requests = tracker.poll(unix_now_ms());
            if !requests.is_empty() {
                crate::zcall_debug!(
                    "[zcall-media] retrying {} outstanding NACK group(s)",
                    requests.len()
                );
                let selected = *self.rx_selected.lock().unwrap();
                if let Some((server, token)) = selected {
                    let local_uid = self
                        .rx_params
                        .lock()
                        .unwrap()
                        .as_ref()
                        .map_or_default(|params| params.uid);
                    for (ssrc, missing) in requests {
                        let report = build_nack_many(local_uid, ssrc, &missing);
                        let packet = wrap_media_packet(msg_types::VIDEO_FEC, token, &report);
                        send_udp_logged(&self.rx_socket, &packet, server, "media datagram");
                        if let Some(peer) = self.rx_p2p_path.lock().ok().and_then(|path| *path) {
                            let params = self.rx_params.lock().unwrap().clone();
                            if let Some(params) = params {
                                let direct_packet = p2p::wrap(
                                    params.role == MediaRole::Callee,
                                    params.call_id,
                                    p2p::VIDEO_RTCP,
                                    &report,
                                );
                                send_udp_logged(
                                    &self.rx_socket,
                                    &direct_packet,
                                    peer,
                                    "media datagram",
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    fn process_packet(&mut self, pkt: &[u8], from: SocketAddr) -> bool {
        crate::zcall_trace!(
            "[zcall-media] rx packet type={:?} {} bytes from {from}",
            pkt.first(),
            pkt.len()
        );
        let params_snapshot = self.rx_params.lock().ok().and_then(|params| params.clone());
        self.record_group_packet_source(pkt, from, params_snapshot.as_ref());
        let Some((msg_type, payload, direct)) =
            self.classify_incoming_packet(pkt, from, params_snapshot.as_ref())
        else {
            return true;
        };
        self.log_first_video_packet(msg_type, payload, direct, params_snapshot.as_ref());
        self.dispatch_media_message(
            msg_type,
            payload,
            pkt,
            from,
            direct,
            params_snapshot.as_ref(),
        )
    }

    fn record_group_packet_source(
        &mut self,
        pkt: &[u8],
        from: SocketAddr,
        params: Option<&MediaSessionParams>,
    ) {
        if !params.is_some_and(|params| params.kind == MediaKind::Group)
            || !matches!(pkt[0], msg_types::AUDIO_RTP_DOWN | msg_types::VIDEO_DOWN)
        {
            return;
        }
        let selected = self
            .rx_selected
            .lock()
            .ok()
            .and_then(|selected| selected.map(|(addr, _)| addr));
        let same_host = selected.is_some_and(|selected| selected.ip() == from.ip());
        let source = if selected == Some(from) {
            "selected"
        } else if same_host {
            self.group_rx_alt_port = self.group_rx_alt_port.saturating_add(1);
            "same-host-alt-port"
        } else {
            self.group_rx_other_host = self.group_rx_other_host.saturating_add(1);
            "other-host"
        };
        let ssrc =
            (pkt.len() >= 13).then(|| u32::from_be_bytes([pkt[9], pkt[10], pkt[11], pkt[12]]));
        if pkt[0] == msg_types::AUDIO_RTP_DOWN {
            self.group_rx_audio_packets = self.group_rx_audio_packets.saturating_add(1);
            if self.group_rx_audio_first < 3 {
                media_debug(&format!(
                    "udp-audio source={source} bytes={} ssrc={}",
                    pkt.len(),
                    ssrc.map_or_else(|| "short".into(), |uid| uid.to_string())
                ));
                self.group_rx_audio_first += 1;
            }
        } else {
            self.group_rx_video_packets = self.group_rx_video_packets.saturating_add(1);
            if self.group_rx_video_first < 3 {
                media_debug(&format!(
                    "udp-video source={source} bytes={} ssrc={}",
                    pkt.len(),
                    ssrc.map_or_else(|| "short".into(), |uid| uid.to_string())
                ));
                self.group_rx_video_first += 1;
            }
        }
    }

    fn classify_incoming_packet<'a>(
        &mut self,
        pkt: &'a [u8],
        from: SocketAddr,
        params: Option<&MediaSessionParams>,
    ) -> Option<(u8, &'a [u8], bool)> {
        if pkt[0] == msg_types::P2P_EXT {
            self.classify_p2p_packet(pkt, from, params)
        } else {
            self.classify_relay_packet(pkt, from, params)
        }
    }

    fn classify_p2p_packet<'a>(
        &mut self,
        pkt: &'a [u8],
        from: SocketAddr,
        params: Option<&MediaSessionParams>,
    ) -> Option<(u8, &'a [u8], bool)> {
        let params = params?;
        let (header, body) = p2p::parse(pkt)?;
        let peer_is_callee = params.role == MediaRole::Caller;
        if header.call_id != params.call_id
            || header.is_callee != peer_is_callee
            || (!params.p2p_candidates.is_empty()
                && !params
                    .p2p_candidates
                    .iter()
                    .any(|candidate| candidate.ip() == from.ip()))
        {
            return None;
        }
        self.last_p2p_rx = Some(Instant::now());
        match header.kind {
            p2p::BIND_PEER => {
                if let Some(answer) = p2p::bind_answer(
                    params.role == MediaRole::Callee,
                    params.call_id,
                    body,
                    &format!("{}|{}", from.ip(), from.port()),
                ) {
                    send_udp_logged(&self.rx_socket, &answer, from, "media datagram");
                }
                None
            }
            p2p::SIGNAL => {
                match body.first() {
                    Some(1) => self.rx_p2p_enabled.store(true, Ordering::Release),
                    Some(2) => self.rx_p2p_enabled.store(false, Ordering::Release),
                    _ => {}
                }
                if matches!(body.first(), Some(1 | 2)) {
                    if let Ok(mut path) = self.rx_p2p_path.lock() {
                        *path = None;
                    }
                    self.relay_audio_streak = 0;
                }
                None
            }
            p2p::KEEPALIVE => {
                self.rx_last_media_rx_ms
                    .store(unix_now_ms(), Ordering::Release);
                if matches!(body.first(), Some(1 | 2)) {
                    // Publish the path before replying so TX can route duplicates immediately.
                    if let Ok(mut path) = self.rx_p2p_path.lock() {
                        *path = Some(from);
                    }
                    if body.first() == Some(&1) {
                        if let Some(pong) = p2p::pong(params.role == MediaRole::Callee, pkt) {
                            send_udp_logged(&self.rx_socket, &pong, from, "media datagram");
                        }
                    }
                }
                None
            }
            p2p::AUDIO => Some((msg_types::AUDIO_RTP_DOWN, body, true)),
            p2p::VIDEO => Some((msg_types::VIDEO_DOWN, body, true)),
            p2p::AUDIO_RTCP => Some((msg_types::AUDIO_FEC, body, false)),
            p2p::VIDEO_RTCP => Some((msg_types::VIDEO_FEC, body, false)),
            _ => None,
        }
    }

    fn classify_relay_packet<'a>(
        &mut self,
        pkt: &'a [u8],
        from: SocketAddr,
        params: Option<&MediaSessionParams>,
    ) -> Option<(u8, &'a [u8], bool)> {
        let selected_from = self
            .rx_selected
            .lock()
            .ok()
            .and_then(|selected| selected.map(|(addr, _)| addr));
        if !accepts_relay_source(
            selected_from,
            from,
            params.is_some_and(|params| params.kind == MediaKind::Group),
        ) {
            return None;
        }
        let (msg_type, payload) = match pkt[0] {
            msg_types::AUDIO_RTP_DOWN | msg_types::VIDEO_DOWN => (pkt[0], &pkt[1..]),
            msg_types::AUDIO_FEC | msg_types::VIDEO_FEC => {
                if pkt.len() < 9 {
                    return None;
                }
                let token = u32::from_le_bytes([pkt[1], pkt[2], pkt[3], pkt[4]]);
                let expected_token = self
                    .rx_selected
                    .lock()
                    .ok()
                    .and_then(|selected| selected.map(|(_, token)| token));
                if expected_token != Some(token) {
                    return None;
                }
                (pkt[0], &pkt[5..])
            }
            other => (other, pkt),
        };
        Some((msg_type, payload, false))
    }

    fn log_first_video_packet(
        &mut self,
        msg_type: u8,
        payload: &[u8],
        direct: bool,
        params: Option<&MediaSessionParams>,
    ) {
        if msg_type != msg_types::VIDEO_DOWN {
            return;
        }
        self.rx_video_packets = self.rx_video_packets.saturating_add(1);
        if self.rx_video_first < 3 && payload.len() >= 12 {
            let ssrc = u32::from_be_bytes([payload[8], payload[9], payload[10], payload[11]]);
            let mode = if params.is_some_and(|params| params.kind == MediaKind::Group) {
                "group"
            } else {
                "one-to-one"
            };
            media_debug(&format!(
                "rx-video mode={mode} path={} bytes={} ssrc={ssrc}",
                if direct { "direct" } else { "relay" },
                payload.len()
            ));
            self.rx_video_first += 1;
        }
    }

    fn dispatch_media_message(
        &mut self,
        msg_type: u8,
        payload: &[u8],
        pkt: &[u8],
        from: SocketAddr,
        direct: bool,
        params_snapshot: Option<&MediaSessionParams>,
    ) -> bool {
        match msg_type {
            msg_types::AUDIO_FEC | msg_types::VIDEO_FEC => {
                self.handle_rtcp_feedback(msg_type, payload);
                false
            }
            msg_types::AUDIO_RTP_DOWN => {
                self.handle_audio_rtp_down(payload, from, direct, params_snapshot)
            }
            msg_types::VIDEO_DOWN => self.handle_video_down(payload, from, direct, params_snapshot),
            msg_types::SERVER_REPLY => {
                self.handle_server_reply(pkt, from);
                false
            }
            _ => false,
        }
    }

    fn acknowledge_tmmbr(&mut self, tmmbr: Tmmbr, local_uid: u32, msg_type: u8) {
        let target = tmmbr.target_ssrc();
        if target != 0 && target != local_uid {
            return;
        }
        let acknowledgement = build_tmmbn(
            local_uid,
            tmmbr.media_ssrc,
            tmmbr.fci_ssrc,
            tmmbr.target_bitrate_bps,
            tmmbr.overhead_bps,
        );
        if let Some((relay, token)) = *self.rx_selected.lock().unwrap() {
            let packet = wrap_media_packet(msg_type, token, &acknowledgement);
            send_udp_logged(&self.rx_socket, &packet, relay, "media datagram");
        }
        if let Some(peer) = self.rx_p2p_path.lock().ok().and_then(|path| *path) {
            if let Some(params) = self.rx_params.lock().ok().and_then(|params| params.clone()) {
                let direct = p2p::wrap(
                    params.role == MediaRole::Callee,
                    params.call_id,
                    if msg_type == msg_types::VIDEO_FEC {
                        p2p::VIDEO_RTCP
                    } else {
                        p2p::AUDIO_RTCP
                    },
                    &acknowledgement,
                );
                send_udp_logged(&self.rx_socket, &direct, peer, "media datagram");
            }
        }
    }

    fn handle_rtcp_feedback(&mut self, msg_type: u8, payload: &[u8]) {
        // A muted peer still sends RTCP; its reports keep the call from
        // looking like a media outage.
        self.rx_last_media_rx_ms
            .store(unix_now_ms(), Ordering::Release);
        let is_video = msg_type == msg_types::VIDEO_FEC;
        let now_ms = unix_now_ms();
        let targets = self
            .rx_rtcp
            .lock()
            .ok()
            .and_then(|mut feedback| {
                feedback
                    .as_mut()
                    .map(|feedback| feedback.on_rtcp(is_video, payload, now_ms))
            })
            .unwrap_or_default();
        Self::log_rtcp_feedback(is_video, payload.len(), &targets);
        let local_uid = self
            .rx_params
            .lock()
            .ok()
            .and_then(|params| params.as_ref().map(|params| params.uid));
        let applies_to_us = |ssrc: u32| ssrc == 0 || local_uid == Some(ssrc);
        if let Ok(mut controller) = self.rx_send_rate.lock() {
            if let Some(controller) = controller.as_mut() {
                if let Some(bitrate) = targets.remote_bitrate_bps {
                    controller.on_remote_bitrate(bitrate);
                }
                if let Some(tmmbr) = targets
                    .tmmbr
                    .filter(|tmmbr| applies_to_us(tmmbr.media_ssrc))
                {
                    controller.on_tmmbr(tmmbr.target_bitrate_bps);
                }
                controller.on_feedback(&targets.twcc_feedback, &targets.report_blocks, now_ms);
            }
        }
        let reported_loss =
            local_uid.and_then(|uid| max_reported_loss(&targets.report_blocks, uid));
        self.last_loss = reported_loss;
        self.last_jitter = local_uid.and_then(|uid| {
            targets
                .report_blocks
                .iter()
                .find(|block| block.ssrc == uid)
                .map(|block| block.jitter)
        });
        if let Some(loss) = reported_loss {
            if loss >= 0.10 {
                if !self.rtcp_loss_high {
                    crate::zcall_log!(
                        "[zcall-media] receiver loss {:.1}% reported for local SSRC",
                        loss * 100.0
                    );
                }
                self.rtcp_loss_high = true;
                self.set_network_notice("unstable");
            } else if loss <= 0.02 {
                if self.rtcp_loss_high {
                    crate::zcall_log!(
                        "[zcall-media] receiver loss recovered to {:.1}%",
                        loss * 100.0
                    );
                }
                self.rtcp_loss_high = false;
            }
        }
        if local_uid.is_some_and(|uid| targets.keyframe_targets.contains(&uid)) {
            crate::zcall_log!("[zcall-media] peer requested a local keyframe (PLI/FIR)");
            self.rx_keyframe_request.store(true, Ordering::Relaxed);
        }
        if let (Some(tmmbr), Some(uid)) = (targets.tmmbr, local_uid) {
            crate::zcall_log!(
                "[zcall-media] TMMBR target_bitrate={} bps for media_ssrc={}",
                tmmbr.target_bitrate_bps,
                tmmbr.media_ssrc
            );
            self.acknowledge_tmmbr(tmmbr, uid, msg_type);
        }
        if is_video {
            self.retransmit_nacked_video(&targets.nack_requests);
        }
    }

    fn log_rtcp_feedback(is_video: bool, payload_len: usize, targets: &RtcpEvents) {
        if !crate::logging::debug_enabled() {
            return;
        }
        let nack_packets: usize = targets
            .nack_requests
            .iter()
            .map(|nack| nack.lost_sequences.len())
            .sum();
        let reports = targets
            .report_blocks
            .iter()
            .map(|block| {
                format!(
                    "ssrc={}:loss={:.2}%:jitter={}",
                    block.ssrc,
                    f64::from(block.fraction_lost) * 100.0 / 256.0,
                    block.jitter
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        crate::zcall_debug!(
            "[zcall-media] RTCP {} {} bytes: blocks=[{reports}], keyframe_targets={:?}, nack={} packet(s) across {} request(s), twcc={} reports, remb={:?}, tmmbr={:?}",
            if is_video { "video" } else { "audio" },
            payload_len,
            targets.keyframe_targets,
            nack_packets,
            targets.nack_requests.len(),
            targets.twcc_feedback.len(),
            targets.remote_bitrate_bps,
            targets
                .tmmbr
                .map(|tmmbr| (tmmbr.target_bitrate_bps, tmmbr.media_ssrc))
        );
    }

    fn retransmit_nacked_video(&self, requests: &[NackFeedback]) {
        let params = self.rx_params.lock().ok().and_then(|params| params.clone());
        let Some(params) = params else {
            return;
        };
        let Some((relay, token)) = *self.rx_selected.lock().unwrap() else {
            return;
        };
        for nack in requests {
            if nack.media_ssrc != 0 && nack.media_ssrc != params.uid {
                continue;
            }
            for sequence in &nack.lost_sequences {
                let cached = self.rx_video_history.lock().ok().and_then(|history| {
                    history
                        .iter()
                        .rev()
                        .find(|(seq, _)| seq == sequence)
                        .map(|(_, packet)| packet.clone())
                });
                let Some(protected) = cached else {
                    continue;
                };
                let relay_packet = wrap_media_packet(msg_types::VIDEO_RTP, token, &protected);
                send_udp_logged(&self.rx_socket, &relay_packet, relay, "media datagram");
                if let Some(peer) = self.rx_p2p_path.lock().ok().and_then(|path| *path) {
                    let direct_packet = p2p::wrap(
                        params.role == MediaRole::Callee,
                        params.call_id,
                        p2p::VIDEO,
                        &protected,
                    );
                    send_udp_logged(&self.rx_socket, &direct_packet, peer, "media datagram");
                }
            }
        }
    }

    fn handle_server_reply(&mut self, pkt: &[u8], from: SocketAddr) {
        let parsed = parse_server_reply(pkt);
        if parsed.is_none() {
            crate::zcall_debug!(
                "[zcall-media] unparsed server reply from {from}: {} bytes, first_byte={:?}",
                pkt.len(),
                pkt.first()
            );
        }
        if let Some(reply) = parsed {
            crate::zcall_debug!(
                "[zcall-media] server reply from {from}: cmd={}, sub_cmd={}, result={:?}, token_present={}, server_token_present={}, call_id={:?}, public_present={}, payload={} bytes",
                reply.cmd,
                reply.sub_cmd,
                reply.result,
                reply.token != 0,
                reply.server_token.is_some_and(|token| token != 0),
                reply.call_id,
                reply.public_addr.is_some(),
                reply.payload.len()
            );
            let selected_from = self
                .rx_selected
                .lock()
                .ok()
                .and_then(|selected| selected.map(|(addr, _)| addr));
            let group_uid = self.rx_params.lock().ok().and_then(|params| {
                params
                    .as_ref()
                    .filter(|p| p.kind == MediaKind::Group)
                    .map(|p| p.uid)
            });
            if selected_from == Some(from) || group_uid.is_some() {
                // A muted group member may produce no RTP, but valid SFU
                // state/ping replies still prove the transport is alive.
                self.rx_last_media_rx_ms
                    .store(unix_now_ms(), Ordering::Release);
                if let Some(local_uid) = group_uid {
                    if let Some(event) = group_event_from_reply(&reply, local_uid) {
                        if let Ok(mut events) = self.rx_group_events.lock() {
                            events.push_back(event);
                            while events.len() > 128 {
                                events.pop_front();
                            }
                        }
                    }
                    // A member subscribing to our camera or screen layer is
                    // the earliest hint that a decoder is waiting, so the
                    // engine can emit an IDR before the periodic refresh.
                    let share_uid = self
                        .rx_share_peer
                        .lock()
                        .ok()
                        .and_then(|peer| peer.as_ref().map(|peer| peer.uid));
                    let layer_events = local_layer_request_events(pkt, Some(local_uid), share_uid);
                    if let Ok(mut events) = self.rx_group_events.lock() {
                        for event in layer_events {
                            events.push_back(event);
                        }
                        while events.len() > 128 {
                            events.pop_front();
                        }
                    }
                }
                if reply.cmd == crate::protocol::zrtp::commands::CHANGE_ADDRESS {
                    crate::zcall_log!("[zcall-media] relay acknowledged ChangeAddress");
                } else if reply.cmd == crate::protocol::zrtp::commands::REQ_FORWARD
                    && matches!(reply.sub_cmd, 2 | 3)
                {
                    if let Ok(mut path) = self.rx_p2p_path.lock() {
                        *path = None;
                    }
                    self.rx_p2p_enabled
                        .store(reply.sub_cmd == 3, Ordering::Release);
                    self.last_p2p_rx = None;
                    self.relay_audio_streak = 0;
                }
                let mut selected = self.rx_selected.lock().unwrap();
                if let Some((addr, _)) = *selected {
                    if addr == from {
                        *selected = Some((from, reply.server_token.unwrap_or(reply.token)));
                    }
                }
            }
        }
    }

    fn handle_group_audio_rtp(
        &mut self,
        rtp_body: &[u8],
        source: AudioRtpSource,
        params_snapshot: Option<&MediaSessionParams>,
        ssrc: u32,
        seq: u16,
        local_uid: u32,
    ) -> bool {
        if ssrc == local_uid {
            return false;
        }
        let no_seq = params_snapshot.is_some_and(MediaSessionParams::group_audio_no_seq);
        let decoded = self.decode_group_audio_packet(rtp_body, ssrc, seq, no_seq);
        self.deliver_group_audio_packet(
            rtp_body,
            source.from,
            source.direct,
            params_snapshot,
            decoded,
        )
    }

    fn decode_group_audio_packet(
        &mut self,
        rtp_body: &[u8],
        ssrc: u32,
        seq: u16,
        no_seq: bool,
    ) -> Option<(u16, u32, u32, Vec<u8>)> {
        let candidates = self
            .rx_group_audio
            .lock()
            .map_or_else(|_| vec![0], |mixer| mixer.candidate_rocs(ssrc, seq));
        let mut decoded = None;
        let mut fallback_key_used = false;
        let mut auth_profile = (0usize, 10usize);
        let profile_to_try = self.group_audio_srtp_profile.or_else(|| {
            (self.group_audio_srtp_profile_discovery_attempts >= GROUP_SRTP_PROFILE_DISCOVERY_LIMIT)
                .then_some((0, 10))
        });
        if self.group_audio_srtp_profile.is_none()
            && self.group_audio_srtp_profile_discovery_attempts < GROUP_SRTP_PROFILE_DISCOVERY_LIMIT
        {
            self.group_audio_srtp_profile_discovery_attempts += 1;
        }
        if let (Ok(keys), Ok(fallback)) = (self.rx_keys.lock(), self.rx_fallback_keys.lock()) {
            let primary = keys.as_ref();
            let fallback = fallback.as_ref();
            if let Some((clear, roc, used_fallback, mki_len, tag_len)) =
                unprotect_group_with_candidates(
                    rtp_body,
                    primary,
                    fallback,
                    &candidates,
                    profile_to_try,
                    no_seq,
                )
            {
                decoded = Some((clear.seq, clear.ssrc, roc, clear.opus));
                fallback_key_used = used_fallback;
                auth_profile = (mki_len, tag_len);
                if !no_seq {
                    self.group_audio_srtp_profile = Some(auth_profile);
                }
            }
            // Preserve legacy plain-RTP mode only when
            // zrtcConfig.srtpKey is absent. Try the
            // authenticated session candidate first.
            if decoded.is_none() && primary.is_none() {
                if let Some((clear_seq, clear_ssrc, opus)) = read_plain_rtp_payload(rtp_body) {
                    decoded = Some((clear_seq, clear_ssrc, candidates[0], opus));
                }
            }
        }
        if let Some((clear_seq, clear_ssrc, _, opus)) = decoded.as_ref() {
            self.group_rx_audio_decoded = self.group_rx_audio_decoded.saturating_add(1);
            if !self.audio_auth.reported {
                media_debug(&format!(
                    "group-audio-auth=ok ssrc={clear_ssrc} seq={clear_seq} key_source={} mki_bytes={} tag_bytes={} opus_bytes={}",
                    if fallback_key_used {
                        "session"
                    } else {
                        "group"
                    },
                    auth_profile.0,
                    auth_profile.1,
                    opus.len()
                ));
                self.audio_auth.reported = true;
            }
        } else {
            self.group_rx_audio_bad = self.group_rx_audio_bad.saturating_add(1);
            if !self.audio_auth.failed_reported {
                if std::env::var("ZCALL_GROUP_AUTH_DUMP").is_ok_and(|value| value == "1") {
                    crate::zcall_trace!(
                        "[zcall-media] group-audio-auth-failed packet={}",
                        crate::logging::redact_bytes(rtp_body)
                    );
                }
                let fallback_probe = self
                    .rx_fallback_keys
                    .lock()
                    .ok()
                    .and_then(|keys| {
                        keys.as_ref()
                            .map(|keys| probe_srtp_auth_layout(rtp_body, keys))
                    })
                    .unwrap_or_else(|| "no-keys".into());
                media_debug(&format!(
                    "group-audio-auth=failed ssrc={ssrc} seq={seq} srtp_keys={} fallback_probe={} rtp_bytes={}",
                    self.rx_keys.lock().is_ok_and(|keys| keys.is_some()),
                    fallback_probe,
                    rtp_body.len()
                ));
                self.audio_auth.failed_reported = true;
            }
        }
        decoded
    }

    fn deliver_group_audio_packet(
        &mut self,
        rtp_body: &[u8],
        from: SocketAddr,
        direct: bool,
        params_snapshot: Option<&MediaSessionParams>,
        decoded: Option<(u16, u32, u32, Vec<u8>)>,
    ) -> bool {
        if let Some((clear_seq, clear_ssrc, roc, opus)) = decoded {
            if self
                .rx_share_peer
                .lock()
                .ok()
                .and_then(|peer| peer.as_ref().map(|peer| peer.uid))
                == Some(clear_ssrc)
                || self.rx_remote_share_uid.load(Ordering::Acquire) == clear_ssrc
            {
                return true;
            }
            let ext_seq = (roc << 16) | u32::from(clear_seq);
            self.last_audio_rx = Instant::now();
            self.rx_last_media_rx_ms
                .store(unix_now_ms(), Ordering::Release);
            let new_source = if direct {
                self.relay_audio_streak = 0;
                if let Ok(mut path) = self.rx_p2p_path.lock() {
                    if *path != Some(from) {
                        crate::zcall_log!(
                            "[zcall-media] P2P path established: peer={from}, call={}",
                            params_snapshot.map_or(0, |params| params.call_id)
                        );
                    }
                    *path = Some(from);
                }
                true
            } else {
                if self.rx_p2p_path.lock().is_ok_and(|path| path.is_some()) {
                    self.relay_audio_streak = self.relay_audio_streak.saturating_add(1);
                    if self.relay_audio_streak >= 25 {
                        let selected = *self.rx_selected.lock().ok().as_deref().unwrap_or(&None);
                        if let Some(params) = params_snapshot {
                            stop_p2p_path(
                                &self.rx_socket,
                                selected,
                                &self.rx_p2p_path,
                                &self.rx_p2p_enabled,
                                params,
                                true,
                            );
                        }
                        self.relay_audio_streak = 0;
                    }
                }
                false
            };
            let _ = new_source;
            if self.audio_dedup.accept(clear_ssrc, ext_seq) {
                let first_audio = self.rx_audio_packets.load(Ordering::Relaxed) == 0;
                self.rx_audio_second = self.rx_audio_second.saturating_add(1);
                self.rx_audio_packets.fetch_add(1, Ordering::Relaxed);
                if first_audio {
                    crate::zcall_log!(
                        "[zcall-media] first remote audio packet: mode=group, path={}, ssrc={clear_ssrc}, seq={clear_seq}, opus={} bytes",
                        if direct { "p2p" } else { "relay" },
                        opus.len()
                    );
                }
                if params_snapshot
                    .as_ref()
                    .is_some_and(|params| params.uid != clear_ssrc)
                    && self.member_audio_seen.insert(clear_ssrc)
                {
                    if let Ok(mut events) = self.rx_group_events.lock() {
                        events.push_back(GroupMediaEvent::MemberAudio(clear_ssrc));
                    }
                }
                if let Some(level) = parse_rfc6464_audio_level(rtp_body) {
                    if let Some(on) = self
                        .member_speaking
                        .entry(clear_ssrc)
                        .or_default()
                        .observe(level, Instant::now())
                    {
                        if let Ok(mut events) = self.rx_group_events.lock() {
                            events.push_back(GroupMediaEvent::MemberSpeaking(clear_ssrc, on));
                        }
                    }
                }
                if let Ok(mut mixer) = self.rx_group_audio.lock() {
                    mixer.push_packet(clear_ssrc, clear_seq, roc, opus);
                }
                if let Ok(mut feedback) = self.rx_rtcp.lock() {
                    if let Some(feedback) = feedback.as_mut() {
                        feedback.on_rtp(false, rtp_body, unix_now_ms());
                    }
                }
            }
        }
        false
    }

    /// A packet authenticated with the fallback key proves that key is the
    /// live media key. Swap it into the transmit slot so the peer can read
    /// our audio/video too.
    /// A packet authenticated with the fallback key proves that key is the
    /// live media key. Swap it into the transmit slot so the peer can read
    /// our audio/video, group screen share included.
    fn promote_receive_fallback(&self, why: &str) {
        let mut promoted = None;
        if let (Ok(mut primary), Ok(mut fallback)) =
            (self.rx_keys.lock(), self.rx_fallback_keys.lock())
        {
            if let (Some(primary), Some(fallback)) = (primary.as_mut(), fallback.as_mut()) {
                if primary.enc != fallback.enc {
                    std::mem::swap(primary, fallback);
                    promoted = Some(primary.clone());
                }
            }
        }
        let Some(keys) = promoted else {
            return;
        };
        if let Ok(mut share) = self.rx_share_peer.lock() {
            if let Some(peer) = share.as_mut() {
                peer.keys = Some(keys);
            }
        }
        media_debug(&format!("media key promoted from receive fallback ({why})"));
        crate::zcall_log!("[zcall-media] promoted receive fallback SRTP key to primary ({why})");
    }

    fn decode_peer_audio_rtp(&mut self, rtp_body: &[u8]) -> Option<(u16, u32, u32, Vec<u8>)> {
        let (decoded, used_fallback) = {
            let Ok(keys) = self.rx_keys.lock() else {
                return None;
            };
            let Ok(fallback) = self.rx_fallback_keys.lock() else {
                return None;
            };
            if keys.is_none() && fallback.is_none() {
                if let Some((clear_seq, clear_ssrc, opus)) = read_plain_rtp_payload(rtp_body) {
                    let roc = self.audio_roc.guess(clear_seq);
                    self.audio_roc.update(clear_seq, roc);
                    return Some((clear_seq, clear_ssrc, roc, opus));
                }
                return None;
            }
            if rtp_body.len() < 4 {
                return None;
            }
            let seq = u16::from_be_bytes([rtp_body[2], rtp_body[3]]);
            let rocs = self.audio_roc.candidates(seq);
            if let Some((clear, roc, fallback_used, _, _)) = unprotect_group_with_candidates(
                rtp_body,
                keys.as_ref(),
                fallback.as_ref(),
                &rocs,
                None,
                false,
            ) {
                self.audio_roc.update(seq, roc);
                if !self.audio_auth.reported {
                    self.audio_auth.reported = true;
                    media_debug(&format!(
                        "one-to-one audio-auth=ok key_source={}",
                        if fallback_used { "fallback" } else { "primary" }
                    ));
                }
                (
                    Some((clear.seq, clear.ssrc, roc, clear.opus)),
                    fallback_used,
                )
            } else {
                if !self.audio_auth.failed_reported {
                    self.audio_auth.failed_reported = true;
                    let primary_probe = keys.as_ref().map_or_else(
                        || "none".into(),
                        |keys| probe_srtp_auth_layout(rtp_body, keys),
                    );
                    let fallback_probe = fallback.as_ref().map_or_else(
                        || "none".into(),
                        |keys| probe_srtp_auth_layout(rtp_body, keys),
                    );
                    media_debug(&format!(
                        "one-to-one audio-auth=failed seq={seq} probe={primary_probe} fallback={fallback_probe} rtp_bytes={}",
                        rtp_body.len()
                    ));
                }
                (None, false)
            }
        };
        if used_fallback {
            self.promote_receive_fallback("audio");
        }
        decoded
    }

    fn handle_peer_audio_rtp(
        &mut self,
        rtp_body: &[u8],
        from: SocketAddr,
        direct: bool,
        params_snapshot: Option<&MediaSessionParams>,
    ) -> bool {
        let decoded = self.decode_peer_audio_rtp(rtp_body);
        if let Some((clear_seq, clear_ssrc, roc, opus)) = decoded {
            if self
                .rx_share_peer
                .lock()
                .ok()
                .and_then(|peer| peer.as_ref().map(|peer| peer.uid))
                == Some(clear_ssrc)
                || self.rx_remote_share_uid.load(Ordering::Acquire) == clear_ssrc
            {
                return true;
            }
            let ext_seq = (roc << 16) | u32::from(clear_seq);
            self.last_audio_rx = Instant::now();
            if direct {
                self.relay_audio_streak = 0;
                if let Ok(mut path) = self.rx_p2p_path.lock() {
                    if *path != Some(from) {
                        crate::zcall_log!(
                            "[zcall-media] P2P path established: peer={from}, call={}",
                            params_snapshot.map_or(0, |params| params.call_id)
                        );
                    }
                    *path = Some(from);
                }
            } else if self.rx_p2p_path.lock().is_ok_and(|path| path.is_some()) {
                self.relay_audio_streak = self.relay_audio_streak.saturating_add(1);
                if self.relay_audio_streak >= 25 {
                    let selected = *self.rx_selected.lock().unwrap();
                    if let Some(params) = params_snapshot {
                        stop_p2p_path(
                            &self.rx_socket,
                            selected,
                            &self.rx_p2p_path,
                            &self.rx_p2p_enabled,
                            params,
                            true,
                        );
                    }
                    self.relay_audio_streak = 0;
                }
            }

            if self.audio_dedup.accept(clear_ssrc, ext_seq) {
                let first_audio = self.rx_audio_packets.load(Ordering::Relaxed) == 0;
                self.rx_last_media_rx_ms
                    .store(unix_now_ms(), Ordering::Release);
                self.rx_audio_second = self.rx_audio_second.saturating_add(1);
                self.rx_audio_packets.fetch_add(1, Ordering::Relaxed);
                if first_audio {
                    crate::zcall_log!(
                        "[zcall-media] first remote audio packet: mode=one-to-one, path={}, ssrc={clear_ssrc}, seq={clear_seq}, opus={} bytes",
                        if direct { "p2p" } else { "relay" },
                        opus.len()
                    );
                }
                let early_caller = params_snapshot.is_some_and(|params| {
                    params.role == MediaRole::Caller && params.kind != MediaKind::Group
                });
                if early_caller && !self.rx_audio_enabled.load(Ordering::Acquire) {
                    self.early_audio_rx_count = self.early_audio_rx_count.saturating_add(1);
                    if let Some(phase) =
                        early_audio_phase(true, false, false, self.early_audio_rx_count)
                    {
                        if let Ok(mut events) = self.rx_group_events.lock() {
                            events.push_back(GroupMediaEvent::EarlyAudio(phase));
                        }
                    }
                }
                if let Ok(mut feedback) = self.rx_rtcp.lock() {
                    if let Some(feedback) = feedback.as_mut() {
                        feedback.on_rtp(false, rtp_body, unix_now_ms());
                    }
                }
                if let Some(jitter) = self.rx_jitter_buffer.as_ref() {
                    if let Ok(mut jitter) = jitter.lock() {
                        jitter.push_with_ssrc(ext_seq, clear_ssrc, opus);
                    }
                }
            }
        }
        false
    }

    fn decode_video_rtp(
        &mut self,
        rtp_body: &[u8],
        ssrc: u32,
        is_group_video: bool,
        no_seq: bool,
    ) -> VideoRtpDecode {
        let mut auth_profile = (0usize, 10usize);
        let profile_to_try = self.group_video_srtp_profile.or_else(|| {
            (self.group_video_srtp_profile_discovery_attempts >= GROUP_SRTP_PROFILE_DISCOVERY_LIMIT)
                .then_some((0, 10))
        });
        if is_group_video
            && self.group_video_srtp_profile.is_none()
            && self.group_video_srtp_profile_discovery_attempts < GROUP_SRTP_PROFILE_DISCOVERY_LIMIT
        {
            self.group_video_srtp_profile_discovery_attempts += 1;
        }
        let mut fallback_key_used = false;
        let mut decoded = None;
        if let (Ok(keys), Ok(fallback)) = (self.rx_keys.lock(), self.rx_fallback_keys.lock()) {
            let tracker = self.video_rocs.entry(ssrc).or_default();
            let sequence = u16::from_be_bytes([rtp_body[2], rtp_body[3]]);
            let rocs = tracker.candidates(sequence);
            if let Some((clear, roc, used_fallback, mki_len, tag_len)) =
                unprotect_group_with_candidates(
                    rtp_body,
                    keys.as_ref(),
                    fallback.as_ref(),
                    &rocs,
                    profile_to_try,
                    no_seq,
                )
            {
                tracker.update(sequence, roc);
                decoded = Some(DecodedVideoRtp {
                    sequence: clear.seq,
                    ssrc: clear.ssrc,
                    roc,
                    payload: clear.opus,
                });
                fallback_key_used = used_fallback;
                auth_profile = (mki_len, tag_len);
                if !no_seq {
                    self.group_video_srtp_profile = Some(auth_profile);
                }
            }
            // Legacy plain RTP is valid only if no primary SRTP key is configured.
            if decoded.is_none() && keys.is_none() {
                decoded =
                    read_plain_rtp_payload(rtp_body).map(|(sequence, media_ssrc, payload)| {
                        let roc = tracker.guess(sequence);
                        tracker.update(sequence, roc);
                        DecodedVideoRtp {
                            sequence,
                            ssrc: media_ssrc,
                            roc,
                            payload,
                        }
                    });
            }
        }
        VideoRtpDecode {
            packet: decoded,
            fallback_key_used,
            auth_profile,
        }
    }

    fn log_one_to_one_video_auth_failure(&mut self, rtp_body: &[u8], ssrc: u32) {
        if self.video_auth.failed_reported {
            return;
        }
        self.video_auth.failed_reported = true;
        let primary_probe = self
            .rx_keys
            .lock()
            .ok()
            .and_then(|keys| {
                keys.as_ref()
                    .map(|keys| probe_srtp_auth_layout(rtp_body, keys))
            })
            .unwrap_or_else(|| "none".into());
        let fallback_probe = self
            .rx_fallback_keys
            .lock()
            .ok()
            .and_then(|keys| {
                keys.as_ref()
                    .map(|keys| probe_srtp_auth_layout(rtp_body, keys))
            })
            .unwrap_or_else(|| "none".into());
        media_debug(&format!(
            "one-to-one video-auth=failed ssrc={ssrc} seq={} probe={primary_probe} fallback={fallback_probe} rtp_bytes={}",
            u16::from_be_bytes([rtp_body[2], rtp_body[3]]),
            rtp_body.len()
        ));
    }

    fn record_video_auth_result(
        &mut self,
        rtp_body: &[u8],
        ssrc: u32,
        pt: u8,
        marker: bool,
        is_group_video: bool,
        decode: &VideoRtpDecode,
    ) {
        if let Some(packet) = decode.packet.as_ref() {
            if decode.fallback_key_used && !is_group_video {
                self.promote_receive_fallback("video");
            }
            self.rx_video_decoded = self.rx_video_decoded.saturating_add(1);
            if !is_group_video && !self.video_auth.reported {
                self.video_auth.reported = true;
                media_debug(&format!(
                    "one-to-one video-auth=ok key_source={} pt={pt} bytes={}",
                    if decode.fallback_key_used {
                        "fallback"
                    } else {
                        "primary"
                    },
                    packet.payload.len()
                ));
                crate::zcall_log!(
                    "[zcall-media] one-to-one video auth OK: key_source={}, pt={pt}, ssrc={ssrc}, payload={} bytes",
                    if decode.fallback_key_used { "fallback" } else { "primary" },
                    packet.payload.len()
                );
            }
            if is_group_video {
                self.group_rx_video_decoded = self.group_rx_video_decoded.saturating_add(1);
                if !self.video_auth.reported {
                    media_debug(&format!(
                        "group-video-auth=ok ssrc={} seq={} pt={pt} marker={marker} key_source={} mki_bytes={} tag_bytes={} payload_bytes={}",
                        packet.ssrc,
                        packet.sequence,
                        if decode.fallback_key_used {
                            "session"
                        } else {
                            "group"
                        },
                        decode.auth_profile.0,
                        decode.auth_profile.1,
                        packet.payload.len()
                    ));
                    crate::zcall_log!(
                        "[zcall-media] first group video packet authenticated: ssrc={}, seq={}, pt={pt}, key_source={}, payload={} bytes",
                        packet.ssrc,
                        packet.sequence,
                        if decode.fallback_key_used { "session" } else { "group" },
                        packet.payload.len()
                    );
                    self.video_auth.reported = true;
                }
            }
            return;
        }
        self.rx_video_bad = self.rx_video_bad.saturating_add(1);
        if !is_group_video {
            self.log_one_to_one_video_auth_failure(rtp_body, ssrc);
            return;
        }
        self.group_rx_video_bad = self.group_rx_video_bad.saturating_add(1);
        if self.video_auth.failed_reported {
            return;
        }
        // Opt-in, one-packet marker for diagnosing SFU-side SRTP/header mutation.
        if std::env::var("ZCALL_GROUP_AUTH_DUMP").is_ok_and(|value| value == "1") {
            crate::zcall_trace!(
                "[zcall-media] group-video-auth-failed packet={}",
                crate::logging::redact_bytes(rtp_body)
            );
        }
        let header_len = parse_rtp_header_len(rtp_body).unwrap_or(0);
        let auth_probe = self
            .rx_keys
            .lock()
            .ok()
            .and_then(|keys| {
                keys.as_ref()
                    .map(|keys| probe_srtp_auth_layout(rtp_body, keys))
            })
            .unwrap_or_else(|| "no-keys".into());
        let fallback_probe = self
            .rx_fallback_keys
            .lock()
            .ok()
            .and_then(|keys| {
                keys.as_ref()
                    .map(|keys| probe_srtp_auth_layout(rtp_body, keys))
            })
            .unwrap_or_else(|| "no-keys".into());
        let plain_h264_candidate = read_plain_rtp_payload(rtp_body)
            .is_some_and(|(_, _, payload)| looks_like_group_h264_payload(&payload));
        media_debug(&format!(
            "group-video-auth=failed ssrc={ssrc} seq={} pt={pt} marker={marker} plain_h264_candidate={plain_h264_candidate} srtp_keys={} auth_probe={auth_probe} fallback_probe={fallback_probe} rtp_bytes={} rtp_header_bytes={header_len}",
            u16::from_be_bytes([rtp_body[2], rtp_body[3]]),
            self.rx_keys.lock().is_ok_and(|keys| keys.is_some()),
            rtp_body.len()
        ));
        self.video_auth.failed_reported = true;
        crate::zcall_log!(
            "[zcall-media] video SRTP authentication failed: ssrc={ssrc}, seq={}, pt={pt}, bytes={}, group={is_group_video}, plain_h264={plain_h264_candidate}, auth_probe={auth_probe}, fallback_probe={fallback_probe}",
            u16::from_be_bytes([rtp_body[2], rtp_body[3]]),
            rtp_body.len()
        );
    }

    fn deliver_video_rtp(
        &mut self,
        packet: &DecodedVideoRtp,
        rtp_body: &[u8],
        context: VideoRtpDeliveryContext,
    ) {
        let VideoRtpDeliveryContext {
            source,
            is_group,
            is_share,
            payload_type,
            marker,
        } = context;
        self.rx_last_media_rx_ms
            .store(unix_now_ms(), Ordering::Release);
        if source.direct {
            if let Ok(mut path) = self.rx_p2p_path.lock() {
                *path = Some(source.from);
            }
        }
        let now_ms = unix_now_ms();
        if let Ok(mut feedback) = self.rx_rtcp.lock() {
            if let Some(feedback) = feedback.as_mut() {
                feedback.on_rtp(true, rtp_body, now_ms);
            }
        }
        self.send_video_nack_feedback(packet.ssrc, packet.sequence, now_ms);
        if is_group || (96..=127).contains(&payload_type) {
            let frames = self.assemble_video_frames(
                packet,
                rtp_body,
                is_group,
                is_share,
                payload_type,
                marker,
            );
            self.queue_video_frames(frames, packet.ssrc, is_group);
        }
    }

    fn send_video_nack_feedback(&mut self, ssrc: u32, sequence: u16, now_ms: u64) {
        let Ok(mut tracker) = self.rx_nack.lock() else {
            crate::zcall_log!("[zcall-media] NACK tracker lock poisoned; skipping feedback");
            return;
        };
        let requests = tracker.note(ssrc, sequence, now_ms);
        if requests.is_empty() {
            return;
        }
        let Some((server, token)) = *self.rx_selected.lock().unwrap() else {
            return;
        };
        let Some(params) = self.rx_params.lock().unwrap().clone() else {
            return;
        };
        for (media_ssrc, missing) in requests {
            crate::zcall_debug!(
                "[zcall-media] requesting {} lost video packet(s) for ssrc={media_ssrc}",
                missing.len()
            );
            let report = build_nack_many(params.uid, media_ssrc, &missing);
            let packet = wrap_media_packet(msg_types::VIDEO_FEC, token, &report);
            send_udp_logged(&self.rx_socket, &packet, server, "media datagram");
            if let Some(peer) = self.rx_p2p_path.lock().ok().and_then(|path| *path) {
                let direct_packet = p2p::wrap(
                    params.role == MediaRole::Callee,
                    params.call_id,
                    p2p::VIDEO_RTCP,
                    &report,
                );
                send_udp_logged(&self.rx_socket, &direct_packet, peer, "media datagram");
            }
        }
    }

    fn assemble_video_frames(
        &mut self,
        packet: &DecodedVideoRtp,
        rtp_body: &[u8],
        is_group: bool,
        is_share: bool,
        pt: u8,
        marker: bool,
    ) -> Vec<VideoFrame> {
        let timestamp = u32::from_be_bytes([rtp_body[4], rtp_body[5], rtp_body[6], rtp_body[7]]);
        let is_new_video_source =
            is_group && !is_share && !self.video_assemblers.contains_key(&packet.ssrc);
        if is_new_video_source {
            if let Ok(mut events) = self.rx_group_events.lock() {
                events.push_back(GroupMediaEvent::MemberVideo(packet.ssrc));
            }
        }
        let (frames, request_keyframe) = {
            let assembler = self
                .video_assemblers
                .entry(packet.ssrc)
                .or_insert_with(|| VideoAssembler::with_group(is_group));
            let frames = assembler.push_packet(
                packet.sequence,
                packet.roc,
                timestamp,
                &packet.payload,
                marker,
                pt,
            );
            let request_keyframe = assembler.take_keyframe_request();
            (frames, request_keyframe)
        };
        if !frames.is_empty() && !self.video_frame_reported {
            self.video_frame_reported = true;
            let frame = &frames[0];
            crate::zcall_log!(
                "[zcall-media] first remote video frame delivered: group={is_group}, share={is_share}, ssrc={}, key={}, bytes={}, codec={}, frames={}",
                packet.ssrc,
                frame.key,
                frame.data.len(),
                frame.codec,
                frames.len()
            );
        }
        if is_group && !frames.is_empty() && !self.video_auth.frame_reported {
            let frame = &frames[0];
            media_debug(&format!(
                "group-video-frame=assembled ssrc={} frames={} key={} bytes={}",
                packet.ssrc,
                frames.len(),
                frame.key,
                frame.data.len()
            ));
            self.video_auth.frame_reported = true;
        }
        if request_keyframe {
            self.request_video_keyframe(packet.ssrc);
        }
        frames
    }

    fn request_video_keyframe(&mut self, ssrc: u32) {
        let now = Instant::now();
        let can_request = self
            .last_video_pli
            .get(&ssrc)
            .is_none_or(|last| now.duration_since(*last) >= Duration::from_secs(1));
        if !can_request {
            return;
        }
        self.last_video_pli.insert(ssrc, now);
        let report = self
            .rx_rtcp
            .lock()
            .ok()
            .and_then(|mut feedback| feedback.as_mut().map(|feedback| feedback.pli(ssrc)));
        let Some(report) = report else {
            return;
        };
        let Some((server, token)) = *self.rx_selected.lock().unwrap() else {
            return;
        };
        let packet = wrap_media_packet(msg_types::VIDEO_FEC, token, &report);
        crate::zcall_log!(
            "[zcall-media] requesting video keyframe for ssrc={ssrc} from relay={server}"
        );
        send_udp_logged(&self.rx_socket, &packet, server, "media datagram");
        if let Some(peer) = self.rx_p2p_path.lock().ok().and_then(|path| *path) {
            if let Some(params) = self.rx_params.lock().ok().and_then(|params| params.clone()) {
                let direct_packet = p2p::wrap(
                    params.role == MediaRole::Callee,
                    params.call_id,
                    p2p::VIDEO_RTCP,
                    &report,
                );
                send_udp_logged(&self.rx_socket, &direct_packet, peer, "media datagram");
            }
        }
    }

    fn queue_video_frames(&mut self, frames: Vec<VideoFrame>, ssrc: u32, is_group: bool) {
        if frames.is_empty() {
            return;
        }
        crate::zcall_trace!(
            "[zcall-media] queueing {} decoded video frame(s) for src={ssrc}, group={is_group}",
            frames.len()
        );
        if let Ok(mut queue) = self.video_frames.lock() {
            for mut frame in frames {
                if is_group {
                    frame.src = Some(ssrc);
                }
                if queue.len() >= 8 {
                    queue.pop_front();
                }
                queue.push_back(frame);
            }
        }
    }
}

#[derive(Clone)]
pub struct MediaSessionParams {
    pub call_id: u32,
    pub host_call: u32,
    pub uid: u32,
    pub peer_uid: u32,
    pub sess_id: Vec<u8>,
    pub role: MediaRole,
    pub kind: MediaKind,
    pub send_udp: bool,
    pub video_enabled: bool,
    pub video_config: Value,
    pub p2p_candidates: Vec<SocketAddr>,
}

impl MediaSessionParams {
    fn group_video_no_seq(&self) -> bool {
        self.kind == MediaKind::Group && config_flag(&self.video_config, "srtpNoSeq")
    }

    fn group_audio_no_seq(&self) -> bool {
        self.kind == MediaKind::Group
            && self.video_config.get("audSrtpNoSeq").map_or_else(
                || self.group_video_no_seq(),
                |value| value_as_number(value) != 0.0,
            )
    }
}

fn value_as_number(value: &Value) -> f64 {
    match value {
        Value::Null | Value::Array(_) | Value::Object(_) => 0.0,
        Value::Bool(value) => f64::from(u8::from(*value)),
        Value::Number(value) => value.as_f64().unwrap_or(0.0),
        Value::String(value) => value.trim().parse::<f64>().unwrap_or(0.0),
    }
}

fn config_flag(config: &Value, name: &str) -> bool {
    config
        .get(name)
        .is_some_and(|value| value_as_number(value) != 0.0)
}

type VideoHistory = Arc<Mutex<VecDeque<(u16, Vec<u8>)>>>;

#[derive(Default)]
struct VideoTxState {
    seq: u16,
    roc: u32,
    layer_seq: u16,
    started_at: Option<Instant>,
    key_sent: bool,
    frames: u64,
    bytes: u64,
    keyframes: u64,
    last_summary: Option<Instant>,
}

struct VideoTxContext<'a> {
    params: &'a MediaSessionParams,
    server: SocketAddr,
    token: u32,
    keys: Option<&'a SrtpKeys>,
    group_plain: bool,
    group_video_no_seq: bool,
    plan: Option<&'a GroupVideoPlan>,
    chunks: &'a [Vec<u8>],
    key: bool,
    state: &'a mut VideoTxState,
}

#[derive(Clone, Copy)]
struct VideoProtection<'a> {
    header: &'a [u8],
    chunk: &'a [u8],
    keys: Option<&'a SrtpKeys>,
    params: &'a MediaSessionParams,
    group_plain: bool,
    group_video_no_seq: bool,
    seq: u16,
    roc: u32,
}

#[derive(Clone, Copy)]
struct VideoHeaderContext<'a> {
    params: &'a MediaSessionParams,
    plan: Option<&'a GroupVideoPlan>,
    payload_type: u8,
    capture_ms: u64,
}

#[derive(Debug, Clone, Copy, Default)]
struct ShareTransportFlags {
    no_seq: bool,
    sfu_long: bool,
}

#[derive(Debug, Clone, Copy, Default)]
struct ShareKeyFlags {
    key_sent: bool,
    keyframe_requested: bool,
}

struct GroupSharePeer {
    socket: Arc<UdpSocket>,
    server: SocketAddr,
    uid: u32,
    token: u32,
    sess_id: Vec<u8>,
    keys: Option<SrtpKeys>,
    transport: ShareTransportFlags,
    keyframes: ShareKeyFlags,
    active: Arc<AtomicBool>,
    seq: u16,
    twcc_seq: u16,
    layer_seq: u16,
    control_seq: u32,
    started_at: Option<Instant>,
    timestamp_base: u32,
    last_ping: Instant,
    width: u16,
    height: u16,
    max_shr_screen_br: u32,
    sfu_id: u8,
    frames: u64,
    bytes: u64,
    last_report: Instant,
    queue: VecDeque<Vec<u8>>,
}

/// Counter rates are display-only; saturate rather than lose precision silently.
fn counter_f64(value: u64) -> f64 {
    f64::from(u32::try_from(value).unwrap_or(u32::MAX))
}

impl GroupSharePeer {
    fn queue_chunk(
        &mut self,
        key: bool,
        chunk: &[u8],
        last: bool,
        timestamp: u32,
        capture_ms: u64,
    ) {
        let twcc = self.twcc_seq;
        self.layer_seq = self.layer_seq.wrapping_add(1);
        let header = build_group_video_rtp_header(GroupVideoHeader {
            seq: self.seq,
            ts: timestamp,
            ssrc: self.uid,
            tw_seq: twcc,
            marker: last,
            pt: if key { VIDEO_PT_KEY } else { VIDEO_PT_INTER },
            sfu_long: self.transport.sfu_long,
            sfu_id: self.sfu_id,
            layer_seq: self.layer_seq,
            capture_ms,
            send_ms: unix_now_ms(),
        });
        let payload = if let Some(keys) = self.keys.as_ref() {
            if self.transport.no_seq {
                protect_rtp_no_seq(&header, chunk, keys, self.uid)
            } else {
                protect_rtp(&header, chunk, keys, self.seq, self.uid, 0)
            }
        } else {
            let mut payload = header;
            payload.extend_from_slice(chunk);
            payload
        };
        self.queue.push_back(wrap_media_packet(
            msg_types::VIDEO_RTP,
            self.token,
            &payload,
        ));
        self.seq = self.seq.wrapping_add(1);
        self.twcc_seq = self.twcc_seq.wrapping_add(1);
    }

    fn log_tx_report(&mut self, key: bool, width: u16, height: u16, annex_len: usize) {
        if self.last_report.elapsed() < Duration::from_secs(5) {
            return;
        }
        let seconds = self.last_report.elapsed().as_secs_f64().max(0.001);
        crate::zcall_log!(
            "[zcall-media] group share tx: frames={} (+{:.1}/s), bytes={}, {:.0} kbps, queue={}, key={}, {}x{}, relay={}",
            self.frames,
            counter_f64(self.frames) / seconds,
            self.bytes,
            counter_f64(u64::try_from(annex_len).unwrap_or(u64::MAX)) * 8.0 / seconds / 1000.0,
            self.queue.len(),
            key,
            width,
            height,
            self.server
        );
        self.last_report = Instant::now();
    }
}

pub struct ZrtcMediaBackend {
    socket: Arc<UdpSocket>,
    running: Arc<AtomicBool>,
    audio_enabled: Arc<AtomicBool>,
    group_camera: Arc<AtomicBool>,
    selected_server: Arc<Mutex<Option<(SocketAddr, u32)>>>,
    ring_servers: Arc<Mutex<Vec<(SocketAddr, u32)>>>,
    keys: Arc<Mutex<Option<SrtpKeys>>>,
    // Group SFU receive can use a distinct session master from zrtcConfig.srtpKey.
    // Keep it receive-only and accept it only after SRTP authentication succeeds.
    rx_fallback_keys: Arc<Mutex<Option<SrtpKeys>>>,
    params: Arc<Mutex<Option<MediaSessionParams>>>,
    last_ping: Arc<Mutex<Instant>>,
    ring_ping_running: Arc<AtomicBool>,
    public_addr: Arc<Mutex<Option<String>>>,
    muted: Arc<AtomicBool>,
    speaker_off: Arc<AtomicBool>,
    devices: Arc<Mutex<(Option<String>, Option<String>)>>,
    device_generation: Arc<AtomicU64>,
    video_frames: Arc<Mutex<VecDeque<VideoFrame>>>,
    video_history: VideoHistory,
    video_tx: Mutex<VideoTxState>,
    twcc_seq: Arc<AtomicU16>,
    rtcp: Arc<Mutex<Option<RtcpFeedback>>>,
    nack: Arc<Mutex<NackTracker>>,
    local_keyframe_request: Arc<AtomicBool>,
    last_peer_pli: Mutex<HashMap<u32, Instant>>,
    p2p_path: Arc<Mutex<Option<SocketAddr>>>,
    p2p_enabled: Arc<AtomicBool>,
    p2p_seq: Arc<AtomicU16>,
    send_rate: Arc<Mutex<Option<SendRateController>>>,
    pending_video_profile: Arc<Mutex<Option<VideoProfile>>>,
    group_video_plan: Arc<Mutex<Option<GroupVideoPlan>>>,
    group_video_wanted: Arc<Mutex<HashMap<u32, u8>>>,
    group_video_render_width: Arc<Mutex<HashMap<u32, u32>>>,
    group_control_seq: Arc<AtomicU32>,
    group_events: Arc<Mutex<VecDeque<GroupMediaEvent>>>,
    share_peer: Arc<Mutex<Option<GroupSharePeer>>>,
    remote_share_uid: Arc<AtomicU32>,
    last_video_sent_ms: Arc<AtomicU64>,
    last_media_rx_ms: Arc<AtomicU64>,
    first_video_ui_drain_logged: AtomicBool,
    mic_volume: Arc<AtomicU8>,
    mic_volume_dirty: Arc<AtomicBool>,
    mic_manual: Arc<AtomicBool>,
    pending_mic_volume: Arc<Mutex<Option<u8>>>,
    mic_level: Arc<AtomicU8>,
    mic_level_dirty: Arc<AtomicBool>,
    tx_audio_packets: Arc<AtomicU64>,
    rx_audio_packets: Arc<AtomicU64>,
    tx_video_packets: Arc<AtomicU64>,
}

fn build_video_rtp_header(
    context: VideoHeaderContext<'_>,
    sequence: u16,
    timestamp: u32,
    twcc: u16,
    marker: bool,
    layer_sequence: &mut u16,
) -> Vec<u8> {
    let VideoHeaderContext {
        params,
        plan,
        payload_type,
        capture_ms,
    } = context;
    if params.kind == MediaKind::Group {
        if let Some(plan) = plan.filter(|plan| plan.sfu_id.is_some()) {
            *layer_sequence = layer_sequence.wrapping_add(1);
            build_group_video_rtp_header(GroupVideoHeader {
                seq: sequence,
                ts: timestamp,
                ssrc: params.uid,
                tw_seq: twcc,
                marker,
                pt: payload_type,
                sfu_long: plan.sfu_long,
                sfu_id: plan.sfu_id.unwrap_or(0),
                layer_seq: *layer_sequence,
                capture_ms,
                send_ms: unix_now_ms(),
            })
        } else {
            build_audio_rtp_header(sequence, timestamp, params.uid, twcc, marker, payload_type)
                .to_vec()
        }
    } else {
        build_audio_rtp_header(sequence, timestamp, params.uid, twcc, marker, payload_type).to_vec()
    }
}

impl ZrtcMediaBackend {
    pub fn new() -> Result<Self, String> {
        let socket = bind_media_udp().map_err(|e| format!("Failed to bind UDP socket: {e}"))?;
        socket
            .set_read_timeout(Some(Duration::from_millis(20)))
            .map_err(|e| format!("Failed to set socket read timeout: {e}"))?;

        let local_addr = socket.local_addr().map_or_else(
            |error| format!("unknown ({error})"),
            |addr| addr.to_string(),
        );
        crate::zcall_log!(
            "[zcall-media] UDP media socket bound on {local_addr}, read_timeout=20ms"
        );
        let backend = Self {
            socket: Arc::new(socket),
            running: Arc::new(AtomicBool::new(false)),
            audio_enabled: Arc::new(AtomicBool::new(false)),
            group_camera: Arc::new(AtomicBool::new(false)),
            selected_server: Arc::new(Mutex::new(None)),
            ring_servers: Arc::new(Mutex::new(Vec::new())),
            keys: Arc::new(Mutex::new(None)),
            rx_fallback_keys: Arc::new(Mutex::new(None)),
            params: Arc::new(Mutex::new(None)),
            last_ping: Arc::new(Mutex::new(Instant::now())),
            ring_ping_running: Arc::new(AtomicBool::new(false)),
            public_addr: Arc::new(Mutex::new(None)),
            muted: Arc::new(AtomicBool::new(false)),
            speaker_off: Arc::new(AtomicBool::new(false)),
            devices: Arc::new(Mutex::new((None, None))),
            device_generation: Arc::new(AtomicU64::new(0)),
            video_frames: Arc::new(Mutex::new(VecDeque::new())),
            video_history: Arc::new(Mutex::new(VecDeque::new())),
            video_tx: Mutex::new(VideoTxState::default()),
            twcc_seq: Arc::new(AtomicU16::new(0)),
            rtcp: Arc::new(Mutex::new(None)),
            nack: Arc::new(Mutex::new(NackTracker::default())),
            local_keyframe_request: Arc::new(AtomicBool::new(false)),
            last_peer_pli: Mutex::new(HashMap::new()),
            p2p_path: Arc::new(Mutex::new(None)),
            p2p_enabled: Arc::new(AtomicBool::new(false)),
            p2p_seq: Arc::new(AtomicU16::new(0)),
            send_rate: Arc::new(Mutex::new(None)),
            pending_video_profile: Arc::new(Mutex::new(None)),
            group_video_plan: Arc::new(Mutex::new(None)),
            group_video_wanted: Arc::new(Mutex::new(HashMap::new())),
            group_video_render_width: Arc::new(Mutex::new(HashMap::new())),
            group_control_seq: Arc::new(AtomicU32::new(0)),
            group_events: Arc::new(Mutex::new(VecDeque::new())),
            share_peer: Arc::new(Mutex::new(None)),
            remote_share_uid: Arc::new(AtomicU32::new(0)),
            last_video_sent_ms: Arc::new(AtomicU64::new(0)),
            last_media_rx_ms: Arc::new(AtomicU64::new(0)),
            first_video_ui_drain_logged: AtomicBool::new(false),
            mic_volume: Arc::new(AtomicU8::new(100)),
            mic_volume_dirty: Arc::new(AtomicBool::new(true)),
            mic_manual: Arc::new(AtomicBool::new(false)),
            pending_mic_volume: Arc::new(Mutex::new(None)),
            mic_level: Arc::new(AtomicU8::new(127)),
            mic_level_dirty: Arc::new(AtomicBool::new(false)),
            tx_audio_packets: Arc::new(AtomicU64::new(0)),
            rx_audio_packets: Arc::new(AtomicU64::new(0)),
            tx_video_packets: Arc::new(AtomicU64::new(0)),
        };

        Ok(backend)
    }

    pub fn prepare(
        &self,
        params: MediaSessionParams,
        servers: &[SocketAddr],
    ) -> Result<Option<SocketAddr>, String> {
        media_debug_reset();
        let mode = if params.kind == MediaKind::Group {
            "group"
        } else {
            "one-to-one"
        };
        crate::zcall_log!(
            "[zcall-media] preparing {mode} session: call={}, host_call={}, uid={}, peer_uid={}, role={:?}, video={}, send_udp={}, relay_candidates={}, p2p_candidates={}, session={}, media_config_keys={}",
            params.call_id,
            params.host_call,
            params.uid,
            params.peer_uid,
            params.role,
            params.video_enabled,
            params.send_udp,
            servers.len(),
            params.p2p_candidates.len(),
            crate::logging::redact_bytes(&params.sess_id),
            params.video_config.as_object().map_or(0, serde_json::Map::len)
        );
        media_debug(&format!(
            "session-start mode={mode} uid={} video_enabled={} send_udp={} relay_candidates={}",
            params.uid,
            params.video_enabled,
            params.send_udp,
            servers.len()
        ));
        self.reset_media_session(&params)?;

        if !params.send_udp {
            let selected = servers.first().copied();
            *self.params.lock().map_err(|e| e.to_string())? = Some(params);
            if let Some(addr) = selected {
                *self.selected_server.lock().map_err(|e| e.to_string())? = Some((addr, 0));
            }
            crate::zcall_log!(
                "[zcall-media] signaling-only session prepared: relay={:?}",
                selected
            );
            return Ok(selected);
        }
        let send_udp = params.send_udp;
        let outcome = if params.kind == MediaKind::Group {
            self.prepare_group(params, servers)
        } else {
            self.prepare_one_to_one(params, servers)
        };
        match &outcome {
            Ok(Some(relay)) => crate::zcall_log!(
                "[zcall-media] {mode} session prepared: relay={relay}, public={:?}, ring_servers={}",
                self.public_address(),
                self.ring_servers.lock().map_or(0, |servers| servers.len())
            ),
            Ok(None) => crate::zcall_log!(
                "[zcall-media] {mode} session prepared without a relay (send_udp={})",
                send_udp
            ),
            Err(error) => crate::zcall_log!(
                "[zcall-media] {mode} session preparation failed: {error}"
            ),
        }
        outcome
    }

    fn reset_media_session(&self, params: &MediaSessionParams) -> Result<(), String> {
        crate::zcall_debug!(
            "[zcall-media] resetting session state for call={} kind={:?}",
            params.call_id,
            params.kind
        );
        self.audio_enabled.store(false, Ordering::Release);
        self.group_camera.store(
            params.kind == MediaKind::Group && params.video_enabled,
            Ordering::Release,
        );
        self.tx_audio_packets.store(0, Ordering::Relaxed);
        self.rx_audio_packets.store(0, Ordering::Relaxed);
        self.tx_video_packets.store(0, Ordering::Relaxed);
        self.stop_group_share();
        self.remote_share_uid.store(0, Ordering::Release);
        self.ring_ping_running.store(false, Ordering::SeqCst);
        *self.ring_servers.lock().map_err(|e| e.to_string())? = Vec::new();
        *self.selected_server.lock().map_err(|e| e.to_string())? = None;
        *self.public_addr.lock().map_err(|e| e.to_string())? = None;
        *self.keys.lock().map_err(|e| e.to_string())? = None;
        *self.rx_fallback_keys.lock().map_err(|e| e.to_string())? = None;
        self.video_tx
            .lock()
            .map_err(|e| e.to_string())
            .map(|mut state| *state = VideoTxState::default())?;
        self.video_frames.lock().map_err(|e| e.to_string())?.clear();
        self.video_history
            .lock()
            .map_err(|e| e.to_string())?
            .clear();
        *self.rtcp.lock().map_err(|e| e.to_string())? =
            params.send_udp.then(|| RtcpFeedback::new(params.uid));
        *self.send_rate.lock().map_err(|e| e.to_string())? =
            if params.send_udp && params.video_enabled {
                Some(SendRateController::new(&params.video_config, params.uid))
            } else {
                None
            };
        *self
            .pending_video_profile
            .lock()
            .map_err(|e| e.to_string())? = None;
        self.last_video_sent_ms.store(0, Ordering::Relaxed);
        self.last_media_rx_ms.store(0, Ordering::Relaxed);
        self.first_video_ui_drain_logged
            .store(false, Ordering::Relaxed);
        let group_plan = if params.kind == MediaKind::Group {
            parse_group_video_plan(&params.video_config)
        } else {
            None
        };
        *self.group_video_plan.lock().map_err(|e| e.to_string())? = group_plan;
        self.group_video_wanted
            .lock()
            .map_err(|e| e.to_string())?
            .clear();
        self.group_video_render_width
            .lock()
            .map_err(|e| e.to_string())?
            .clear();
        self.group_control_seq.store(0, Ordering::Relaxed);
        self.group_events.lock().map_err(|e| e.to_string())?.clear();
        self.nack.lock().map_err(|e| e.to_string())?.clear();
        self.local_keyframe_request.store(false, Ordering::Relaxed);
        self.last_peer_pli
            .lock()
            .map_err(|e| e.to_string())?
            .clear();
        *self.p2p_path.lock().map_err(|e| e.to_string())? = None;
        self.p2p_enabled
            .store(!params.p2p_candidates.is_empty(), Ordering::Release);
        self.p2p_seq.store(0, Ordering::Relaxed);
        Ok(())
    }

    fn prepare_one_to_one(
        &self,
        params: MediaSessionParams,
        servers: &[SocketAddr],
    ) -> Result<Option<SocketAddr>, String> {
        let master = master_from_sess_id(&params.sess_id)
            .map_err(|err| format!("invalid call-v2 session id: {err}"))?;
        let session = session_keys(&master)
            .map_err(|err| format!("failed to derive SRTP session keys: {err}"))?;
        let (primary, fallback) = one_to_one_keys(session, &params.sess_id, &params.video_config);
        *self.keys.lock().map_err(|e| e.to_string())? = Some(primary);
        *self.rx_fallback_keys.lock().map_err(|e| e.to_string())? = fallback;
        media_debug("one-to-one media key ready (primary=present, fallback recorded)");
        crate::zcall_log!(
            "[zcall-media] one-to-one SRTP ready: primary_key=present, fallback_key={}, session={}",
            self.rx_fallback_keys
                .lock()
                .map_err(|e| e.to_string())?
                .is_some(),
            crate::logging::redact_bytes(&params.sess_id)
        );

        let init_pkt = build_init_zrtp_packet(
            params.role == MediaRole::Caller,
            params.uid,
            params.peer_uid,
            params.call_id,
            &params.sess_id,
            &[],
            0x02,
        );

        let (accepted, responder_count) = self.negotiate_one_to_one(servers, &init_pkt)?;

        // Preserve response arrival order: the first successful relay is the
        // lowest-latency path and is selected for the connected media session.
        let candidates: Vec<(SocketAddr, u32)> = accepted
            .iter()
            .map(|(addr, token, _)| (*addr, *token))
            .collect();
        let candidate_count = candidates.len();
        let fastest = candidates.first().copied();
        if let Some((addr, token)) = fastest {
            let public = accepted.first().and_then(|(_, _, public)| public.clone());
            *self.selected_server.lock().map_err(|e| e.to_string())? = Some((addr, token));
            *self.public_addr.lock().map_err(|e| e.to_string())? = public;
            *self.ring_servers.lock().map_err(|e| e.to_string())? = candidates;
            self.start_ring_ping();
        } else {
            *self.selected_server.lock().map_err(|e| e.to_string())? = None;
            *self.ring_servers.lock().map_err(|e| e.to_string())? = Vec::new();
            *self.public_addr.lock().map_err(|e| e.to_string())? = None;
        }

        if let Some((addr, _)) = fastest {
            crate::zcall_log!(
                "[zcall-media] one-to-one relay selected: {addr} after {candidate_count} accepted candidate(s), responders={responder_count}"
            );
        } else {
            crate::zcall_log!(
                "[zcall-media] one-to-one relay negotiation found no responder ({} candidate(s), responders={responder_count})",
                servers.len()
            );
        }
        *self.params.lock().map_err(|e| e.to_string())? = Some(params);
        Ok(fastest.map(|(addr, _)| addr))
    }

    fn negotiate_one_to_one(
        &self,
        servers: &[SocketAddr],
        init_pkt: &[u8],
    ) -> Result<(RelayCandidates, usize), String> {
        let allowed: HashSet<SocketAddr> = servers.iter().copied().collect();
        crate::zcall_log!(
            "[zcall-media] starting ZRTP relay negotiation with {} candidate(s): {:?} (timeout=3200ms)",
            servers.len(),
            servers
        );
        let mut responded = HashSet::new();
        let mut accepted: RelayCandidates = Vec::new();
        let mut buf = [0u8; 1500];
        let started = Instant::now();
        let mut next_retry = Duration::from_millis(1000);
        let max_wait = Duration::from_millis(3200);
        let mut attempt = 0u8;

        while started.elapsed() < max_wait && responded.len() < allowed.len() {
            if attempt == 0 || (attempt < 3 && started.elapsed() >= next_retry) {
                for &server in servers {
                    if !responded.contains(&server) {
                        if let Err(error) = self.socket.send_to(init_pkt, server) {
                            crate::zcall_log!(
                                "[zcall-media] InitZRTP send to {server} failed: {error}"
                            );
                        } else {
                            crate::zcall_debug!(
                                "[zcall-media] InitZRTP attempt {} sent to {server} ({} bytes)",
                                attempt + 1,
                                init_pkt.len()
                            );
                        }
                    }
                }
                attempt += 1;
                next_retry = Duration::from_millis(1000 * u64::from(attempt));
            }

            match recv_from_normalized(&self.socket, &mut buf) {
                Ok((len, from)) => {
                    // Do not let an unrelated datagram select or poison the relay session.
                    if !allowed.contains(&from) || responded.contains(&from) {
                        continue;
                    }
                    if let Some(reply) = parse_server_reply(&buf[..len]) {
                        if reply.cmd != crate::protocol::zrtp::commands::INIT_CALL_CALLER
                            && reply.cmd != crate::protocol::zrtp::commands::INIT_CALL_CALLEE
                        {
                            continue;
                        }
                        responded.insert(from);
                        let accepted_reply = reply.result == Some(0);
                        crate::zcall_log!(
                            "[zcall-media] relay reply: from={from}, result={:?}, accepted={accepted_reply}, token_present={}, public_present={}, elapsed_ms={}",
                            reply.result,
                            reply.server_token.is_some_and(|token| token != 0),
                            reply.public_addr.is_some(),
                            started.elapsed().as_millis()
                        );
                        if accepted_reply {
                            if let Some(token) = reply.server_token {
                                accepted.push((from, token, reply.public_addr));
                            }
                        }
                    }
                }
                Err(err)
                    if err.kind() == std::io::ErrorKind::WouldBlock
                        || err.kind() == std::io::ErrorKind::TimedOut => {}
                Err(err) => return Err(format!("ZRTP receive failed: {err}")),
            }
        }
        Ok((accepted, responded.len()))
    }

    /// Group calls use the SFU's separate `InitZRTP` layout and derive media
    /// protection from zrtcConfig.srtpKey (or plain RTP when it is empty).
    /// Candidate layouts are advanced only after an explicit server refusal.
    fn prepare_group(
        &self,
        params: MediaSessionParams,
        servers: &[SocketAddr],
    ) -> Result<Option<SocketAddr>, String> {
        let plan = self.log_group_video_plan();
        let group_key = params
            .video_config
            .get("srtpKey")
            .and_then(Value::as_str)
            .unwrap_or_default();
        Self::log_group_init_config(&params, servers, group_key, plan.as_ref());
        if servers.is_empty() {
            *self.params.lock().map_err(|e| e.to_string())? = Some(params);
            return Ok(None);
        }

        self.configure_group_srtp_keys(&params, group_key)?;
        let (layouts, forced) = Self::group_init_layouts()?;
        let expected_cmd = if params.role == MediaRole::Caller {
            crate::protocol::zrtp::commands::INIT_CALL_CALLER
        } else {
            crate::protocol::zrtp::commands::INIT_CALL_CALLEE
        };

        for layout in layouts {
            let attempt = self.send_group_init_layout(&params, servers, layout, expected_cmd)?;
            if let Some((server, token, public)) = attempt.accepted.first().cloned() {
                let public_present = public.is_some();
                *self.selected_server.lock().map_err(|e| e.to_string())? = Some((server, token));
                *self.public_addr.lock().map_err(|e| e.to_string())? = public;
                *self.ring_servers.lock().map_err(|e| e.to_string())? = attempt
                    .accepted
                    .iter()
                    .map(|(address, media_token, _)| (*address, *media_token))
                    .collect();
                *self.params.lock().map_err(|e| e.to_string())? = Some(params);
                if forced.is_none() {
                    Self::save_group_init_layout(layout);
                }
                crate::zcall_log!(
                    "[zcall-media] group InitZRTP accepted: layout={}, relay={server}, accepted_relays={}, public_present={}",
                    layout.name(),
                    attempt.accepted.len(),
                    public_present
                );
                media_debug(&format!(
                    "init-accepted layout={} accepted_relays={}",
                    layout.name(),
                    attempt.accepted.len()
                ));
                return Ok(Some(server));
            }

            if attempt.responded.is_empty() {
                // A silent relay is a network/route failure, not evidence that
                // another speculative payload layout will be accepted.
                *self.params.lock().map_err(|e| e.to_string())? = Some(params);
                return Ok(None);
            }
            crate::zcall_log!(
                "[zcall-media] group InitZRTP layout {} refused by {}/{} server(s)",
                layout.name(),
                attempt.responded.len(),
                servers.iter().copied().collect::<HashSet<_>>().len()
            );
        }

        *self.selected_server.lock().map_err(|e| e.to_string())? = None;
        *self.ring_servers.lock().map_err(|e| e.to_string())? = Vec::new();
        *self.public_addr.lock().map_err(|e| e.to_string())? = None;
        crate::zcall_log!(
            "[zcall-media] group InitZRTP exhausted all layouts; no relay accepted across {} candidate(s)",
            servers.len()
        );
        *self.params.lock().map_err(|e| e.to_string())? = Some(params);
        Ok(None)
    }

    fn log_group_video_plan(&self) -> Option<GroupVideoPlan> {
        let plan = self
            .group_video_plan
            .lock()
            .ok()
            .and_then(|plan| plan.clone());
        media_debug(&format!(
            "group-video-plan sfu_id={:?} sfu_long={} encode={}x{}@{}fps send_layers={:?}",
            plan.as_ref().and_then(|plan| plan.sfu_id),
            plan.as_ref().is_some_and(|plan| plan.sfu_long),
            plan.as_ref().map_or(0, |plan| plan.encode.width),
            plan.as_ref().map_or(0, |plan| plan.encode.height),
            plan.as_ref().map_or(0, |plan| plan.encode.fps),
            plan.as_ref().map_or_default(|plan| {
                plan.send.iter().map(|layer| layer.id).collect::<Vec<_>>()
            })
        ));
        plan
    }

    fn log_group_init_config(
        params: &MediaSessionParams,
        servers: &[SocketAddr],
        group_key: &str,
        plan: Option<&GroupVideoPlan>,
    ) {
        // These SFU flags affect the wire SRTP profile. Log scalar metadata only.
        let config_scalar = |name: &str| {
            params.video_config.get(name).map_or_else(
                || "missing".to_string(),
                |value| match value {
                    Value::Null => "null".to_string(),
                    Value::Bool(value) => value.to_string(),
                    Value::Number(value) => value.to_string(),
                    Value::String(value) => format!("string(len={})", value.len()),
                    Value::Array(_) => "array".to_string(),
                    Value::Object(_) => "object".to_string(),
                },
            )
        };
        media_debug(&format!(
            "group-config uid={} video_enabled={} srtp={} key_bytes={} srtp_mode={} srtp_no_seq={} audio_srtp_no_seq={} relay_candidates={} video_layers={}",
            params.uid,
            params.video_enabled,
            !group_key.is_empty(),
            group_key.len(),
            config_scalar("srtpMode"),
            config_scalar("srtpNoSeq"),
            config_scalar("audSrtpNoSeq"),
            servers.len(),
            plan.map_or(0, |plan| plan.layers.len())
        ));
    }

    fn configure_group_srtp_keys(
        &self,
        params: &MediaSessionParams,
        group_key: &str,
    ) -> Result<(), String> {
        let primary = if group_key.is_empty() {
            None
        } else {
            let master = master_from_sess_id(group_key.as_bytes())
                .map_err(|error| format!("invalid group srtpKey: {error}"))?;
            Some(
                session_keys(&master)
                    .map_err(|error| format!("failed to derive group SRTP keys: {error}"))?,
            )
        };
        let primary_present = primary.is_some();
        *self.keys.lock().map_err(|e| e.to_string())? = primary;

        // Some SFU receive paths use callSetting.session as a receive-only
        // candidate. A failed HMAC never falls through as decrypted media.
        let fallback = if params.sess_id.as_slice() == group_key.as_bytes() {
            None
        } else {
            master_from_sess_id(&params.sess_id)
                .ok()
                .and_then(|master| session_keys(&master).ok())
        };
        media_debug(&format!(
            "group-key-candidates primary={} fallback_session={} session={}",
            primary_present,
            fallback.is_some(),
            crate::logging::redact_bytes(&params.sess_id)
        ));
        *self.rx_fallback_keys.lock().map_err(|e| e.to_string())? = fallback;
        Ok(())
    }

    fn group_init_layouts() -> Result<(Vec<GroupInitLayout>, Option<String>), String> {
        let forced = std::env::var("ZCALL_GROUP_INIT_LAYOUT").ok();
        let mut layouts = Vec::new();
        if let Some(value) = forced.as_deref() {
            let layout = GroupInitLayout::parse(value)
                .ok_or_else(|| format!("unknown ZCALL_GROUP_INIT_LAYOUT: {value}"))?;
            layouts.push(layout);
        } else {
            let saved = std::env::var("ZCALL_LOG_DIR")
                .ok()
                .map(|directory| std::path::PathBuf::from(directory).join("group-init-layout"))
                .and_then(|path| std::fs::read_to_string(path).ok());
            if let Some(layout) = saved.as_deref().and_then(GroupInitLayout::parse) {
                layouts.push(layout);
            }
            for layout in GroupInitLayout::ALL {
                if !layouts.contains(&layout) {
                    layouts.push(layout);
                }
            }
        }
        Ok((layouts, forced))
    }

    fn save_group_init_layout(layout: GroupInitLayout) {
        if let Ok(directory) = std::env::var("ZCALL_LOG_DIR") {
            let path = std::path::PathBuf::from(directory);
            let _ = std::fs::create_dir_all(&path);
            let _ = std::fs::write(path.join("group-init-layout"), layout.name());
        }
    }

    fn send_group_init_layout(
        &self,
        params: &MediaSessionParams,
        servers: &[SocketAddr],
        layout: GroupInitLayout,
        expected_cmd: u16,
    ) -> Result<GroupLayoutAttempt, String> {
        let packet = build_group_init_zrtp_packet(
            params.role == MediaRole::Caller,
            params.uid,
            &params.sess_id,
            params.call_id,
            params.host_call,
            params.video_enabled,
            layout,
        );
        let allowed: HashSet<SocketAddr> = servers.iter().copied().collect();
        let mut attempt = GroupLayoutAttempt::default();
        let mut buf = [0u8; 1500];
        let started = Instant::now();
        let max_wait = Duration::from_millis(3200);
        let mut retry = 0u8;
        let mut next_retry = Duration::from_millis(1000);
        while started.elapsed() < max_wait && attempt.responded.len() < allowed.len() {
            if retry == 0 || (retry < 3 && started.elapsed() >= next_retry) {
                for server in servers {
                    if !attempt.responded.contains(server) {
                        send_udp_logged(&self.socket, &packet, *server, "media datagram");
                    }
                }
                retry += 1;
                next_retry = Duration::from_millis(1000 * u64::from(retry));
            }
            match recv_from_normalized(&self.socket, &mut buf) {
                Ok((len, from)) => {
                    if !allowed.contains(&from) || attempt.responded.contains(&from) {
                        continue;
                    }
                    let Some(reply) = parse_server_reply(&buf[..len]) else {
                        continue;
                    };
                    if reply.cmd != expected_cmd {
                        continue;
                    }
                    attempt.responded.insert(from);
                    if reply.result == Some(0) {
                        if let Some(token) = reply.server_token {
                            attempt.accepted.push((from, token, reply.public_addr));
                        }
                    }
                }
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        || error.kind() == std::io::ErrorKind::TimedOut => {}
                Err(error) => return Err(format!("group ZRTP receive failed: {error}")),
            }
        }
        Ok(attempt)
    }

    pub fn media_timed_out(&self) -> bool {
        let params = self.params.lock().ok().and_then(|params| params.clone());
        let Some(params) = params else {
            return false;
        };
        if params.kind == MediaKind::Group
            || !params.send_udp
            || !self.running.load(Ordering::Acquire)
        {
            return false;
        }
        media_receive_timed_out(self.last_media_rx_ms.load(Ordering::Acquire), unix_now_ms())
    }

    /// The caller opens a receive-only transport as soon as the relay answers;
    /// the callee can then ring for most of a minute. Restart the silence
    /// timer when the call really connects, or that pre-answer time would look
    /// like a 20-second media outage and hang up the new call immediately.
    pub fn mark_media_connected(&self) {
        self.last_media_rx_ms
            .store(unix_now_ms(), Ordering::Release);
    }

    /// Milliseconds since the last authenticated media/RTCP activity.
    #[must_use]
    pub fn media_idle_ms(&self) -> u64 {
        unix_now_ms().saturating_sub(self.last_media_rx_ms.load(Ordering::Acquire))
    }

    #[cfg(test)]
    pub fn force_media_timeout_for_test(&self) {
        self.running.store(true, Ordering::Release);
        if let Ok(mut params) = self.params.lock() {
            *params = Some(MediaSessionParams {
                call_id: 1,
                host_call: 0,
                uid: 1,
                peer_uid: 2,
                sess_id: vec![0; 30],
                role: MediaRole::Caller,
                kind: MediaKind::OneToOne,
                send_udp: true,
                video_enabled: false,
                video_config: Value::Null,
                p2p_candidates: Vec::new(),
            });
        }
        self.last_media_rx_ms.store(
            unix_now_ms().saturating_sub(MEDIA_TIMEOUT_MS + 1_000),
            Ordering::Release,
        );
    }

    pub fn start(&self) {
        self.start_with_audio(true);
    }

    fn enable_audio_on_running(&self, audio_enabled: bool) {
        crate::zcall_log!(
            "[zcall-media] media session already running; audio_enabled={audio_enabled}"
        );
        if audio_enabled && !self.audio_enabled.swap(true, Ordering::AcqRel) {
            let (microphone, speaker) = self
                .devices
                .lock()
                .map_or_default(|devices| devices.clone());
            crate::zcall_log!(
                "[zcall-media] enabling audio hardware on running transport: mic={microphone:?}, speaker={speaker:?}"
            );
            probe_audio_hardware(speaker.as_deref(), microphone.as_deref());
        }
    }

    fn log_media_start(&self, session: Option<&MediaSessionParams>, audio_enabled: bool) {
        let (microphone, speaker) = self
            .devices
            .lock()
            .map_or_default(|devices| devices.clone());
        let selected = self.selected_server.lock().ok().and_then(|server| *server);
        let local_addr = self.socket.local_addr().map_or_else(
            |error| format!("unknown ({error})"),
            |addr| addr.to_string(),
        );
        crate::zcall_log!(
            "[zcall-media] media session starting: call={:?}, kind={:?}, role={:?}, local={local_addr}, relay={}, audio_enabled={audio_enabled}, muted={}, speaker_off={}, mic={}, speaker={}, video={}, p2p_candidates={}",
            session.map(|params| params.call_id),
            session.map(|params| params.kind),
            session.map(|params| params.role),
            selected.map_or_else(|| "none".to_string(), |(addr, _)| addr.to_string()),
            self.muted.load(Ordering::Relaxed),
            self.speaker_off.load(Ordering::Relaxed),
            microphone.as_deref().unwrap_or("default"),
            speaker.as_deref().unwrap_or("default"),
            session.is_some_and(|params| params.video_enabled),
            session.map_or(0, |params| params.p2p_candidates.len())
        );
        if audio_enabled {
            probe_audio_hardware(speaker.as_deref(), microphone.as_deref());
        }
    }

    /// Start the packet transport without opening hardware audio devices.
    /// Used by transport-only tests and diagnostics; production calls use
    /// `start()`, which enables capture, decode and playback.
    pub fn start_with_audio(&self, audio_enabled: bool) {
        self.ring_ping_running.store(false, Ordering::SeqCst);
        self.finish_ring_selection();
        let session = self.params.lock().ok().and_then(|params| params.clone());
        let send_udp = session.as_ref().is_some_and(|params| params.send_udp);
        if !send_udp {
            crate::zcall_log!(
                "[zcall-media] start skipped: session is signaling-only or not prepared"
            );
            return;
        }
        if self.running.swap(true, Ordering::SeqCst) {
            self.enable_audio_on_running(audio_enabled);
            return;
        }
        self.audio_enabled.store(audio_enabled, Ordering::Release);
        self.last_media_rx_ms
            .store(unix_now_ms(), Ordering::Release);

        self.log_media_start(session.as_ref(), audio_enabled);

        let muted = self.muted.clone();
        let speaker_off = self.speaker_off.clone();
        let running = self.running.clone();
        let socket = self.socket.clone();
        let selected_server = self.selected_server.clone();
        let keys = self.keys.clone();
        let params = self.params.clone();
        let last_ping = self.last_ping.clone();
        let tx_group_plan = self.group_video_plan.clone();
        let tx_group_wanted = self.group_video_wanted.clone();
        let tx_group_control_seq = self.group_control_seq.clone();
        let (apm, far_active) = Self::create_audio_processing(&params);
        spawn_p2p_bind_worker(
            self.params.lock().ok().and_then(|params| params.clone()),
            socket.clone(),
            running.clone(),
            self.p2p_path.clone(),
            self.p2p_enabled.clone(),
            self.p2p_seq.clone(),
        );

        let (jitter_buffer, group_audio) =
            self.spawn_audio_playout(&running, &params, speaker_off, apm.as_ref(), &far_active);

        self.spawn_receive_worker(ReceiveWorkerSetup {
            running: running.clone(),
            socket: socket.clone(),
            keys: keys.clone(),
            selected_server: selected_server.clone(),
            params: params.clone(),
            jitter_buffer: jitter_buffer.clone(),
            group_audio: group_audio.clone(),
        });

        // Audio recording & transmit thread
        let audio_config = self
            .params
            .lock()
            .ok()
            .and_then(|params| params.as_ref().map(|params| params.video_config.clone()))
            .unwrap_or(Value::Null);
        let tx_agc_enabled = audio_config
            .get("audioGainControl")
            .is_none_or(|value| value_as_number(value) != 0.0);
        let tx_opus = crate::audio::codec::options_from_config(&audio_config);
        let resources = AudioTransmitResources {
            tx_running: running,
            tx_audio_packets: self.tx_audio_packets.clone(),
            tx_socket: socket,
            tx_keys: keys,
            tx_params: params,
            tx_selected: selected_server,
            tx_muted: muted,
            tx_twcc: self.twcc_seq.clone(),
            tx_devices: self.devices.clone(),
            tx_device_generation: self.device_generation.clone(),
            tx_rtcp: self.rtcp.clone(),
            tx_p2p_path: self.p2p_path.clone(),
            tx_rate: self.send_rate.clone(),
            tx_last_video: self.last_video_sent_ms.clone(),
            tx_pending_profile: self.pending_video_profile.clone(),
            tx_apm: apm,
            tx_far_active: far_active,
            tx_mic_volume: self.mic_volume.clone(),
            tx_mic_volume_dirty: self.mic_volume_dirty.clone(),
            tx_mic_manual: self.mic_manual.clone(),
            tx_agc_enabled,
            tx_opus,
            tx_pending_mic_volume: self.pending_mic_volume.clone(),
            tx_mic_level: self.mic_level.clone(),
            tx_mic_level_dirty: self.mic_level_dirty.clone(),
            tx_audio_enabled: self.audio_enabled.clone(),
            tx_media_events: self.group_events.clone(),
            last_ping,
            tx_group_plan,
            tx_group_wanted,
            tx_group_control_seq,
        };
        crate::zcall_log!(
            "[zcall-media] media workers started: receive, audio transmit, playout, p2p bind"
        );
        thread::spawn(move || AudioTransmitWorker::new(resources).run());
    }

    fn create_audio_processing(
        params: &Arc<Mutex<Option<MediaSessionParams>>>,
    ) -> (Option<Arc<Apm>>, Arc<AtomicBool>) {
        let audio_config = params
            .lock()
            .ok()
            .and_then(|params| params.as_ref().map(|params| params.video_config.clone()))
            .unwrap_or(Value::Null);
        let far_active = Arc::new(AtomicBool::new(false));
        let aec_enabled = audio_config
            .get("audioEchoCancellation")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let ns_enabled = audio_config
            .get("audioNoiseSuppression")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let hpf_enabled = audio_config
            .get("audioHighPassFilter")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let apm = match Apm::new(
            SAMPLE_RATE.cast_signed(),
            1,
            aec_enabled,
            ns_enabled,
            hpf_enabled,
        ) {
            Ok(apm) => {
                crate::zcall_log!(
                    "[zcall-media] Sonora audio processing enabled: AEC={aec_enabled} NS={ns_enabled} HPF={hpf_enabled}"
                );
                Some(Arc::new(apm))
            }
            Err(error) => {
                crate::zcall_log!("[zcall-media] Sonora audio processing unavailable: {error}");
                None
            }
        };
        (apm, far_active)
    }

    fn spawn_audio_playout(
        &self,
        running: &Arc<AtomicBool>,
        params: &Arc<Mutex<Option<MediaSessionParams>>>,
        speaker_off: Arc<AtomicBool>,
        apm: Option<&Arc<Apm>>,
        far_active: &Arc<AtomicBool>,
    ) -> (
        Option<Arc<Mutex<JitterBuffer>>>,
        Arc<Mutex<GroupAudioMixer>>,
    ) {
        let params_for_playout = params.clone();
        let jitter_depth = params
            .lock()
            .ok()
            .and_then(|params| {
                params
                    .as_ref()
                    .map(|params| crate::audio::jitter::jitter_depth_frames(&params.video_config))
            })
            .unwrap_or(10);
        let jitter_buffer = match JitterBuffer::new(SAMPLE_RATE.cast_signed(), 1, jitter_depth) {
            Ok(mut buffer) => {
                buffer.set_min_target(3);
                Some(Arc::new(Mutex::new(buffer)))
            }
            Err(error) => {
                crate::zcall_log!("[zcall-media] audio jitter buffer unavailable: {error}");
                None
            }
        };
        let group_audio = Arc::new(Mutex::new(GroupAudioMixer::new()));
        spawn_playout_worker(PlayoutWorker {
            running: running.clone(),
            audio_enabled: self.audio_enabled.clone(),
            devices: self.devices.clone(),
            device_generation: self.device_generation.clone(),
            speaker_off,
            params: params_for_playout,
            jitter_buffer: jitter_buffer.clone(),
            group_audio: group_audio.clone(),
            apm: apm.cloned(),
            far_active: far_active.clone(),
            mic_volume: self.mic_volume.clone(),
            media_events: self.group_events.clone(),
        });

        (jitter_buffer, group_audio)
    }

    fn spawn_receive_worker(&self, setup: ReceiveWorkerSetup) {
        let worker = self.build_receive_worker(setup);
        Self::spawn_receive_thread(worker);
    }

    fn build_receive_worker(&self, setup: ReceiveWorkerSetup) -> ReceiveWorker {
        let ReceiveWorkerSetup {
            running,
            socket,
            keys,
            selected_server,
            params,
            jitter_buffer,
            group_audio,
        } = setup;
        // UDP receive thread: authenticate/depacketize and queue audio. Playback
        // is intentionally independent and follows the hardware clock.
        ReceiveWorker {
            rx_running: running,
            rx_audio_packets: self.rx_audio_packets.clone(),
            rx_socket: socket,
            rx_keys: keys,
            rx_fallback_keys: self.rx_fallback_keys.clone(),
            rx_selected: selected_server,
            video_frames: self.video_frames.clone(),
            rx_params: params,
            rx_rtcp: self.rtcp.clone(),
            rx_nack: self.nack.clone(),
            rx_keyframe_request: self.local_keyframe_request.clone(),
            rx_p2p_path: self.p2p_path.clone(),
            rx_p2p_enabled: self.p2p_enabled.clone(),
            rx_video_history: self.video_history.clone(),
            rx_group_events: self.group_events.clone(),
            rx_share_peer: self.share_peer.clone(),
            rx_remote_share_uid: self.remote_share_uid.clone(),
            rx_send_rate: self.send_rate.clone(),
            rx_last_media_rx_ms: self.last_media_rx_ms.clone(),
            rx_audio_enabled: self.audio_enabled.clone(),
            rx_tx_audio_packets: self.tx_audio_packets.clone(),
            rx_last_video_sent_ms: self.last_video_sent_ms.clone(),
            rx_tx_video_packets: self.tx_video_packets.clone(),
            rx_jitter_buffer: jitter_buffer,
            rx_group_audio: group_audio,
            video_assemblers: HashMap::new(),
            audio_roc: RocTracker::default(),
            video_rocs: HashMap::new(),
            last_video_pli: HashMap::new(),
            audio_dedup: AudioDeduplicator::new(256),
            member_audio_seen: HashSet::new(),
            member_speaking: HashMap::new(),
            last_audio_rx: Instant::now(),
            last_p2p_rx: None,
            last_recovery: Instant::now().checked_sub(Duration::from_secs(3)).unwrap(),
            local_ip_sig: local_ip_signature(),
            next_network_check: Instant::now() + Duration::from_millis(250),
            change_address_retries: VecDeque::new(),
            change_addr_seq: 0,
            relay_audio_streak: 0,
            rx_audio_second: 0,
            early_audio_rx_count: 0,
            group_rx_audio_packets: 0,
            group_rx_video_packets: 0,
            group_rx_audio_decoded: 0,
            group_rx_video_decoded: 0,
            group_rx_audio_bad: 0,
            group_rx_video_bad: 0,
            rx_video_packets: 0,
            rx_video_decoded: 0,
            rx_video_bad: 0,
            rx_video_first: 0,
            group_rx_other_host: 0,
            group_rx_alt_port: 0,
            group_rx_last_summary: Instant::now(),
            group_rx_audio_first: 0,
            group_rx_video_first: 0,
            group_audio_srtp_profile: None,
            group_video_srtp_profile: None,
            group_audio_srtp_profile_discovery_attempts: 0,
            group_video_srtp_profile_discovery_attempts: 0,
            summary_prev_audio: 0,
            summary_prev_video: 0,
            summary_prev_decoded_video: 0,
            summary_prev_tx_audio: 0,
            summary_prev_tx_video: 0,
            last_loss: None,
            last_jitter: None,
            video_frame_reported: false,
            audio_auth: AudioAuthDiagnostics::default(),
            video_auth: VideoAuthDiagnostics::default(),
            rtcp_loss_high: false,
            network_notice: None,
        }
    }

    fn spawn_receive_thread(worker: ReceiveWorker) {
        thread::spawn(move || {
            crate::zcall_debug!(
                "[zcall-media] receive worker entering loop (socket={:?})",
                worker.rx_socket.local_addr()
            );
            worker.run();
            crate::zcall_log!("[zcall-media] receive worker exited");
        });
    }

    fn finish_ring_selection(&self) {
        let servers = self
            .ring_servers
            .lock()
            .map_or_default(|mut servers| std::mem::take(&mut *servers));
        if servers.is_empty() {
            return;
        }
        let params = self.params.lock().ok().and_then(|params| params.clone());
        let selected = self.selected_server.lock().ok().and_then(|server| *server);
        let Some(params) = params else {
            return;
        };
        for (server, token) in servers {
            let packet = if selected == Some((server, token)) {
                if params.kind == MediaKind::Group {
                    // The group SFU expects its dedicated ZaviPing control
                    // message immediately after InitZRTP. The legacy
                    // _sendPing() never used the one-to-one PING command here.
                    let camera_enabled =
                        !std::env::var("ZCALL_GROUP_CAMERA").is_ok_and(|value| value == "0");
                    let video_on = group_camera_advertised(params.video_enabled, camera_enabled);
                    let seq = next_group_control_sequence(&self.group_control_seq);
                    build_zavi_ping_packet(params.uid, token, seq, &params.sess_id, video_on)
                } else {
                    build_ping_packet(params.uid, token, 0, &params.sess_id)
                }
            } else {
                build_end_call_packet(params.uid, token, 0, params.call_id)
            };
            send_udp_logged(&self.socket, &packet, server, "media datagram");
        }
        let selected_is_some = selected.is_some();
        crate::zcall_log!(
            "[zcall-media] ring selection finished: selected_relay={}, active={selected_is_some}, kind={:?}",
            selected.map_or_else(|| "none".to_string(), |(addr, _)| addr.to_string()),
            params.kind
        );
        if params.kind == MediaKind::Group {
            if let Ok(mut last_ping) = self.last_ping.lock() {
                *last_ping = Instant::now();
            }
            media_debug("initial-keepalive type=zavi-ping");
        }
    }

    fn start_ring_ping(&self) {
        self.start_ring_ping_with_interval(ring_ping_interval());
    }

    fn start_ring_ping_with_interval(&self, interval: Duration) {
        let candidates = self
            .ring_servers
            .lock()
            .map_or_default(|servers| servers.clone());
        if candidates.is_empty() {
            return;
        }
        crate::zcall_log!(
            "[zcall-media] ring ping started for {} candidate(s) every {:?}",
            candidates.len(),
            interval
        );
        self.ring_ping_running.store(true, Ordering::SeqCst);
        let active = self.ring_ping_running.clone();
        let socket = self.socket.clone();
        let params = self.params.clone();
        thread::spawn(move || {
            let mut seq = 0u32;
            while active.load(Ordering::Acquire) {
                thread::sleep(interval);
                if !active.load(Ordering::Acquire) {
                    break;
                }
                let Some((uid, sess_id)) = params.lock().ok().and_then(|params| {
                    params
                        .as_ref()
                        .map(|params| (params.uid, params.sess_id.clone()))
                }) else {
                    continue;
                };
                for (server, token) in &candidates {
                    let packet = build_ping_packet(uid, *token, seq, &sess_id);
                    send_udp_logged(&socket, &packet, *server, "media datagram");
                }
                seq = seq.wrapping_add(1);
            }
        });
    }

    pub fn public_address(&self) -> Option<String> {
        self.public_addr.lock().ok().and_then(|addr| addr.clone())
    }

    pub fn note_debug_event(&self, message: &str) {
        media_debug(message);
    }

    /// Send one encoded H.264 Annex-B frame through the active relay. Group
    /// calls use the SFU RTP extension and plain RTP when the negotiated group
    /// session has no SRTP key, matching the existing Zalo group transport.
    fn send_video_chunks(&self, context: VideoTxContext<'_>) -> Result<usize, String> {
        let VideoTxContext {
            params,
            server,
            token,
            keys,
            group_plain,
            group_video_no_seq,
            plan,
            chunks,
            key,
            state,
        } = context;
        let started = *state.started_at.get_or_insert_with(Instant::now);
        let timestamp = started.elapsed().as_millis().saturating_mul(90) as u32;
        let capture_ms = unix_now_ms();
        let payload_type = if key { VIDEO_PT_KEY } else { VIDEO_PT_INTER };
        let mut sent = 0usize;

        for (index, chunk) in chunks.iter().enumerate() {
            if index > 0 && index % 4 == 0 {
                thread::sleep(Duration::from_millis(1));
            }
            let seq = state.seq;
            let twcc = self.twcc_seq.fetch_add(1, Ordering::Relaxed);
            if let Ok(mut controller) = self.send_rate.lock() {
                if let Some(controller) = controller.as_mut() {
                    controller.on_sent(twcc, capture_ms);
                }
            }
            let header = build_video_rtp_header(
                VideoHeaderContext {
                    params,
                    plan,
                    payload_type,
                    capture_ms,
                },
                seq,
                timestamp,
                twcc,
                index + 1 == chunks.len(),
                &mut state.layer_seq,
            );
            let packet_payload = Self::protect_video_packet(VideoProtection {
                header: &header,
                chunk,
                keys,
                params,
                group_plain,
                group_video_no_seq,
                seq,
                roc: state.roc,
            });
            if let Ok(mut history) = self.video_history.lock() {
                history.push_back((seq, packet_payload.clone()));
                while history.len() > 512 {
                    history.pop_front();
                }
            }
            self.send_video_packet(&packet_payload, token, server, params, key, capture_ms)?;
            sent += 1;

            state.seq = state.seq.wrapping_add(1);
            if state.seq == 0 {
                state.roc = state.roc.wrapping_add(1);
            }
        }
        Self::update_video_tx_summary(state, plan, chunks, key, params.kind);
        Ok(sent)
    }

    fn protect_video_packet(context: VideoProtection<'_>) -> Vec<u8> {
        let VideoProtection {
            header,
            chunk,
            keys,
            params,
            group_plain,
            group_video_no_seq,
            seq,
            roc,
        } = context;
        if group_plain {
            let mut payload = header.to_vec();
            payload.extend_from_slice(chunk);
            payload
        } else if group_video_no_seq {
            protect_rtp_no_seq(
                header,
                chunk,
                keys.expect("SRTP keys required for encrypted group video"),
                params.uid,
            )
        } else {
            protect_rtp(
                header,
                chunk,
                keys.expect("SRTP keys required for encrypted video"),
                seq,
                params.uid,
                roc,
            )
        }
    }

    fn send_video_packet(
        &self,
        packet_payload: &[u8],
        token: u32,
        server: SocketAddr,
        params: &MediaSessionParams,
        key: bool,
        capture_ms: u64,
    ) -> Result<(), String> {
        let packet = wrap_media_packet(msg_types::VIDEO_RTP, token, packet_payload);
        self.socket
            .send_to(&packet, server)
            .map_err(|err| format!("video RTP send failed: {err}"))?;
        self.last_video_sent_ms.store(capture_ms, Ordering::Relaxed);
        let video_packet_count = self.tx_video_packets.fetch_add(1, Ordering::Relaxed) + 1;
        if video_packet_count == 1 {
            media_debug(&format!(
                "tx-video-first mode={} key={} rtp_bytes={} packet_type={}",
                if params.kind == MediaKind::Group {
                    "group"
                } else {
                    "one-to-one"
                },
                key,
                packet_payload.len(),
                msg_types::VIDEO_RTP
            ));
        }
        if params.kind != MediaKind::Group {
            if let Some(peer) = self.p2p_path.lock().ok().and_then(|path| *path) {
                let direct = p2p::wrap(
                    params.role == MediaRole::Callee,
                    params.call_id,
                    p2p::VIDEO,
                    packet_payload,
                );
                send_udp_logged(&self.socket, &direct, peer, "media datagram");
            }
        }
        Ok(())
    }

    fn update_video_tx_summary(
        state: &mut VideoTxState,
        plan: Option<&GroupVideoPlan>,
        chunks: &[Vec<u8>],
        key: bool,
        kind: MediaKind,
    ) {
        let frame_bytes: usize = chunks.iter().map(Vec::len).sum();
        state.frames = state.frames.saturating_add(1);
        state.bytes = state.bytes.saturating_add(frame_bytes as u64);
        if key {
            state.keyframes = state.keyframes.saturating_add(1);
        }
        let report_due = state
            .last_summary
            .is_none_or(|last| last.elapsed() >= Duration::from_secs(5));
        if !report_due {
            return;
        }
        let seconds = state
            .last_summary
            .map_or(5.0, |last| last.elapsed().as_secs_f64().max(0.001));
        let (width, height, fps) = plan.map_or((0, 0, 0), |plan| {
            (plan.encode.width, plan.encode.height, plan.encode.fps)
        });
        crate::zcall_log!(
            "[zcall-media] video tx: frames={} (+{:.1}/s), keyframes={}, bytes={}, send_rate={:.0} kbps, mode={:?}, key={}, layer={}x{}@{}fps, chunks={}",
            state.frames,
            counter_f64(state.frames) / seconds,
            state.keyframes,
            state.bytes,
            counter_f64(u64::try_from(frame_bytes).unwrap_or(u64::MAX)) * 8.0
                / seconds
                / 1000.0,
            kind,
            key,
            width,
            height,
            fps,
            chunks.len()
        );
        state.last_summary = Some(Instant::now());
    }

    #[must_use]
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    pub fn send_video_frame(&self, key: bool, annex_b: &[u8]) -> Result<usize, String> {
        if !self.running.load(Ordering::Relaxed) || annex_b.is_empty() {
            if key && !annex_b.is_empty() {
                media_debug("video keyframe dropped: media backend is not running");
            }
            return Ok(0);
        }
        let params_guard = self.params.lock().map_err(|e| e.to_string())?;
        let params = params_guard.as_ref().ok_or("no active media session")?;
        if params.kind == MediaKind::Group {
            if !self.group_camera.load(Ordering::Acquire) {
                if key {
                    media_debug("group video keyframe dropped: camera is off");
                }
                return Ok(0);
            }
        } else if !params.video_enabled {
            if key {
                media_debug("video keyframe dropped: media session video_enabled=false");
            }
            return Ok(0);
        }
        let (server, token) = self
            .selected_server
            .lock()
            .map_err(|e| e.to_string())?
            .ok_or("no selected media relay")?;
        let keys_guard = self.keys.lock().map_err(|e| e.to_string())?;
        let keys = keys_guard.as_ref();
        let group_plain = params.kind == MediaKind::Group
            && keys.is_none()
            && !std::env::var("ZCALL_GROUP_CAMERA").is_ok_and(|value| value == "0");
        if keys.is_none() && !group_plain {
            if key {
                media_debug("video keyframe dropped: SRTP keys are not ready");
            }
            return Ok(0);
        }
        let plan = if params.kind == MediaKind::Group {
            self.group_video_plan
                .lock()
                .map_err(|e| e.to_string())?
                .clone()
        } else {
            None
        };
        let chunks = packetize_frame(annex_b, 1068);
        let mut state = self.video_tx.lock().map_err(|e| e.to_string())?;
        if !key && !state.key_sent {
            crate::zcall_debug!(
                "[zcall-media] dropping inter-frame before the first local keyframe ({} bytes)",
                annex_b.len()
            );
            self.local_keyframe_request.store(true, Ordering::Release);
            return Ok(0);
        }
        if key && !state.key_sent {
            crate::zcall_log!(
                "[zcall-media] first local video keyframe ready: {} bytes, {} RTP chunk(s), mode={:?}, encrypted={}, relay={}",
                annex_b.len(),
                chunks.len(),
                params.kind,
                keys.is_some(),
                server
            );
        }
        if key {
            state.key_sent = true;
        }
        self.send_video_chunks(VideoTxContext {
            params,
            server,
            token,
            keys,
            group_plain,
            group_video_no_seq: params.group_video_no_seq(),
            plan: plan.as_ref(),
            chunks: &chunks,
            key,
            state: &mut state,
        })
    }

    pub fn video_profile(&self) -> Option<VideoProfile> {
        if let Some(plan) = self
            .group_video_plan
            .lock()
            .ok()
            .and_then(|plan| plan.clone())
        {
            return Some(VideoProfile {
                rung: plan.start as u32 + 1,
                width: plan.encode.width,
                height: plan.encode.height,
                fps: plan.encode.fps,
                bitrate: plan.encode.bitrate,
                keyframe_interval_ms: plan.encode.keyframe_interval_ms,
            });
        }
        self.send_rate
            .lock()
            .ok()
            .and_then(|controller| controller.as_ref().map(SendRateController::profile))
    }

    /// Update the local group-camera bit carried in InitZRTP/ZaviPing.
    pub fn set_group_camera(&self, on: bool) -> Result<(), String> {
        crate::zcall_log!("[zcall-media] group camera advertised -> {on}");
        self.group_camera.store(on, Ordering::Release);
        let changed = {
            let mut params = self.params.lock().map_err(|e| e.to_string())?;
            let Some(params) = params.as_mut() else {
                return Ok(());
            };
            if params.kind != MediaKind::Group || params.video_enabled == on {
                false
            } else {
                params.video_enabled = on;
                true
            }
        };
        if changed {
            if on {
                // An audio group call has no video rate controller when the
                // user turns the camera on later. Start pacing/adaptation now.
                let rate_params = self
                    .params
                    .lock()
                    .map_err(|e| e.to_string())?
                    .as_ref()
                    .map(|params| (params.video_config.clone(), params.uid));
                if let Some((config, uid)) = rate_params {
                    let mut controller = self.send_rate.lock().map_err(|e| e.to_string())?;
                    if controller.is_none() {
                        *controller = Some(SendRateController::new(&config, uid));
                    }
                }
            }
            // The periodic ZaviPing is up to six seconds away. Tell the SFU
            // immediately when the group camera bit changes, especially when
            // returning from screen share or joining with the camera live.
            self.refresh_group_camera()?;
        }
        Ok(())
    }

    /// Send a `ZaviPing` with the current group camera bit without waiting for
    /// the periodic keepalive tick.
    pub fn refresh_group_camera(&self) -> Result<(), String> {
        crate::zcall_debug!("[zcall-media] refreshing group camera transport state");
        if !self.running.load(Ordering::Relaxed) {
            return Ok(());
        }
        let params = self
            .params
            .lock()
            .map_err(|e| e.to_string())?
            .clone()
            .ok_or("no active media session")?;
        if params.kind != MediaKind::Group {
            return Ok(());
        }
        let Some((server, token)) = *self.selected_server.lock().map_err(|e| e.to_string())? else {
            return Ok(());
        };
        let group_camera_enabled =
            !std::env::var("ZCALL_GROUP_CAMERA").is_ok_and(|value| value == "0");
        let ping_video_on = group_camera_advertised(params.video_enabled, group_camera_enabled);
        let seq = next_group_control_sequence(&self.group_control_seq);
        let packet = build_zavi_ping_packet(params.uid, token, seq, &params.sess_id, ping_video_on);
        self.socket
            .send_to(&packet, server)
            .map_err(|error| format!("group ZaviPing send failed: {error}"))?;
        media_debug(&format!(
            "group camera ping seq={seq} video_on={ping_video_on}"
        ));
        Ok(())
    }

    /// Announce the local SFU layer that this process is actually encoding.
    pub fn send_group_video_quality_config(&self) -> Result<bool, String> {
        crate::zcall_debug!("[zcall-media] sending group video quality config");
        let params = self
            .params
            .lock()
            .map_err(|e| e.to_string())?
            .clone()
            .ok_or("no active media session")?;
        if params.kind != MediaKind::Group {
            return Ok(false);
        }
        let Some(plan) = self
            .group_video_plan
            .lock()
            .map_err(|e| e.to_string())?
            .clone()
        else {
            return Ok(false);
        };
        if plan.send.is_empty() {
            return Ok(false);
        }
        let Some((server, token)) = *self.selected_server.lock().map_err(|e| e.to_string())? else {
            return Ok(false);
        };
        let seq = next_group_control_sequence(&self.group_control_seq);
        let packet = build_group_video_quality_config(params.uid, token, seq, &plan.send);
        self.socket
            .send_to(&packet, server)
            .map_err(|error| format!("group VidQualConfig send failed: {error}"))?;
        Ok(true)
    }

    /// Request one remote member's SFU video layer.
    pub fn request_group_video(&self, uid: u32) -> Result<bool, String> {
        let params = self
            .params
            .lock()
            .map_err(|e| e.to_string())?
            .clone()
            .ok_or("no active media session")?;
        if params.kind != MediaKind::Group || uid == 0 || uid == params.uid {
            return Ok(false);
        }
        let width = self
            .group_video_render_width
            .lock()
            .map_err(|e| e.to_string())?
            .get(&uid)
            .copied()
            .unwrap_or(0);
        let quality_id = if std::env::var("ZCALL_GROUP_QUALITY").is_ok_and(|value| value == "0") {
            0xff
        } else if std::env::var("ZCALL_SHARE_LOOPBACK").is_ok_and(|value| value == "1")
            && self
                .share_peer
                .lock()
                .ok()
                .and_then(|peer| peer.as_ref().map(|peer| peer.uid))
                == Some(uid)
        {
            0
        } else {
            self.group_video_plan
                .lock()
                .map_err(|e| e.to_string())?
                .as_ref()
                .map_or(0xff, |plan| select_group_video_quality(&plan.layers, width))
        };
        {
            let mut wanted = self.group_video_wanted.lock().map_err(|e| e.to_string())?;
            if wanted.get(&uid) == Some(&quality_id) {
                return Ok(false);
            }
            wanted.insert(uid, quality_id);
        }
        let Some((server, token)) = *self.selected_server.lock().map_err(|e| e.to_string())? else {
            return Ok(false);
        };
        let seq = next_group_control_sequence(&self.group_control_seq);
        let packet = build_group_video_quality_request(
            params.uid,
            token,
            seq,
            &[GroupVideoQualityRequest { uid, quality_id }],
        );
        self.socket
            .send_to(&packet, server)
            .map_err(|error| format!("group VidQualReq send failed: {error}"))?;
        media_debug(&format!(
            "subscribe-video uid={uid} quality_id={quality_id}"
        ));
        Ok(true)
    }

    /// Track the current share SSRC so its plain RTP is not mistaken for SRTP.
    pub fn set_group_share_remote_uid(&self, share_uid: u32) {
        crate::zcall_log!("[zcall-media] remote group screen-share uid -> {share_uid}");
        self.remote_share_uid.store(share_uid, Ordering::Release);
    }

    /// Open the dedicated SFU peer used by group screen sharing.
    pub fn start_group_share(&self, share_uid: u32) -> Result<(), String> {
        crate::zcall_log!("[zcall-media] starting group screen-share peer for uid={share_uid}");
        if share_uid == 0 {
            return Err("invalid group share UID".into());
        }
        let (socket, server, params, init) = self.open_group_share_socket(share_uid)?;
        let (peer, active) = self.build_group_share_peer(&socket, server, share_uid, &params)?;
        *self.share_peer.lock().map_err(|e| e.to_string())? = Some(peer);
        self.spawn_group_share_worker(&socket, init, active)?;
        if std::env::var("ZCALL_SHARE_LOOPBACK").is_ok_and(|value| value == "1") {
            let _ = self.request_group_video(share_uid);
        }
        Ok(())
    }

    fn open_group_share_socket(
        &self,
        share_uid: u32,
    ) -> Result<(Arc<UdpSocket>, SocketAddr, MediaSessionParams, Vec<u8>), String> {
        let params = self
            .params
            .lock()
            .map_err(|e| e.to_string())?
            .clone()
            .ok_or("no active media session")?;
        if params.kind != MediaKind::Group
            || !params.send_udp
            || !self.running.load(Ordering::Acquire)
        {
            return Err("group screen share requires an active UDP group call".into());
        }
        let (server, _) = self
            .selected_server
            .lock()
            .map_err(|e| e.to_string())?
            .ok_or("no selected group SFU")?;
        self.stop_group_share();
        let socket = Arc::new(
            bind_media_udp().map_err(|error| format!("bind group share UDP socket: {error}"))?,
        );
        socket
            .set_nonblocking(true)
            .map_err(|error| format!("set group share socket nonblocking: {error}"))?;
        let init = build_share_init_zrtp_packet(share_uid, &params.sess_id);
        socket
            .send_to(&init, server)
            .map_err(|error| format!("send group share InitZRTP: {error}"))?;
        media_debug(&format!(
            "group share InitZRTP sent uid={share_uid} server={server}"
        ));
        Ok((socket, server, params, init))
    }

    fn build_group_share_peer(
        &self,
        socket: &Arc<UdpSocket>,
        server: SocketAddr,
        share_uid: u32,
        params: &MediaSessionParams,
    ) -> Result<(GroupSharePeer, Arc<AtomicBool>), String> {
        let active = Arc::new(AtomicBool::new(true));
        let plan = self
            .group_video_plan
            .lock()
            .map_err(|e| e.to_string())?
            .clone();
        let share_keys = self.keys.lock().map_err(|e| e.to_string())?.clone();
        let max_shr_screen_br = params
            .video_config
            .get("maxShrScreenBr")
            .and_then(Value::as_f64)
            .filter(|value| *value > 0.0)
            .unwrap_or(1500.0)
            .trunc() as u32;
        let (sfu_id, sfu_long) = plan
            .and_then(|plan| plan.sfu_id.map(|id| (id, plan.sfu_long)))
            .unwrap_or((12, false));
        let peer = GroupSharePeer {
            socket: socket.clone(),
            server,
            uid: share_uid,
            token: 0,
            sess_id: params.sess_id.clone(),
            keys: share_keys,
            transport: ShareTransportFlags {
                no_seq: params.group_video_no_seq(),
                sfu_long,
            },
            keyframes: ShareKeyFlags::default(),
            active: active.clone(),
            seq: (unix_now_ms() as u16) & 0x7fff,
            twcc_seq: 1,
            layer_seq: 0,
            control_seq: 0,
            started_at: None,
            timestamp_base: (unix_now_ms() as u32)
                .wrapping_mul(90)
                .wrapping_add(share_uid.rotate_left(7)),
            last_ping: Instant::now(),
            width: 0,
            height: 0,
            max_shr_screen_br,
            sfu_id,
            frames: 0,
            bytes: 0,
            last_report: Instant::now(),
            queue: VecDeque::new(),
        };
        Ok((peer, active))
    }

    fn spawn_group_share_worker(
        &self,
        socket: &Arc<UdpSocket>,
        init: Vec<u8>,
        active: Arc<AtomicBool>,
    ) -> Result<(), String> {
        let share_state = self.share_peer.clone();
        let share_events = self.group_events.clone();
        let running = self.running.clone();
        let worker_socket = socket.clone();
        thread::Builder::new()
            .name("zcall-group-share".into())
            .spawn(move || {
                group_share_worker(
                    &worker_socket,
                    &share_state,
                    &share_events,
                    &running,
                    &active,
                    &init,
                );
            })
            .map_err(|error| {
                self.stop_group_share();
                format!("spawn group share worker: {error}")
            })?;
        Ok(())
    }

    /// Stop only the share peer; the group camera/audio peer remains active.
    ///
    /// The share is a stream inside the group call, not a call of its own.
    /// Sending `END_CALL` here made the SFU close the member's media session,
    /// which also stopped camera forwarding after the first share stop.
    pub fn stop_group_share(&self) {
        crate::zcall_debug!("[zcall-media] stopping group screen-share peer");
        let peer = self.share_peer.lock().ok().and_then(|mut peer| peer.take());
        if let Some(mut peer) = peer {
            peer.active.store(false, Ordering::Release);
            peer.queue.clear();
        }
    }

    /// Queue one encoded screen frame on the share peer, never on the camera SSRC.
    pub fn send_group_share_frame(
        &self,
        key: bool,
        annex_b: &[u8],
        width: u32,
        height: u32,
    ) -> Result<usize, String> {
        if annex_b.is_empty() || width < 2 || height < 2 {
            return Ok(0);
        }
        let mut guard = self.share_peer.lock().map_err(|e| e.to_string())?;
        let Some(peer) = guard.as_mut() else {
            if key {
                media_debug("group video keyframe dropped: share peer is not initialized");
            }
            return Ok(0);
        };
        if peer.token == 0 {
            if key {
                media_debug("group video keyframe dropped: share peer token is not ready");
            }
            return Ok(0);
        }
        let width = width.min(u32::from(u16::MAX)) as u16;
        let height = height.min(u32::from(u16::MAX)) as u16;
        if peer.width != width || peer.height != height {
            crate::zcall_log!(
                "[zcall-media] group share resolution {}x{} -> {}x{}, key={}, token_present={}, sfu_id={}",
                peer.width,
                peer.height,
                width,
                height,
                key,
                peer.token != 0,
                peer.sfu_id
            );
            peer.width = width;
            peer.height = height;
            let layer = GroupVideoLayer {
                id: 0,
                bitrate_kbps: peer.max_shr_screen_br,
                width,
                height,
            };
            let packet =
                build_group_video_quality_config(peer.uid, peer.token, peer.control_seq, &[layer]);
            peer.control_seq = peer.control_seq.wrapping_add(1);
            send_udp_logged(&peer.socket, &packet, peer.server, "media datagram");
        }
        if !key && !peer.keyframes.key_sent {
            if !peer.keyframes.keyframe_requested {
                peer.keyframes.keyframe_requested = true;
                if let Ok(mut events) = self.group_events.lock() {
                    events.push_back(GroupMediaEvent::ShareKeyframeRequested);
                }
            }
            return Ok(0);
        }
        if key && !peer.keyframes.key_sent {
            crate::zcall_log!(
                "[zcall-media] first group-share keyframe ready: {} bytes, {} chunks, {}x{}",
                annex_b.len(),
                packetize_frame(annex_b, 1068).len(),
                width,
                height
            );
        }
        if key {
            peer.keyframes.key_sent = true;
            peer.keyframes.keyframe_requested = false;
        }
        let started = *peer.started_at.get_or_insert_with(Instant::now);
        let timestamp = peer
            .timestamp_base
            .wrapping_add(started.elapsed().as_millis().saturating_mul(90) as u32);
        let capture_ms = unix_now_ms();
        let chunks = packetize_frame(annex_b, 1068);
        for (index, chunk) in chunks.iter().enumerate() {
            peer.queue_chunk(key, chunk, index + 1 == chunks.len(), timestamp, capture_ms);
        }
        while peer.queue.len() > 512 {
            peer.queue.pop_front();
        }
        peer.frames = peer.frames.saturating_add(1);
        peer.bytes = peer.bytes.saturating_add(annex_b.len() as u64);
        peer.log_tx_report(key, width, height, annex_b.len());
        Ok(chunks.len())
    }

    /// Forget a previously requested subscriber so a restarted share with the
    /// same UID sends a fresh `VidQualReq`.
    pub fn forget_group_video(&self, uid: u32) {
        if let Ok(mut wanted) = self.group_video_wanted.lock() {
            wanted.remove(&uid);
        }
    }

    /// Re-evaluate a member's requested quality after its UI tile is resized.
    pub fn set_group_member_render_width(&self, uid: u32, width: u32) -> Result<bool, String> {
        if uid == 0 {
            return Ok(false);
        }
        self.group_video_render_width
            .lock()
            .map_err(|e| e.to_string())?
            .insert(uid, width);
        let already_receiving = self
            .group_video_wanted
            .lock()
            .map_err(|e| e.to_string())?
            .contains_key(&uid);
        if !already_receiving {
            return Ok(false);
        }
        self.request_group_video(uid)
    }

    pub fn take_video_profile_change(&self) -> Option<VideoProfile> {
        self.pending_video_profile
            .lock()
            .ok()
            .and_then(|mut profile| profile.take())
    }

    pub fn send_rate_totals(&self) -> Option<RateTotals> {
        self.send_rate
            .lock()
            .ok()
            .and_then(|controller| controller.as_ref().map(SendRateController::totals))
    }

    /// One-line rate/feedback summary for the call-finish log.
    #[must_use]
    pub fn rate_summary(&self) -> Option<String> {
        self.send_rate_totals().map(|totals| {
            format!(
                "twcc_pkts={} twcc_lost={} rr_blocks={} changes={} downs={} ups={} feedback_timeouts={}",
                totals.twcc_packets,
                totals.twcc_lost,
                totals.rr_blocks,
                totals.changes,
                totals.downs,
                totals.ups,
                totals.feedback_timeouts
            )
        })
    }

    /// Authenticated audio RTP packet totals, matching the legacy call-finish payload.
    pub fn stats(&self) -> (u64, u64) {
        (
            self.rx_audio_packets.load(Ordering::Acquire),
            self.tx_audio_packets.load(Ordering::Acquire),
        )
    }

    pub fn take_local_keyframe_request(&self) -> bool {
        self.local_keyframe_request.swap(false, Ordering::AcqRel)
    }

    pub fn request_peer_keyframe(&self, media_ssrc: Option<u32>) -> Result<bool, String> {
        crate::zcall_debug!("[zcall-media] UI requested peer keyframe (ssrc={media_ssrc:?})");
        let mut feedback = self.rtcp.lock().map_err(|error| error.to_string())?;
        let Some(feedback) = feedback.as_mut() else {
            return Ok(false);
        };
        let Some(peer_ssrc) = media_ssrc
            .filter(|ssrc| *ssrc != 0)
            .or_else(|| feedback.video.ssrc())
            .or_else(|| (feedback.peer_ssrc != 0).then_some(feedback.peer_ssrc))
        else {
            return Ok(false);
        };
        // Throttle per remote SSRC: a new group member's PLI must not be
        // dropped because another member was asked a moment ago.
        let now = Instant::now();
        {
            let mut last = self
                .last_peer_pli
                .lock()
                .map_err(|error| error.to_string())?;
            if last
                .get(&peer_ssrc)
                .is_some_and(|previous| now.duration_since(*previous) < Duration::from_secs(1))
            {
                return Ok(false);
            }
            last.insert(peer_ssrc, now);
        }
        let Some((server, token)) = *self
            .selected_server
            .lock()
            .map_err(|error| error.to_string())?
        else {
            return Ok(false);
        };
        let report = feedback.pli(peer_ssrc);
        let packet = wrap_media_packet(msg_types::VIDEO_FEC, token, &report);
        self.socket
            .send_to(&packet, server)
            .map_err(|error| format!("send RTCP PLI failed: {error}"))?;
        if let Some(peer) = self.p2p_path.lock().ok().and_then(|path| *path) {
            if let Some(params) = self.params.lock().ok().and_then(|params| params.clone()) {
                let direct = p2p::wrap(
                    params.role == MediaRole::Callee,
                    params.call_id,
                    p2p::VIDEO_RTCP,
                    &report,
                );
                send_udp_logged(&self.socket, &direct, peer, "media datagram");
            }
        }
        Ok(true)
    }

    pub fn drain_group_events(&self) -> Vec<GroupMediaEvent> {
        self.group_events
            .lock()
            .map_or_default(|mut events| events.drain(..).collect())
    }

    pub fn drain_video_frames(&self) -> Vec<VideoFrame> {
        // Frames are drained every engine tick; only the count is useful here.
        crate::zcall_trace!("[zcall-media] draining decoded video frames for the UI");
        let frames = self
            .video_frames
            .lock()
            .map_or_default(|mut queue| queue.drain(..).collect::<Vec<_>>());
        if !frames.is_empty()
            && !self
                .first_video_ui_drain_logged
                .swap(true, Ordering::AcqRel)
        {
            let frame = &frames[0];
            media_debug(&format!(
                "group-video-frame=sent-to-ui src={:?} key={} bytes={}",
                frame.src,
                frame.key,
                frame.data.len()
            ));
        }
        frames
    }

    pub fn set_p2p_candidates(&self, candidates: Vec<SocketAddr>) -> Result<(), String> {
        crate::zcall_debug!(
            "[zcall-media] installing {} P2P candidate(s): {:?}",
            candidates.len(),
            candidates
        );
        let mut params = self.params.lock().map_err(|error| error.to_string())?;
        let Some(params) = params.as_mut() else {
            return Err("cannot set P2P candidates before media preparation".into());
        };
        params.p2p_candidates = candidates;
        self.p2p_enabled
            .store(!params.p2p_candidates.is_empty(), Ordering::Release);
        Ok(())
    }

    pub fn p2p_candidates(&self, include_local: bool) -> Vec<serde_json::Value> {
        let mut candidates = Vec::new();
        if let Some(public) = self.public_address() {
            if let Some((ip, port)) = public.rsplit_once('|') {
                let ip = ip.trim_matches(['[', ']']);
                if port.parse::<u16>().is_ok() && ip.parse::<IpAddr>().is_ok() {
                    candidates.push(serde_json::json!({"ip":ip,"port":port,"type":1}));
                }
            }
        }
        if include_local {
            candidates.extend(self.local_candidates());
        }
        candidates
    }

    pub fn local_candidates(&self) -> Vec<serde_json::Value> {
        let port = self.socket.local_addr().map_or(0, |a| a.port());
        if port == 0 {
            return Vec::new();
        }
        local_ipv4_addresses()
            .into_iter()
            .map(|ip| serde_json::json!({"ip":ip.to_string(),"port":port,"type":0}))
            .chain(
                local_ipv6_addresses()
                    .into_iter()
                    .map(|ip| serde_json::json!({"ip":ip.to_string(),"port":port,"type":0})),
            )
            .collect()
    }

    pub fn set_mute(&self, muted: bool) {
        crate::zcall_log!("[zcall-media] microphone mute -> {muted}");
        self.muted.store(muted, Ordering::Relaxed);
    }

    pub fn set_speaker_off(&self, off: bool) {
        crate::zcall_log!("[zcall-media] speaker off -> {off}");
        self.speaker_off.store(off, Ordering::Relaxed);
    }

    /// User-selected hardware microphone volume; a manual adjustment disables
    /// automatic `ClipGuard` changes for the remainder of the call.
    pub fn set_mic_volume(&self, percent: u8) {
        let percent = percent.min(100);
        self.mic_manual.store(true, Ordering::Relaxed);
        if let Ok(mut pending) = self.pending_mic_volume.lock() {
            *pending = Some(percent);
        }
    }

    pub fn set_mic_auto_gain(&self, enabled: bool) {
        self.mic_manual.store(!enabled, Ordering::Release);
    }

    pub fn mic_auto_gain(&self) -> bool {
        !self.mic_manual.load(Ordering::Acquire)
    }

    pub fn mic_volume(&self) -> u8 {
        self.mic_volume.load(Ordering::Relaxed).min(100)
    }

    pub fn take_mic_volume_update(&self) -> Option<u8> {
        self.mic_volume_dirty
            .swap(false, Ordering::AcqRel)
            .then(|| self.mic_volume())
    }

    pub fn take_mic_level_update(&self) -> Option<u8> {
        self.mic_level_dirty
            .swap(false, Ordering::AcqRel)
            .then(|| self.mic_level.load(Ordering::Relaxed).min(127))
    }

    /// Active `PulseAudio` streams are reopened on their owning worker thread.
    /// The media session, SRTP state and jitter buffer are retained.
    pub fn set_device(&self, kind: &str, name: &str) {
        crate::zcall_log!("[zcall-media] device selection: {kind} -> {name:?}");
        if let Ok(mut devices) = self.devices.lock() {
            let selected = if name.is_empty() {
                None
            } else {
                Some(name.to_owned())
            };
            let slot = match kind {
                "mic" => &mut devices.0,
                "speaker" => &mut devices.1,
                _ => return,
            };
            if *slot != selected {
                *slot = selected;
                self.device_generation.fetch_add(1, Ordering::AcqRel);
            }
        }
    }

    pub fn selected_devices(&self) -> (Option<String>, Option<String>) {
        self.devices
            .lock()
            .map_or_default(|devices| devices.clone())
    }

    pub fn stop(&self) {
        crate::zcall_log!(
            "[zcall-media] stopping media session: running={}, audio_enabled={}, selected_relay={}, rx_audio={}, tx_audio={}",
            self.running.load(Ordering::Relaxed),
            self.audio_enabled.load(Ordering::Relaxed),
            self.selected_server
                .lock()
                .ok()
                .and_then(|server| *server)
                .map_or_else(|| "none".to_string(), |(addr, _)| addr.to_string()),
            self.rx_audio_packets.load(Ordering::Relaxed),
            self.tx_audio_packets.load(Ordering::Relaxed)
        );
        self.stop_group_share();
        self.ring_ping_running.store(false, Ordering::SeqCst);
        self.audio_enabled.store(false, Ordering::Release);
        self.running.store(false, Ordering::SeqCst);
        if let Ok(mut queue) = self.video_frames.lock() {
            queue.clear();
        }
        if let Ok(mut history) = self.video_history.lock() {
            history.clear();
        }
        if let Ok(mut state) = self.video_tx.lock() {
            *state = VideoTxState::default();
        }
        if let Ok(mut feedback) = self.rtcp.lock() {
            *feedback = None;
        }
        if let Ok(mut nack) = self.nack.lock() {
            nack.clear();
        }
        if let Ok(mut path) = self.p2p_path.lock() {
            *path = None;
        }
        self.p2p_enabled.store(false, Ordering::Release);
        if let Ok(mut controller) = self.send_rate.lock() {
            *controller = None;
        }
        if let Ok(mut pending) = self.pending_video_profile.lock() {
            *pending = None;
        }

        let params = self.params.lock().ok().and_then(|p| p.clone());
        let selected = self.selected_server.lock().ok().and_then(|s| *s);
        let pending = self
            .ring_servers
            .lock()
            .map_or_default(|mut servers| std::mem::take(&mut *servers));
        if let Some(params) = params.as_ref() {
            for (server, token) in pending {
                if selected != Some((server, token)) {
                    let end = build_end_call_packet(params.uid, token, 1, params.call_id);
                    send_udp_logged(&self.socket, &end, server, "media datagram");
                }
            }
        }
        if let (Some(params), Some((server, token))) = (params, selected) {
            if params.send_udp && token != 0 {
                let end_packet = build_end_call_packet(params.uid, token, 1, params.call_id);
                send_udp_logged(&self.socket, &end_packet, server, "media datagram");
            }
        }
        if let Ok(mut selected) = self.selected_server.lock() {
            *selected = None;
        }
        if let Ok(mut servers) = self.ring_servers.lock() {
            servers.clear();
        }
        if let Ok(mut public) = self.public_addr.lock() {
            *public = None;
        }
    }
}

#[cfg(test)]
#[path = "../tests/media/audio_dedup.rs"]
mod audio_dedup_tests;

#[cfg(test)]
#[path = "../tests/media/roc_recovery.rs"]
mod roc_recovery_tests;

#[cfg(test)]
#[path = "../tests/media/video_transport.rs"]
mod video_transport_tests;

#[cfg(test)]
#[path = "../tests/media/rx_timeout.rs"]
mod rx_timeout_tests;
