use super::*;

fn engine() -> EngineCore {
    EngineCore::new(false, false, None)
}

fn group_engine() -> EngineCore {
    EngineCore::new(false, true, None)
}

fn test_call(phase: CallPhase) -> Call {
    Call {
        role: CallRole::Caller,
        phase,
        id: 1,
        peer_id: "peer".into(),
        peer_uid: 2,
        local_uid: 1,
        peer_name: "Peer".into(),
        avatar: String::new(),
        kind: 3,
        session_id: String::new(),
        server: None,
        servers: Vec::new(),
        p2p_candidates: Vec::new(),
        media_config: Value::Null,
        deadline: None,
        started_at: Some(Instant::now().checked_sub(Duration::from_secs(3)).unwrap()),
        audio: CallAudioFlags::default(),
        camera: CallCameraFlags {
            on: true,
            was_on: true,
            ..CallCameraFlags::default()
        },
        camera_state_reassert_at: None,
        peer_media: PeerMediaFlags::default(),
    }
}

#[test]
fn connected_call_ui_state_uses_epoch_milliseconds_for_the_timer() {
    let mut engine = engine();
    engine.call = Some(test_call(CallPhase::InCall));

    let call = engine.call.as_ref().unwrap();
    let state = engine.ui_state_value("connected", "connected", call);
    let since = state["since"]
        .as_u64()
        .expect("connected call has timer origin");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    assert!(since > 1_700_000_000_000);
    assert!(now.saturating_sub(since) >= 2_500);
    assert!(now.saturating_sub(since) < 4_000);
}

#[test]
fn outgoing_setup_and_ringing_timeouts_finish_as_zero_duration_outgoing_calls() {
    for phase in [CallPhase::Outgoing, CallPhase::Ringing] {
        let mut engine = engine();
        let mut call = test_call(phase);
        call.deadline = Some(
            Instant::now()
                .checked_sub(Duration::from_millis(1))
                .unwrap(),
        );
        engine.call = Some(call);
        engine.phase = phase;

        engine.tick();
        let frames = engine.poll_outgoing_frames();
        assert!(
            !frames
                .iter()
                .any(|frame| { frame["type"] == "sendSignal" && frame["command"] == 405 }),
            "a timeout must not send a caller-cancel signal"
        );
        assert!(!frames
            .iter()
            .any(|frame| frame["type"] == "sendSignal" && frame["command"] == 409));
        let ended = command(&frames, "sendSignal", 406);
        assert_eq!(ended["data"]["status"], 103);
        assert_eq!(ended["data"]["role"], true);
        assert_eq!(ended["data"]["duration"], 0);
        let bubble = frames
            .iter()
            .find(|frame| frame["type"] == "update" && frame["command"] == "bubble")
            .expect("timeout should create a missed-call bubble");
        assert_eq!(bubble["data"]["missed"], true);
        assert_eq!(
            bubble["data"]["reason"],
            if phase == CallPhase::Ringing { 2 } else { 5 }
        );
        assert_eq!(bubble["data"]["callType"], 1);
        assert!(engine.call.is_none());
        assert_eq!(engine.phase, CallPhase::Idle);
    }
}

#[test]
fn local_cancel_before_answer_still_sends_caller_cancel() {
    let mut engine = engine();
    engine.call = Some(test_call(CallPhase::Outgoing));
    engine.phase = CallPhase::Outgoing;
    engine.hangup("local");
    let frames = engine.poll_outgoing_frames();
    let cancel = command(&frames, "sendSignal", 405);
    assert_eq!(cancel["data"]["toId"], "peer");
    assert_eq!(cancel["data"]["callType"], 1);
    assert_eq!(cancel["data"]["status"], 0);
    assert_eq!(command(&frames, "sendSignal", 406)["data"]["status"], 103);
}

#[test]
fn call_duration_matches_legacy_nearest_second_rounding() {
    let started_at = Some(
        Instant::now()
            .checked_sub(Duration::from_millis(1_600))
            .unwrap(),
    );
    assert_eq!(elapsed_seconds_rounded(started_at), 2);
}

#[test]
fn ignores_peer_camera_state_for_a_stale_call_id() {
    let mut engine = engine();
    engine.call = Some(test_call(CallPhase::InCall));

    engine.on_zalo_frame(&json!({
        "type":"control",
        "data":{
            "act":"onoff_camera",
            "data":{"callId":2,"params":{"type":0}}
        }
    }));

    assert!(!engine.call.as_ref().unwrap().peer_media.camera_off);
}

#[test]
fn stale_answer_with_string_call_id_does_not_connect_current_call() {
    let mut engine = engine();
    engine.call = Some(test_call(CallPhase::Outgoing));
    engine.phase = CallPhase::Outgoing;

    engine.on_zalo_frame(&json!({
        "type":"control",
        "data":{
            "act":"answer",
            "data":{"callId":"2","status":0,"params":{"rtpSerIp":"127.0.0.1"}}
        }
    }));

    assert_eq!(engine.call.as_ref().unwrap().phase, CallPhase::Outgoing);
    assert_eq!(engine.poll_outgoing_frames(), [] as [serde_json::Value; 0]);
}

fn command<'a>(frames: &'a [Value], kind: &str, command: u64) -> &'a Value {
    frames
        .iter()
        .find(|frame| {
            frame.get("type").and_then(Value::as_str) == Some(kind)
                && frame.get("command").and_then(Value::as_u64) == Some(command)
        })
        .unwrap_or_else(|| panic!("missing {kind} command {command}: {frames:#?}"))
}

#[test]
fn sustained_early_audio_connects_a_ringing_caller_before_answer_signal() {
    let mut engine = engine();
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"local":{"id":111}}
    }));
    engine.on_zalo_frame(&json!({
        "type":"request","command":"makeCall",
        "data":{"type":1,"partner":[{"id":"peer-123","name":"Peer","avatar":"avatar"}]}
    }));
    let initial = engine.poll_outgoing_frames();
    let call_id = command(&initial, "sendSignal", 401)["data"]["callId"]
        .as_u64()
        .unwrap();

    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":401,"data":{
            "status":0,"sessId":"012345678901234567890123456789",
            "fromId":111,"toId":222,
            "servers":[{"rtpaddr":"127.0.0.1:9000","rtcpaddr":"127.0.0.1:9001"}]
        }
    }));
    engine.on_zalo_frame(&json!({
        "type":"control","data":{"act":"ring_ring","data":{"callId":call_id}}
    }));
    engine.on_early_audio("first");
    assert_eq!(engine.phase, CallPhase::Connecting);
    assert_eq!(engine.call.as_ref().unwrap().phase, CallPhase::Connecting);

    engine.on_early_audio("connect");
    assert_eq!(engine.phase, CallPhase::InCall);
    let connected = engine.poll_outgoing_frames();
    assert_eq!(
        command(&connected, "sendSignal", 408)["data"]["callId"],
        call_id
    );
}

#[test]
fn successful_401_extends_ring_window_and_stale_ids_are_ignored() {
    let mut engine = engine();
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"local":{"id":111}}
    }));
    engine.on_zalo_frame(&json!({
        "type":"request","command":"makeCall",
        "data":{"type":1,"partner":[{"id":"peer-123","name":"Peer"}]}
    }));
    let initial = engine.poll_outgoing_frames();
    let call_id = command(&initial, "sendSignal", 401)["data"]["callId"]
        .as_u64()
        .unwrap();

    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":401,"data":{
            "id":call_id,"status":0,"sessId":"012345678901234567890123456789",
            "fromId":111,"toId":222,
            "servers":[{"rtpaddr":"127.0.0.1:9000","rtcpaddr":"127.0.0.1:9001"}]
        }
    }));
    let deadline = engine
        .call
        .as_ref()
        .and_then(|call| call.deadline)
        .expect("successful reservation keeps the ring window");
    assert!(deadline > Instant::now() + Duration::from_secs(40));
    assert_eq!(engine.phase, CallPhase::Ringing);
    assert_eq!(engine.call.as_ref().unwrap().phase, CallPhase::Ringing);
    assert!(engine
        .poll_outgoing_frames()
        .iter()
        .any(|frame| frame["type"] == "sendSignal" && frame["command"] == 416));

    // A late response for another call must not end the active call.
    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":401,"data":{"id":call_id + 1,"status":3}
    }));
    assert!(engine.call.is_some());
    assert_ne!(engine.phase, CallPhase::Idle);
    assert_eq!(engine.poll_outgoing_frames(), [] as [Value; 0]);
}

#[test]
fn caller_timeout_after_successful_401_logs_no_answer_not_unreachable() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = EngineCore::new(false, false, Some(Box::new(CapturingUi(ui.clone()))));
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"local":{"id":111}}
    }));
    engine.on_zalo_frame(&json!({
        "type":"request","command":"makeCall",
        "data":{"type":1,"partner":[{"id":"peer-123","name":"Peer"}]}
    }));
    engine.poll_outgoing_frames();
    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":401,"data":{
            "status":0,"sessId":"012345678901234567890123456789",
            "fromId":111,"toId":222,
            "servers":[{"rtpaddr":"127.0.0.1:9000","rtcpaddr":"127.0.0.1:9001"}]
        }
    }));
    engine.poll_outgoing_frames();
    engine.call.as_mut().unwrap().deadline = Some(
        Instant::now()
            .checked_sub(Duration::from_millis(1))
            .unwrap(),
    );
    engine.tick();
    let frames = engine.poll_outgoing_frames();
    assert!(!frames
        .iter()
        .any(|frame| { frame["type"] == "sendSignal" && frame["command"] == 405 }));
    assert_eq!(command(&frames, "sendSignal", 406)["data"]["status"], 103);
    let bubble = frames
        .iter()
        .find(|frame| frame["type"] == "update" && frame["command"] == "bubble")
        .unwrap();
    assert_eq!(bubble["data"]["missed"], true);
    assert_eq!(bubble["data"]["reason"], 2);
    assert!(ui.lock().unwrap().iter().any(|message| {
        message["type"] == "close" && message["statusCode"] == "recipientNoAnswer"
    }));
}

#[test]
fn caller_ring_signal_407_sets_ringing_before_401() {
    let mut engine = engine();
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"local":{"id":111}}
    }));
    engine.on_zalo_frame(&json!({
        "type":"request","command":"makeCall",
        "data":{"type":1,"partner":[{"id":"peer-123","name":"Peer"}]}
    }));
    let initial = engine.poll_outgoing_frames();
    let call_id = command(&initial, "sendSignal", 401)["data"]["callId"]
        .as_u64()
        .unwrap();

    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":407,"data":{"callId":call_id,"callerId":"peer-123"}
    }));
    assert_eq!(engine.phase, CallPhase::Ringing);
    assert_eq!(engine.call.as_ref().unwrap().phase, CallPhase::Ringing);
    assert!(engine.call.as_ref().unwrap().deadline.is_some());
}

#[test]
fn caller_accepts_init_answer_after_ring_notification() {
    let mut engine = engine();
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"local":{"id":111}}
    }));
    engine.on_zalo_frame(&json!({
        "type":"request","command":"makeCall",
        "data":{"type":1,"partner":[{"id":"peer-123","name":"Peer"}]}
    }));
    let initial = engine.poll_outgoing_frames();
    let call_id = command(&initial, "sendSignal", 401)["data"]["callId"]
        .as_u64()
        .unwrap();

    // Ring notifications can precede the 401 relay/session response.
    engine.on_zalo_frame(&json!({
        "type":"control","data":{"act":"ring_ring","data":{"callId":call_id}}
    }));
    assert_eq!(engine.call.as_ref().unwrap().phase, CallPhase::Ringing);

    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":401,"data":{
            "status":0,"sessId":"012345678901234567890123456789",
            "fromId":111,"toId":222,
            "servers":[{"rtpaddr":"127.0.0.1:9000","rtcpaddr":"127.0.0.1:9001"}]
        }
    }));
    let negotiated = engine.poll_outgoing_frames();
    assert!(negotiated
        .iter()
        .any(|frame| { frame["type"] == "sendSignal" && frame["command"] == 416 }));
}

#[test]
fn outgoing_call_negotiates_relay_and_finishes_over_call_v2() {
    let mut engine = engine();
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"local":{"id":111}}
    }));
    engine.on_zalo_frame(&json!({
        "type":"request","command":"makeCall",
        "data":{"type":1,"partner":[{"id":"peer-123","name":"Peer","avatar":"avatar"}]}
    }));
    let initial = engine.poll_outgoing_frames();
    let init = command(&initial, "sendSignal", 401);
    let call_id = init["data"]["callId"].as_u64().unwrap();
    assert_eq!(init["data"]["codec"], EMPTY_CODEC);
    assert!(initial
        .iter()
        .any(|frame| frame["type"] == "update" && frame["command"] == "callState"));
    assert!(initial
        .iter()
        .any(|frame| frame["type"] == "request" && frame["command"] == "getAliasName"));

    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":401,"data":{
            "status":0,"sessId":"012345678901234567890123456789",
            "fromId":111,"toId":222,
            "servers":[{"rtpaddr":"127.0.0.1:9000","rtcpaddr":"127.0.0.1:9001"}]
        }
    }));
    let negotiated = engine.poll_outgoing_frames();
    let response = command(&negotiated, "sendSignal", 416);
    assert_eq!(response["data"]["callId"], call_id);
    assert_eq!(response["data"]["codec"], CODEC);
    let extend: Value =
        serde_json::from_str(response["data"]["extendData"].as_str().unwrap()).unwrap();
    assert_eq!(extend["serverAddr"][0]["rtp"], "127.0.0.1:9000");
    assert_eq!(extend["callType"], 0);
    assert_eq!(extend["sP2P"], 0);
    assert_eq!(extend["select2side"], 0);

    engine.on_zalo_frame(&json!({
        "type":"control","data":{"act":"ring_ring","data":{"callId":call_id}}
    }));
    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"answer",
            "data":{"callId":call_id,"params":{"status":0,"rtpSerIp":"127.0.0.1:9000"}}
        }
    }));
    let connected = engine.poll_outgoing_frames();
    assert_eq!(
        command(&connected, "sendSignal", 408)["data"]["callId"],
        call_id
    );
    assert_eq!(engine.phase, CallPhase::InCall);

    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":409,"data":{"callId":call_id + 1}
    }));
    assert_eq!(
        engine.phase,
        CallPhase::InCall,
        "a late end signal for an old call must be ignored"
    );
    assert_eq!(
        engine.call.as_ref().map(|call| call.id),
        Some(call_id as u32)
    );

    engine.on_zalo_frame(&json!({"type":"request","command":"endCall","data":{}}));
    let ended = engine.poll_outgoing_frames();
    assert_eq!(
        command(&ended, "sendSignal", 409)["data"]["callId"],
        call_id
    );
    assert_eq!(command(&ended, "sendSignal", 406)["data"]["status"], 50);
    assert_eq!(engine.phase, CallPhase::Idle);
}

#[test]
fn remote_answer_timeout_does_not_send_caller_cancel() {
    for phase in [CallPhase::Outgoing, CallPhase::Ringing] {
        for status in [6, 3] {
            let mut engine = engine();
            let call = test_call(phase);
            let call_id = call.id;
            engine.call = Some(call);
            engine.phase = phase;

            engine.on_zalo_frame(&json!({
                "type":"control","data":{"act":"answer","data":{
                    "callId":call_id,"params":{"status":status}
                }}
            }));
            let frames = engine.poll_outgoing_frames();
            let ended = command(&frames, "sendSignal", 406);
            assert!(!frames
                .iter()
                .any(|frame| { frame["type"] == "sendSignal" && frame["command"] == 405 }));
            assert!(!frames
                .iter()
                .any(|frame| frame["type"] == "sendSignal" && frame["command"] == 409));
            assert_eq!(ended["data"]["duration"], 0);
            assert_eq!(ended["data"]["role"], true);
            assert_eq!(ended["data"]["status"], if status == 6 { 103 } else { 160 });
            let bubble = frames
                .iter()
                .find(|frame| frame["type"] == "update" && frame["command"] == "bubble")
                .expect("call completion should update the call bubble");
            assert_eq!(bubble["data"]["missed"], true);
            assert_eq!(
                bubble["data"]["reason"],
                if status == 6 {
                    if phase == CallPhase::Ringing {
                        2
                    } else {
                        5
                    }
                } else {
                    3
                }
            );
            assert_eq!(engine.phase, CallPhase::Idle);
        }
    }
}

#[test]
fn video_call_reasserts_camera_state_after_peer_connects() {
    let mut engine = engine();
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"local":{"id":111}}
    }));
    engine.on_zalo_frame(&json!({
        "type":"request","command":"makeCall",
        "data":{"type":3,"partner":[{"id":"peer-video","name":"Peer"}]}
    }));
    let initial = engine.poll_outgoing_frames();
    assert_eq!(command(&initial, "sendSignal", 12006)["data"]["isOnCam"], 0);
    let call_id = command(&initial, "sendSignal", 401)["data"]["callId"]
        .as_u64()
        .unwrap();

    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":401,"data":{
            "status":0,"sessId":"012345678901234567890123456789",
            "fromId":111,"toId":222,
            "servers":[{"rtpaddr":"127.0.0.1:9000","rtcpaddr":"127.0.0.1:9001"}]
        }
    }));
    engine.poll_outgoing_frames();
    engine.on_zalo_frame(&json!({
        "type":"control","data":{"act":"answer","data":{
            "callId":call_id,"params":{"status":0,"rtpSerIp":"127.0.0.1:9000"}
        }}
    }));
    let connected = engine.poll_outgoing_frames();
    assert_eq!(
        command(&connected, "sendSignal", 408)["data"]["callId"],
        call_id
    );
    assert_eq!(
        command(&connected, "sendSignal", 12006)["data"]["isOnCam"],
        1
    );
    assert!(engine
        .call
        .as_ref()
        .unwrap()
        .camera_state_reassert_at
        .is_some());

    {
        let call = engine.call.as_mut().unwrap();
        call.camera.on = true;
        call.camera_state_reassert_at = Some(
            Instant::now()
                .checked_sub(Duration::from_millis(1))
                .unwrap(),
        );
    }
    engine.tick();
    let reasserted = engine.poll_outgoing_frames();
    let camera = command(&reasserted, "sendSignal", 12006);
    assert_eq!(camera["data"]["callId"], call_id);
    assert_eq!(camera["data"]["isOnCam"], 1);
}

#[test]
fn incoming_video_answer_reports_camera_on_and_schedules_reassertion() {
    let mut engine = engine();
    engine.on_zalo_frame(&json!({
        "type":"control","data":{"act":"request","data":{
            "callId":654_321,"uidN":"caller-video","uidFrom":222,"uidTo":111,
            "session":"012345678901234567890123456789",
            "rtpAddress":"127.0.0.1:9100","rtcpAddress":"127.0.0.1:9101",
            "params":{"Dname":"Caller","extendData":"{\"callType\":1,\"serverAddr\":[{\"rtpIPv6\":\"\",\"rtcpIPv6\":\"\"}]}"}
        }}
    }));
    engine.poll_outgoing_frames();
    engine.answer_call(false);
    let answered = engine.poll_outgoing_frames();
    assert_eq!(
        command(&answered, "sendSignal", 12006)["data"]["isOnCam"],
        1
    );
    assert!(engine.call.as_ref().unwrap().camera.on);
    assert!(engine
        .call
        .as_ref()
        .unwrap()
        .camera_state_reassert_at
        .is_some());
}

#[test]
fn incoming_call_answers_with_callers_relay_and_session() {
    let mut engine = engine();
    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"request",
            "data":{
                "callId":123_456,"uidN":"caller-zalo","uidFrom":222,"uidTo":111,
                "session":"012345678901234567890123456789",
                "rtpAddress":"127.0.0.1:9100","rtcpAddress":"127.0.0.1:9101",
                "params":{
                    "Dname":"Caller","avatar":"caller-avatar",
                    "extendData":"{\"callType\":1,\"serverAddr\":[{\"rtpIPv6\":\"\",\"rtcpIPv6\":\"\"}]}",
                    "zrtc_config":{}
                }
            }
        }
    }));
    let incoming = engine.poll_outgoing_frames();
    assert_eq!(
        command(&incoming, "sendSignal", 407)["data"]["callId"],
        123_456
    );
    assert_eq!(engine.phase, CallPhase::Incoming);

    engine.answer_call(false);
    let answered = engine.poll_outgoing_frames();
    assert!(answered.iter().any(|frame| frame["type"] == "request"
        && frame["command"] == "action"
        && frame["data"]["id"] == 5));
    let response = command(&answered, "sendSignal", 402);
    assert_eq!(response["data"]["status"], 0);
    assert_eq!(response["data"]["rtpAddress"], "127.0.0.1:9100");
    assert_eq!(
        response["data"]["session"],
        "012345678901234567890123456789"
    );
    let extend: Value =
        serde_json::from_str(response["data"]["extendData"].as_str().unwrap()).unwrap();
    assert!(extend["p2p"].as_array().is_some_and(|candidates| {
        !candidates.is_empty()
            && candidates.iter().all(|candidate| {
                candidate["ip"].as_str().is_some()
                    && candidate["port"]
                        .as_u64()
                        .is_some_and(|port| port > 0 && port <= 65535)
            })
    }));
    assert_eq!(extend["sP2P"], 1);
    assert_eq!(extend["select2side"], 1);
    assert_eq!(engine.phase, CallPhase::InCall);

    engine.hangup("local");
    let ended = engine.poll_outgoing_frames();
    assert_eq!(
        command(&ended, "sendSignal", 409)["data"]["callId"],
        123_456
    );
    assert_eq!(command(&ended, "sendSignal", 406)["data"]["status"], 50);
    assert_eq!(engine.phase, CallPhase::Idle);
}

#[test]
fn screen_share_is_signalled_only_after_native_capture_is_ready() {
    let mut engine = engine();
    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"request","data":{
                "callId":123_456,"uidN":"caller-zalo","uidFrom":222,"uidTo":111,
                "session":"012345678901234567890123456789",
                "rtpAddress":"127.0.0.1:9100","rtcpAddress":"127.0.0.1:9101",
                "params":{"Dname":"Caller","extendData":"{}", "zrtc_config":{}}
            }
        }
    }));
    engine.poll_outgoing_frames();
    engine.answer_call(false);
    engine.poll_outgoing_frames();
    {
        let call = engine.call.as_mut().unwrap();
        call.phase = CallPhase::InCall;
        call.kind = 3;
        call.camera.on = true;
        engine.phase = CallPhase::InCall;
    }

    assert!(!engine
        .poll_outgoing_frames()
        .iter()
        .any(|frame| frame["command"] == 12064));
    // The portal/PipeWire worker calls this only after the first encoded
    // H.264 access unit is ready, not merely after a raw capture buffer.
    engine.activate_screen_share();
    let frames = engine.poll_outgoing_frames();
    let share = command(&frames, "sendSignal", 12064);
    assert_eq!(share["data"]["callId"], 123_456);
    assert_eq!(share["data"]["uidTo"], "caller-zalo");
    assert_eq!(share["data"]["status"], 1);
    let camera_states = frames
        .iter()
        .filter(|frame| frame["type"] == "sendSignal" && frame["command"] == 12006)
        .map(|frame| frame["data"]["isOnCam"].as_i64().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(camera_states, vec![1]);
    assert!(engine.call.as_ref().unwrap().camera.sharing_screen);
    assert!(engine.call.as_ref().unwrap().camera.was_on);
    assert!(!engine.call.as_ref().unwrap().camera.on);
}

#[test]
fn screen_share_keeps_peer_video_enabled_when_camera_was_off() {
    let mut engine = engine();
    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"request","data":{
                "callId":123_456,"uidN":"caller-zalo","uidFrom":222,"uidTo":111,
                "session":"012345678901234567890123456789",
                "rtpAddress":"127.0.0.1:9100","rtcpAddress":"127.0.0.1:9101",
                "params":{"Dname":"Caller","extendData":"{}", "zrtc_config":{}}
            }
        }
    }));
    engine.poll_outgoing_frames();
    engine.answer_call(false);
    engine.poll_outgoing_frames();
    {
        let call = engine.call.as_mut().unwrap();
        call.phase = CallPhase::InCall;
        call.kind = 3;
        call.camera.on = false;
        engine.phase = CallPhase::InCall;
    }

    engine.activate_screen_share();
    let frames = engine.poll_outgoing_frames();
    assert_eq!(command(&frames, "sendSignal", 12006)["data"]["isOnCam"], 1);
    let call = engine.call.as_ref().unwrap();
    assert!(call.camera.sharing_screen);
    assert!(!call.camera.was_on);
    assert!(!call.camera.on);

    // The delayed connect reassertion must not overwrite the screen's
    // peer-visible video bit with the internal (camera capture) state.
    engine.call.as_mut().unwrap().camera_state_reassert_at = Some(
        Instant::now()
            .checked_sub(Duration::from_millis(1))
            .unwrap(),
    );
    engine.tick();
    let reasserted = engine.poll_outgoing_frames();
    assert_eq!(
        command(&reasserted, "sendSignal", 12006)["data"]["isOnCam"],
        1
    );
}

#[test]
fn incoming_call_rejects_missing_negative_and_overflow_call_ids() {
    for data in [
        json!({"uidN":"peer","params":{}}),
        json!({"callId":-1,"uidN":"peer","params":{}}),
        json!({"callId":4_294_967_296_u64,"uidN":"peer","params":{}}),
    ] {
        let mut engine = engine();
        engine.on_zalo_frame(&json!({"type":"control","data":{"act":"request","data":data}}));
        assert!(engine.call.is_none());
        assert_eq!(engine.phase, CallPhase::Idle);
    }
}

#[test]
fn incoming_one_to_one_call_does_not_replace_an_active_group_call() {
    let mut engine = group_engine();
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"local":{"id":111}}
    }));
    engine.group_outgoing(&json!({
        "groupInfo":{"id":"g-1","name":"Busy group"},
        "partner":[{"id":"222","name":"Member"}]
    }));
    let group_call_id = engine.group.as_ref().unwrap().call_id;
    engine.on_zalo_frame(&json!({
        "type":"control","data":{"act":"request","data":{
            "callId":987_654,"uidN":"caller","uidFrom":333,"uidTo":111,
            "session":"012345678901234567890123456789",
            "rtpAddress":"127.0.0.1:9100","rtcpAddress":"127.0.0.1:9101",
            "params":{"Dname":"Caller","extendData":"{}"}
        }}
    }));
    assert!(engine.call.is_none());
    assert_eq!(
        engine.group.as_ref().map(|group| group.call_id),
        Some(group_call_id)
    );
    let busy = engine.poll_outgoing_frames();
    let rejected = busy
        .iter()
        .find(|frame| frame["type"] == "sendSignal" && frame["command"] == 402)
        .expect("busy callee must answer instead of ringing");
    assert_eq!(rejected["data"]["callId"], 987_654);
    assert_eq!(rejected["data"]["callerId"], "caller");
    assert_eq!(rejected["data"]["status"], 2);
}

#[test]
fn group_single_invitee_is_rekeyed_to_sfu_uid_without_duplicate_tile() {
    let mut engine = group_engine();
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"local":{"id":111}}
    }));
    engine.group_outgoing(&json!({
        "groupInfo":{"name":"Identity Test"},
        "partner":[{"id":"123456789012345678","name":"Alice","avatar":"alice.png"}]
    }));
    {
        let group = engine.group.as_mut().unwrap();
        group.phase = GroupPhase::Connected;
        group.local_uid = 111;
        group.host_call = 111;
    }

    {
        let invitee = engine
            .group
            .as_mut()
            .unwrap()
            .members
            .get_mut("123456789012345678")
            .unwrap();
        invitee.state = "incall".into();
        invitee.muted = true;
        invitee.cam_off = true;
    }
    engine.group_note_zalo_member_join("123456789012345678");
    engine.group_roster(vec![111, 222]);
    engine.on_group_media_event(GroupMediaEvent::MemberVideo(222));

    let group = engine.group.as_ref().unwrap();
    assert!(!group.members.contains_key("123456789012345678"));
    assert_eq!(group.members.len(), 1);
    let member = &group.members["222"];
    assert_eq!(member.name, "Alice");
    assert_eq!(member.avatar, "alice.png");
    assert_eq!(member.state, "incall");
    assert!(member.muted);
    assert!(!member.cam_off);
    let ui = engine.group_members_ui();
    assert_eq!(ui.len(), 1);
    assert_eq!(ui[0]["src"], "222");
    assert_eq!(ui[0]["name"], "Alice");
}

#[test]
fn group_12433_pairs_each_invitee_name_and_avatar_with_its_sfu_uid() {
    let mut engine = group_engine();
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"local":{"id":111}}
    }));
    let invited = [
        ("zalo-a-long-id", "Alice", "alice.png"),
        ("zalo-b-long-id", "Bob", "bob.png"),
    ];
    engine.group_outgoing(&json!({
        "groupInfo":{"name":"12433 invite mapping"},
        "partner":[
            {"id":invited[0].0,"name":invited[0].1,"avatar":invited[0].2},
            {"id":invited[1].0,"name":invited[1].1,"avatar":invited[1].2}
        ]
    }));

    let answer = parse_group_request_answer(&json!({
        "hostCall":111,
        "data":{
            "status":0,"callId":123_456,"groupId":789,"interval":10,
            "toId":[333,222],
            "noise":["zalo-b-long-id","zalo-a-long-id"],
            "callSetting":{
                "session":"012345678901234567890123456789",
                "servers":[{"rtpaddr":"127.0.0.1:9100","rtcpaddr":"127.0.0.1:9101"}],
                "zrtcConfig":{}
            }
        }
    }))
    .unwrap();
    {
        let group = engine.group.as_mut().unwrap();
        for (uid, zalo_id) in group_invitee_pairs(&answer.to_id, &answer.noise, &group.invited) {
            group
                .invite_by_uid
                .insert(uid, group.members[&zalo_id].clone());
            group.member_id_aliases.insert(zalo_id, uid.to_string());
        }
    }
    engine.group_invitees(&json!({"data":{"toId":[333,222]}}));

    let group = engine.group.as_ref().unwrap();
    assert_eq!(group.members.len(), 2);
    assert!(!group.members.contains_key("zalo-a-long-id"));
    assert!(!group.members.contains_key("zalo-b-long-id"));
    assert_eq!(group.member_id_aliases["zalo-a-long-id"], "222");
    assert_eq!(group.member_id_aliases["zalo-b-long-id"], "333");
    assert_eq!(group.members["222"].name, "Alice");
    assert_eq!(group.members["222"].avatar, "alice.png");
    assert_eq!(group.members["333"].name, "Bob");
    assert_eq!(group.members["333"].avatar, "bob.png");
}

#[test]
fn group_control_uid_rekeys_the_only_invitee_without_a_ghost_member() {
    let mut engine = group_engine();
    engine.media = None;
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"local":{"id":111}}
    }));
    engine.group_outgoing(&json!({
        "groupInfo":{"name":"Live Control Identity"},
        "partner":[{"id":"123456789012345678","name":"Alice","avatar":"alice.png"}]
    }));
    let call_id = engine.group.as_ref().unwrap().call_id;
    {
        let group = engine.group.as_mut().unwrap();
        group.phase = GroupPhase::Connected;
        group.local_uid = 111;
        group.host_call = 111;
    }

    engine.on_zalo_frame(&json!({
        "type":"control","data":{"act":"group_ring_ring","data":{
            "id":call_id,"fromId":222
        }}
    }));
    engine.on_zalo_frame(&json!({
        "type":"control","data":{"act":"group_answer","data":{
            "id":call_id,"fromId":222
        }}
    }));
    engine.on_zalo_frame(&json!({
        "type":"control","data":{"act":"group_broadcast","data":{
            "id":call_id,"userId":222,"callState":3,"audioState":1,"videoState":0
        }}
    }));

    let group = engine.group.as_ref().unwrap();
    assert_eq!(group.members.len(), 1);
    assert!(!group.members.contains_key("123456789012345678"));
    assert_eq!(group.member_id_aliases["123456789012345678"], "222");
    let member = &group.members["222"];
    assert_eq!(member.name, "Alice");
    assert_eq!(member.avatar, "alice.png");
    assert_eq!(member.state, "incall");
    assert!(member.muted);
    assert!(!member.cam_off);
    let ui = engine.group_members_ui();
    assert_eq!(ui.len(), 1);
    assert_eq!(ui[0]["src"], "222");
}

#[test]
fn group_finish_does_not_restart_the_camera_it_just_stopped() {
    let mut engine = connected_group_engine(1);
    engine.media = None;
    {
        let group = engine.group.as_mut().unwrap();
        group.flags.sharing_screen = true;
        group.camera.on = true;
        group.camera.was_on = true;
        group.share_screen_id = 95;
    }
    engine.group_finish(0, "endedWithDuration", false);
    assert!(engine.group.is_none());
    assert!(engine.camera.is_none());
    assert!(engine.screen.is_none());
}

#[test]
fn group_stale_invite_update_after_mapping_does_not_resurrect_a_ghost_tile() {
    let mut engine = group_engine();
    engine.media = None;
    engine.group_outgoing(&json!({
        "groupInfo":{"name":"Late roster mapping"},
        "partner":[{"id":"zalo-a-long-id","name":"Alice","avatar":"alice.png"}]
    }));
    let call_id = engine.group.as_ref().unwrap().call_id;
    {
        let group = engine.group.as_mut().unwrap();
        group.phase = GroupPhase::Connected;
        group.local_uid = 111;
        group.host_call = 111;
        group
            .member_id_aliases
            .insert("zalo-a-long-id".into(), "222".into());
        group.members.remove("zalo-a-long-id");
        group.members.insert(
            "222".into(),
            GroupMember {
                name: "Alice".into(),
                avatar: "alice.png".into(),
                state: "incall".into(),
                muted: false,
                cam_off: false,
            },
        );
    }
    engine.group_member_update(
        "zalo-a-long-id",
        GroupMember {
            name: String::new(),
            avatar: String::new(),
            state: "ringing".into(),
            muted: false,
            cam_off: true,
        },
    );
    let group = engine.group.as_ref().unwrap();
    assert!(!group.members.contains_key("zalo-a-long-id"));
    assert_eq!(group.members.len(), 1);
    assert_eq!(group.member_id_aliases["zalo-a-long-id"], "222");
    let ui = engine.group_members_ui();
    assert_eq!(ui.len(), 1);
    assert_eq!(ui[0]["src"], "222");
    assert_eq!(ui[0]["name"], "Alice");
    assert_eq!(ui[0]["state"], "incall");
    assert_eq!(ui[0]["muted"], false);
    let _ = call_id;
}

#[test]
fn group_status_folds_a_placeholder_that_a_late_update_resurrected() {
    let mut engine = group_engine();
    engine.media = None;
    engine.group_outgoing(&json!({
        "groupInfo":{"name":"Fold late placeholder"},
        "partner":[{"id":"zalo-a-long-id","name":"Alice","avatar":"alice.png"}]
    }));
    {
        let group = engine.group.as_mut().unwrap();
        group.phase = GroupPhase::Connected;
        group.local_uid = 111;
        group.host_call = 111;
        group
            .member_id_aliases
            .insert("zalo-a-long-id".into(), "222".into());
        group.members.remove("zalo-a-long-id");
        group.members.insert(
            "222".into(),
            GroupMember {
                name: "Alice".into(),
                avatar: "alice.png".into(),
                state: "incall".into(),
                muted: false,
                cam_off: false,
            },
        );
        // Simulate a path that inserted the placeholder after the mapping.
        group.members.insert(
            "zalo-a-long-id".into(),
            GroupMember {
                name: String::new(),
                avatar: String::new(),
                state: "calling".into(),
                muted: false,
                cam_off: true,
            },
        );
    }
    engine.group_update_status();
    let group = engine.group.as_ref().unwrap();
    assert!(!group.members.contains_key("zalo-a-long-id"));
    assert_eq!(group.members.len(), 1);
    assert_eq!(engine.group_members_ui().len(), 1);
    assert_eq!(engine.group_members_ui()[0]["src"], "222");
    assert_eq!(engine.group_members_ui()[0]["state"], "incall");
}

#[test]
fn group_video_calls_start_with_camera_enabled_and_keep_camera_state_during_share() {
    let mut engine = group_engine();
    engine.media = None;
    engine.group_outgoing(&json!({
        "type":6,
        "groupInfo":{"name":"Camera default"},
        "partner":[{"id":"222","name":"Alice"}]
    }));
    {
        let group = engine.group.as_ref().unwrap();
        assert!(
            group.camera.on,
            "video group calls should start with the camera on"
        );
    }
    {
        let group = engine.group.as_mut().unwrap();
        group.camera.on = false;
        group.flags.sharing_screen = true;
    }
    assert_eq!(
        engine.group_state_payload()["videoState"],
        1,
        "the camera bit must reflect the camera, not the separate share stream"
    );
}

#[test]
fn group_member_tiles_follow_the_invite_order_not_hashmap_order() {
    let mut engine = group_engine();
    engine.media = None;
    engine.group_outgoing(&json!({
        "groupInfo":{"name":"Stable order"},
        "partner":[
            {"id":"444","name":"D"},
            {"id":"111","name":"A"},
            {"id":"333","name":"C"},
            {"id":"222","name":"B"}
        ]
    }));
    let ids = engine
        .group_members_ui()
        .into_iter()
        .map(|member| member["src"].as_str().unwrap_or_default().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(ids, ["444", "111", "333", "222"]);
}

#[test]
fn group_two_invitees_do_not_duplicate_uid_members_with_named_placeholders() {
    let mut engine = group_engine();
    engine.media = None;
    engine.group_outgoing(&json!({
        "groupInfo":{"name":"Two invitee identity"},
        "partner":[
            {"id":"111111111111111111","name":"Alice","avatar":"alice.png"},
            {"id":"222222222222222222","name":"Bob","avatar":"bob.png"}
        ]
    }));
    let call_id = engine.group.as_ref().unwrap().call_id;
    {
        let group = engine.group.as_mut().unwrap();
        group.phase = GroupPhase::Connected;
        group.local_uid = 999;
        group.host_call = 999;
    }

    engine.on_zalo_frame(&json!({
        "type":"control","data":{"act":"group_ring_ring","data":{
            "id":call_id,"fromId":463_951_353
        }}
    }));
    let one_joined = engine.group_members_ui();
    assert_eq!(one_joined.len(), 2);
    assert!(one_joined.iter().any(|member| {
        member["src"] == "111111111111111111"
            && member["name"] == "Alice"
            && member["avatar"] == "alice.png"
    }));
    assert!(one_joined.iter().any(|member| {
        member["src"] == "222222222222222222"
            && member["name"] == "Bob"
            && member["avatar"] == "bob.png"
    }));
    assert!(one_joined.iter().all(|member| member["src"] != "463951353"));

    engine.on_zalo_frame(&json!({
        "type":"control","data":{"act":"group_ring_ring","data":{
            "id":call_id,"fromId":319_623_368
        }}
    }));
    let two_joined = engine.group_members_ui();
    assert_eq!(two_joined.len(), 2);
    assert!(two_joined.iter().any(|member| {
        member["src"] == "111111111111111111"
            && member["name"] == "Alice"
            && member["avatar"] == "alice.png"
    }));
    assert!(two_joined.iter().any(|member| {
        member["src"] == "222222222222222222"
            && member["name"] == "Bob"
            && member["avatar"] == "bob.png"
    }));
    assert!(two_joined
        .iter()
        .all(|member| member["src"] != "463951353" && member["src"] != "319623368"));

    // Without an identity pair, keep the original invite metadata visible
    // even after one anonymous SFU UID departs.
    engine.on_zalo_frame(&json!({
        "type":"control","data":{"act":"group_end_call","data":{
            "id":call_id,"fromId":463_951_353
        }}
    }));
    let after_leave = engine.group_members_ui();
    assert_eq!(after_leave.len(), 2);
    assert!(after_leave.iter().any(|member| member["name"] == "Alice"));
    assert!(after_leave.iter().any(|member| member["name"] == "Bob"));
}

#[test]
fn group_video_ssrc_rekeys_invitee_after_early_control_broadcast() {
    let mut engine = group_engine();
    engine.media = None;
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"local":{"id":111}}
    }));
    engine.group_outgoing(&json!({
        "groupInfo":{"name":"Video Identity Test"},
        "partner":[{"id":"123456789012345678","name":"Alice","avatar":"alice.png"}]
    }));
    {
        let group = engine.group.as_mut().unwrap();
        group.phase = GroupPhase::Connected;
        group.local_uid = 111;
        group.host_call = 111;
    }
    engine.on_zalo_frame(&json!({
        "type":"control","data":{"act":"group_broadcast","data":{
            "id":engine.group.as_ref().unwrap().call_id,
            "userId":0,"fromId":"123456789012345678",
            "callState":3,"audioState":1,"videoState":0
        }}
    }));
    assert_eq!(
        engine.group.as_ref().unwrap().members["123456789012345678"].state,
        "incall"
    );
    assert!(!engine
        .group
        .as_ref()
        .unwrap()
        .members
        .contains_key("2788225870"));

    // A roster-only update has no camera/mic fields and must not erase the
    // state received under the full Zalo ID before the media UID appeared.
    engine.group_roster(vec![111, 222]);
    let mapped = &engine.group.as_ref().unwrap().members["222"];
    assert!(mapped.muted);
    assert!(!mapped.cam_off);

    engine.on_group_media_event(GroupMediaEvent::MemberVideo(222));

    let group = engine.group.as_ref().unwrap();
    assert!(!group.members.contains_key("123456789012345678"));
    assert_eq!(group.members.len(), 1);
    let member = &group.members["222"];
    assert_eq!(member.name, "Alice");
    assert_eq!(member.avatar, "alice.png");
    assert_eq!(member.state, "incall");
    assert!(member.muted);
    assert!(!member.cam_off);
    assert_eq!(engine.group_members_ui().len(), 1);
}

#[test]
fn group_sequential_invitees_pair_with_unique_media_sources_without_roster() {
    let mut engine = group_engine();
    engine.media = None;
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"local":{"id":111}}
    }));
    engine.group_outgoing(&json!({
        "groupInfo":{"name":"Sequential Media Identity Test"},
        "partner":[
            {"id":"zalo-a-long-id","name":"Alice","avatar":"alice.png"},
            {"id":"zalo-b-long-id","name":"Bob","avatar":"bob.png"}
        ]
    }));
    {
        let group = engine.group.as_mut().unwrap();
        group.phase = GroupPhase::Connected;
        group.local_uid = 111;
        group.host_call = 111;
    }

    // First participant's audio arrives before their Zalo broadcast.
    engine.on_group_media_event(GroupMediaEvent::MemberAudio(222));
    engine.on_zalo_frame(&json!({
        "type":"control","data":{"act":"group_broadcast","data":{
            "id":engine.group.as_ref().unwrap().call_id,
            "userId":111,"fromId":"zalo-a-long-id",
            "callState":3,"audioState":1,"videoState":1
        }}
    }));
    assert_eq!(
        engine.group.as_ref().unwrap().member_id_aliases["zalo-a-long-id"],
        "222"
    );

    // The second participant's broadcast arrives first. The userId field
    // points at the local endpoint; fromId is the actual invited member.
    engine.on_zalo_frame(&json!({
        "type":"control","data":{"act":"group_broadcast","data":{
            "id":engine.group.as_ref().unwrap().call_id,
            "userId":111,"fromId":"zalo-b-long-id",
            "callState":3,"audioState":0,"videoState":1
        }}
    }));
    engine.on_group_media_event(GroupMediaEvent::MemberVideo(333));
    // Audio and video for the same participant share one identity key.
    engine.on_group_media_event(GroupMediaEvent::MemberAudio(333));

    let group = engine.group.as_ref().unwrap();
    assert_eq!(group.members.len(), 2);
    assert_eq!(group.member_id_aliases["zalo-a-long-id"], "222");
    assert_eq!(group.member_id_aliases["zalo-b-long-id"], "333");
    assert_eq!(group.members["222"].name, "Alice");
    assert_eq!(group.members["333"].name, "Bob");
    assert!(!group.members.contains_key("zalo-a-long-id"));
    assert!(!group.members.contains_key("zalo-b-long-id"));
    assert_eq!(engine.group_members_ui().len(), 2);
}

#[test]
fn group_broadcast_explicitly_maps_each_long_zalo_id_to_its_sfu_user_id() {
    let mut engine = group_engine();
    engine.media = None;
    engine.group_outgoing(&json!({
        "groupInfo":{"name":"Explicit Identity Test"},
        "partner":[
            {"id":"zalo-a-long-id","name":"Alice"},
            {"id":"zalo-b-long-id","name":"Bob"}
        ]
    }));
    {
        let group = engine.group.as_mut().unwrap();
        group.phase = GroupPhase::Connected;
        group.local_uid = 111;
        group.host_call = 111;
    }

    for (id, uid) in [("zalo-a-long-id", 222), ("zalo-b-long-id", 333)] {
        engine.on_zalo_frame(&json!({
            "type":"control","data":{"act":"group_broadcast","data":{
                "id":engine.group.as_ref().unwrap().call_id,
                "userId":uid,"fromId":id,
                "callState":3,"audioState":0,"videoState":1
            }}
        }));
    }

    // Media arrival after control must update the existing tiles, not add
    // anonymous duplicate participants.
    engine.on_group_media_event(GroupMediaEvent::MemberAudio(222));
    engine.on_group_media_event(GroupMediaEvent::MemberVideo(222));
    engine.on_group_media_event(GroupMediaEvent::MemberVideo(333));

    let group = engine.group.as_ref().unwrap();
    assert_eq!(group.member_id_aliases["zalo-a-long-id"], "222");
    assert_eq!(group.member_id_aliases["zalo-b-long-id"], "333");
    assert_eq!(group.members.len(), 2);
    assert_eq!(group.members["222"].name, "Alice");
    assert_eq!(group.members["333"].name, "Bob");
    assert!(!group.members.contains_key("zalo-a-long-id"));
    assert!(!group.members.contains_key("zalo-b-long-id"));
    assert_eq!(engine.group_members_ui().len(), 2);
}

#[test]
fn group_multiple_invitees_are_rekeyed_from_explicit_broadcast_uids() {
    let mut engine = group_engine();
    engine.media = None;
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"local":{"id":111}}
    }));
    engine.group_outgoing(&json!({
        "groupInfo":{"name":"Multi Identity Test"},
        "partner":[
            {"id":"zalo-a-long-id","name":"Alice","avatar":"alice.png"},
            {"id":"zalo-b-long-id","name":"Bob","avatar":"bob.png"}
        ]
    }));
    {
        let group = engine.group.as_mut().unwrap();
        group.phase = GroupPhase::Connected;
        group.local_uid = 111;
        group.host_call = 111;
    }
    for (id, audio_state, video_state) in [("zalo-a-long-id", 1, 0), ("zalo-b-long-id", 0, 1)] {
        engine.on_zalo_frame(&json!({
            "type":"control","data":{"act":"group_broadcast","data":{
                "id":engine.group.as_ref().unwrap().call_id,
                "userId":if id == "zalo-a-long-id" {222} else {333},
                "fromId":id,"callState":3,"audioState":audio_state,"videoState":video_state
            }}
        }));
    }

    engine.group_roster(vec![111, 222, 333]);

    let group = engine.group.as_ref().unwrap();
    assert_eq!(group.members.len(), 2);
    assert!(!group.members.contains_key("zalo-a-long-id"));
    assert!(!group.members.contains_key("zalo-b-long-id"));
    assert_eq!(group.member_id_aliases["zalo-a-long-id"], "222");
    assert_eq!(group.member_id_aliases["zalo-b-long-id"], "333");
    assert_eq!(group.members["222"].name, "Alice");
    assert_eq!(group.members["222"].avatar, "alice.png");
    assert!(group.members["222"].muted);
    assert!(!group.members["222"].cam_off);
    assert_eq!(group.members["333"].name, "Bob");
    assert!(!group.members["333"].muted);
    assert!(group.members["333"].cam_off);
    assert_eq!(engine.group_members_ui().len(), 2);

    // Subsequent Zalo broadcasts keep targeting the SFU-backed member.
    engine.on_zalo_frame(&json!({
        "type":"control","data":{"act":"group_broadcast","data":{
            "id":group.call_id,"fromId":"zalo-b-long-id",
            "callState":3,"audioState":1,"videoState":0
        }}
    }));
    assert!(engine.group.as_ref().unwrap().members["333"].muted);
    assert!(!engine.group.as_ref().unwrap().members["333"].cam_off);
    assert!(!engine
        .group
        .as_ref()
        .unwrap()
        .members
        .contains_key("zalo-b-long-id"));
}

#[test]
fn group_roster_does_not_guess_multiple_invitee_identity_from_order() {
    let mut engine = group_engine();
    engine.media = None;
    engine.group_outgoing(&json!({
        "groupInfo":{"name":"Full Roster Identity Test"},
        "partner":[
            {"id":"zalo-a-long-id","name":"Alice"},
            {"id":"zalo-b-long-id","name":"Bob"},
            {"id":"zalo-c-long-id","name":"Carol"}
        ]
    }));
    {
        let group = engine.group.as_mut().unwrap();
        group.phase = GroupPhase::Connected;
        group.local_uid = 111;
        group.host_call = 111;
    }

    engine.group_roster(vec![111, 222, 333, 444]);

    let group = engine.group.as_ref().unwrap();
    assert_eq!(group.members.len(), 6);
    assert!(group.member_id_aliases.is_empty());
    for id in ["zalo-a-long-id", "zalo-b-long-id", "zalo-c-long-id"] {
        assert!(group.members.contains_key(id));
    }
    for uid in ["222", "333", "444"] {
        assert_eq!(group.members[uid].state, "incall");
    }
    assert_eq!(engine.group_members_ui().len(), 3);
}

#[test]
fn multiple_sfu_media_sources_are_paired_when_zalo_broadcasts_arrive_later() {
    let mut engine = group_engine();
    engine.media = None;
    engine.group_outgoing(&json!({
        "groupInfo":{"name":"Reverse Multi Identity Test"},
        "partner":[
            {"id":"zalo-a-long-id","name":"Alice"},
            {"id":"zalo-b-long-id","name":"Bob"}
        ]
    }));
    {
        let group = engine.group.as_mut().unwrap();
        group.phase = GroupPhase::Connected;
        group.local_uid = 111;
        group.host_call = 111;
    }
    for uid in [222, 333] {
        engine.group_member_update_from_media(
            &uid.to_string(),
            GroupMember {
                name: String::new(),
                avatar: String::new(),
                state: "incall".into(),
                muted: false,
                cam_off: true,
            },
        );
    }
    engine.group_roster(vec![111, 222, 333]);
    for (id, audio_state, video_state) in [("zalo-a-long-id", 1, 0), ("zalo-b-long-id", 0, 1)] {
        engine.on_zalo_frame(&json!({
            "type":"control","data":{"act":"group_broadcast","data":{
                "id":engine.group.as_ref().unwrap().call_id,
                "userId":if id == "zalo-a-long-id" {222} else {333},
                "fromId":id,"callState":3,"audioState":audio_state,"videoState":video_state
            }}
        }));
    }

    let group = engine.group.as_ref().unwrap();
    assert_eq!(group.members.len(), 2);
    assert_eq!(group.member_id_aliases["zalo-a-long-id"], "222");
    assert_eq!(group.member_id_aliases["zalo-b-long-id"], "333");
    assert_eq!(group.members["222"].name, "Alice");
    assert_eq!(group.members["333"].name, "Bob");
    assert!(group.members["222"].muted);
    assert!(!group.members["222"].cam_off);
    assert!(!group.members["333"].muted);
    assert!(group.members["333"].cam_off);
    assert_eq!(engine.group_members_ui().len(), 2);
}

#[test]
fn group_roster_pairs_invitees_after_anonymous_media_tiles_already_exist() {
    let mut engine = group_engine();
    engine.media = None;
    engine.group_outgoing(&json!({
        "groupInfo":{"name":"Pre-Roster Media Test"},
        "partner":[
            {"id":"zalo-a-long-id","name":"Alice"},
            {"id":"zalo-b-long-id","name":"Bob"}
        ]
    }));
    {
        let group = engine.group.as_mut().unwrap();
        group.phase = GroupPhase::Connected;
        group.local_uid = 111;
        group.host_call = 111;
    }

    // Media receives two SSRCs before ROOM_UPDATED and creates anonymous
    // member entries/tiles; the later complete roster must still re-key them.
    for uid in [222, 333] {
        engine.group_member_update_from_media(
            &uid.to_string(),
            GroupMember {
                name: String::new(),
                avatar: String::new(),
                state: "incall".into(),
                muted: false,
                cam_off: true,
            },
        );
    }
    assert_eq!(engine.group_members_ui().len(), 2); // one visible tile per observed participant

    for (id, uid) in [("zalo-a-long-id", 222), ("zalo-b-long-id", 333)] {
        engine.on_zalo_frame(&json!({
            "type":"control","data":{"act":"group_broadcast","data":{
                "id":engine.group.as_ref().unwrap().call_id,
                "userId":uid,"fromId":id,"callState":3,"audioState":0,"videoState":1
            }}
        }));
    }
    engine.group_roster(vec![111, 222, 333]);

    let group = engine.group.as_ref().unwrap();
    assert_eq!(group.members.len(), 2);
    assert_eq!(group.member_id_aliases["zalo-a-long-id"], "222");
    assert_eq!(group.member_id_aliases["zalo-b-long-id"], "333");
    assert_eq!(group.members["222"].name, "Alice");
    assert_eq!(group.members["333"].name, "Bob");
    assert_eq!(engine.group_members_ui().len(), 2);
}

#[test]
fn complete_roster_order_alone_does_not_assign_multiple_invitees() {
    let mut engine = group_engine();
    engine.media = None;
    engine.group_outgoing(&json!({
        "groupInfo":{"name":"Media Before Roster Test"},
        "partner":[
            {"id":"zalo-a-long-id","name":"Alice"},
            {"id":"zalo-b-long-id","name":"Bob"}
        ]
    }));
    {
        let group = engine.group.as_mut().unwrap();
        group.phase = GroupPhase::Connected;
        group.local_uid = 111;
        group.host_call = 111;
    }
    // Media discovery order differs from the complete room roster order.
    for uid in [333, 222] {
        engine.group_member_update_from_media(
            &uid.to_string(),
            GroupMember {
                name: String::new(),
                avatar: String::new(),
                state: "incall".into(),
                muted: false,
                cam_off: false,
            },
        );
    }

    engine.group_roster(vec![111, 222, 333]);

    let group = engine.group.as_ref().unwrap();
    assert!(group.member_id_aliases.is_empty());
    assert_eq!(group.members.len(), 4);
    assert_eq!(engine.group_members_ui().len(), 2);
}

#[test]
fn group_sfu_uid_arriving_before_zalo_broadcast_is_paired_later() {
    let mut engine = group_engine();
    engine.media = None;
    engine.group_outgoing(&json!({
        "groupInfo":{"name":"Reverse Arrival Test"},
        "partner":[{"id":"zalo-a-long-id","name":"Alice"}]
    }));
    {
        let group = engine.group.as_mut().unwrap();
        group.phase = GroupPhase::Connected;
        group.local_uid = 111;
        group.host_call = 111;
    }
    engine.group_member_update_from_media(
        "222",
        GroupMember {
            name: String::new(),
            avatar: String::new(),
            state: "incall".into(),
            muted: false,
            cam_off: true,
        },
    );
    engine.group_roster(vec![111, 222]);
    engine.on_zalo_frame(&json!({
        "type":"control","data":{"act":"group_broadcast","data":{
            "id":engine.group.as_ref().unwrap().call_id,
            "fromId":"zalo-a-long-id","callState":3,"audioState":1,"videoState":1
        }}
    }));
    let group = engine.group.as_ref().unwrap();
    assert_eq!(group.members.len(), 1);
    assert_eq!(group.member_id_aliases["zalo-a-long-id"], "222");
    assert_eq!(group.members["222"].name, "Alice");
    assert!(group.members["222"].muted);
    assert!(group.members["222"].cam_off);
}

#[test]
fn group_sfu_roster_adds_members_and_removes_departed_members() {
    let mut engine = group_engine();
    engine.media = None;
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"local":{"id":111}}
    }));
    engine.group_outgoing(&json!({
        "groupInfo":{"name":"Roster Test"},
        "partner":[{"id":"222","name":"Member 222"}]
    }));
    {
        let group = engine.group.as_mut().unwrap();
        group.phase = GroupPhase::Connected;
        group.local_uid = 111;
        group.host_call = 111;
        group.started_at = Some(Instant::now());
        group.deadline = Some(Instant::now() + Duration::from_secs(30));
    }

    engine.group_roster(vec![111, 222, 333]);
    let group = engine.group.as_ref().unwrap();
    assert!(group.flags.answered);
    assert!(group.deadline.is_none());
    assert_eq!(group.members["222"].state, "incall");
    assert_eq!(group.members["333"].state, "incall");

    engine.group_roster(vec![111, 333]);
    let group = engine.group.as_ref().unwrap();
    assert_eq!(group.members["222"].state, "left");
    assert_eq!(group.members["333"].state, "incall");

    engine.on_group_media_event(GroupMediaEvent::PeerEnd(2));
    assert!(engine.group.is_none());
    assert_eq!(engine.phase, CallPhase::Idle);
}

#[test]
fn group_member_join_reasserts_local_camera_state_after_delay() {
    let mut engine = group_engine();
    engine.media = None;
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"local":{"id":111}}
    }));
    engine.group_outgoing(&json!({
        "type":6,
        "groupInfo":{"name":"Camera Reassert Test"},
        "partner":[{"id":"222","name":"Member 222"}]
    }));
    {
        let group = engine.group.as_mut().unwrap();
        group.phase = GroupPhase::Connected;
        group.local_uid = 111;
        group.host_call = 111;
        group.camera.on = true;
        group.deadline = None;
        group.next_ping_at = Some(Instant::now() + Duration::from_secs(60));
    }

    engine.group_member_update(
        "222",
        GroupMember {
            name: "Member 222".into(),
            avatar: String::new(),
            state: "incall".into(),
            muted: false,
            cam_off: false,
        },
    );
    let immediate = engine.poll_outgoing_frames();
    assert!(immediate
        .iter()
        .any(|event| { event["type"] == "sendSignal" && event["command"] == 12098 }));
    assert!(engine
        .group
        .as_ref()
        .unwrap()
        .camera_state_reassert_at
        .is_some());

    engine.group.as_mut().unwrap().camera_state_reassert_at = Some(
        Instant::now()
            .checked_sub(Duration::from_millis(1))
            .unwrap(),
    );
    engine.tick();
    let delayed = engine.poll_outgoing_frames();
    assert!(delayed.iter().any(|event| {
        event["type"] == "sendSignal"
            && event["command"] == 12098
            && event["data"]["videoState"] == 0
    }));
    assert!(engine
        .group
        .as_ref()
        .unwrap()
        .camera_state_reassert_at
        .is_none());
}

#[test]
fn first_group_audio_from_member_marks_them_in_call() {
    let mut engine = group_engine();
    engine.media = None;
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"local":{"id":111}}
    }));
    engine.group_outgoing(&json!({
        "groupInfo":{"name":"Audio Member Test"},
        "partner":[{"id":"222","name":"Member 222"}]
    }));
    {
        let group = engine.group.as_mut().unwrap();
        group.phase = GroupPhase::Connected;
        group.local_uid = 111;
        group.host_call = 111;
        group.members.get_mut("222").unwrap().state = "ringing".into();
    }

    engine.on_group_media_event(GroupMediaEvent::MemberAudio(222));
    let member = &engine.group.as_ref().unwrap().members["222"];
    assert_eq!(member.state, "incall");
    assert_eq!(member.name, "Member 222");
}

#[test]
fn zalo_device_config_maps_auto_and_explicit_audio_devices() {
    let preferences = crate::devices::DevicePrefs {
        mic: "stored-mic".into(),
        speaker: "stored-speaker".into(),
        ..Default::default()
    };
    assert_eq!(
        zalo_audio_device_selection(
            &json!({
                "autoAudioInput":false,
                "autoAudioOutput":false,
                "defaultAudInputDevice":{"id":"usb-mic"},
                "defaultAudOutputDevice":{"id":"usb-speaker"}
            }),
            &preferences
        ),
        ("usb-mic".into(), "usb-speaker".into())
    );
    assert_eq!(
        zalo_audio_device_selection(
            &json!({"autoAudioInput":true,"autoAudioOutput":true}),
            &preferences
        ),
        (String::new(), String::new())
    );
    assert_eq!(
        zalo_audio_device_selection(&json!({}), &preferences),
        ("stored-mic".into(), "stored-speaker".into())
    );
}

#[test]
fn stopped_screen_capture_does_not_reactivate_the_share() {
    let mut engine = connected_group_engine(1);
    engine.media = None;
    engine.screen_lifecycle.stop_ack_pending = true;
    engine.activate_screen_share();
    let group = engine.group.as_ref().unwrap();
    assert!(!group.flags.sharing_screen);
    assert!(group.camera.on);
}

#[test]
fn group_broadcast_share_id_also_allocates_the_remote_share() {
    let mut engine = group_engine();
    engine.media = None;
    engine.group_outgoing(&json!({
        "groupInfo":{"name":"Broadcast share"},
        "partner":[{"id":"222","name":"Member 222"},{"id":"777","name":"Share 777"}]
    }));
    {
        let group = engine.group.as_mut().unwrap();
        group.phase = GroupPhase::Connected;
        group.local_uid = 111;
        group.host_call = 111;
        group.call_id = 1234;
        group.members.get_mut("777").unwrap().state = "incall".into();
    }
    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":12098,
        "data":{"callId":1234,"userId":222,"shareScreenId":777}
    }));
    let group = engine.group.as_ref().unwrap();
    assert_eq!(group.share_screen_id, 777);
    assert!(!group.members.contains_key("777"));
}

#[test]
fn group_screen_share_uses_12044_to_allocate_and_release_share_uid() {
    let mut engine = group_engine();
    engine.media = None;
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"local":{"id":111}}
    }));
    engine.group_outgoing(&json!({
        "groupInfo":{"name":"Share Test"},
        "partner":[{"id":"222","name":"Member 222"},{"id":"777","name":"Synthetic Share"}]
    }));
    {
        let group = engine.group.as_mut().unwrap();
        group.phase = GroupPhase::Connected;
        group.local_uid = 111;
        group.host_call = 111;
        group.call_id = 1234;
        group.camera.on = true;
        group.members.get_mut("777").unwrap().state = "incall".into();
    }

    engine.activate_screen_share();
    engine.activate_screen_share();
    let group = engine.group.as_ref().unwrap();
    assert!(group.flags.sharing_screen);
    assert!(
        !group.flags.share_signal_pending,
        "the share is announced when the capture worker starts"
    );
    assert!(group.camera.was_on);
    assert!(
        group.camera.on,
        "camera stream stays alive during group share"
    );
    let initial = engine.poll_outgoing_frames();
    let announced: Vec<_> = initial
        .iter()
        .filter(|event| event["type"] == "sendSignal" && event["command"] == 12044)
        .collect();
    assert_eq!(announced.len(), 1, "one 12044 status=1 request per share");
    assert_eq!(announced[0]["data"]["status"], 1);
    assert_eq!(announced[0]["data"]["videoState"], 0);
    assert!(announced[0]["data"]["data"]
        .as_str()
        .is_some_and(|value| value.contains("\"shareScreenId\":0")));
    // A second caller (status tick or first frame) must not repeat 12044.
    engine.request_group_share_signal();
    assert!(!engine
        .poll_outgoing_frames()
        .iter()
        .any(|event| event["command"] == 12044));

    engine.group_share_response(&json!({
        "data":json_cpp(&json!({"shareScreenId":777}))
    }));
    let group = engine.group.as_ref().unwrap();
    assert_eq!(group.share_screen_id, 777);
    assert!(!group.members.contains_key("777"));
    assert!(engine.group_members_ui().iter().any(|member| {
        member["src"] == "777" && member["screen"] == true && member["state"] == "incall"
    }));
    let allocated = engine.poll_outgoing_frames();
    assert!(allocated.iter().any(|event| {
        event["type"] == "sendSignal"
            && event["command"] == 12044
            && event["data"]["status"] == 1
            && event["data"]["data"]
                .as_str()
                .is_some_and(|value| value.contains("777"))
    }));

    engine.stop_group_screen_share();
    assert!(!engine.group.as_ref().unwrap().flags.sharing_screen);
    assert!(engine.group.as_ref().unwrap().camera.on);
    assert!(!engine.group.as_ref().unwrap().camera.was_on);
    assert!(!engine.group.as_ref().unwrap().members.contains_key("777"));
    let stopped = engine.poll_outgoing_frames();
    assert!(stopped.iter().any(|event| {
        event["type"] == "sendSignal" && event["command"] == 12044 && event["data"]["status"] == 0
    }));
}

#[test]
fn group_screen_share_restores_an_initially_off_camera_bit() {
    let mut engine = group_engine();
    engine.media = None;
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"local":{"id":111}}
    }));
    engine.group_outgoing(&json!({
        "groupInfo":{"name":"Share Test"},
        "partner":[{"id":"222","name":"Member 222"}]
    }));
    {
        let group = engine.group.as_mut().unwrap();
        group.phase = GroupPhase::Connected;
        group.local_uid = 111;
        group.host_call = 111;
        group.call_id = 1234;
        group.camera.on = false;
    }

    engine.activate_screen_share();
    assert!(!engine.group.as_ref().unwrap().camera.on);
    assert!(!engine.group.as_ref().unwrap().camera.was_on);
    assert!(!engine.group.as_ref().unwrap().flags.share_signal_pending);
    assert!(engine.poll_outgoing_frames().iter().any(|event| {
        event["type"] == "sendSignal" && event["command"] == 12044 && event["data"]["status"] == 1
    }));
    engine.stop_group_screen_share();
    assert!(!engine.group.as_ref().unwrap().camera.on);
    assert!(!engine.group.as_ref().unwrap().camera.was_on);
}

fn announced_1to1_share_engine(ui: Option<Box<dyn UiTransport>>) -> EngineCore {
    let mut engine = EngineCore::new(false, false, ui);
    let mut call = test_call(CallPhase::InCall);
    call.camera.on = false;
    engine.call = Some(call);
    engine.phase = CallPhase::InCall;
    engine.screen_request_id = Some("share-1".into());
    engine.activate_screen_share();
    engine.poll_outgoing_frames();
    engine
}

#[test]
fn a_dismissed_chooser_retracts_an_announced_1to1_share() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = announced_1to1_share_engine(Some(Box::new(CapturingUi(ui.clone()))));
    assert!(engine.call.as_ref().unwrap().camera.sharing_screen);

    let (capture, status) = ScreenCapture::test_stub();
    engine.screen = Some(capture);
    status
        .send(Err(crate::screen::SCREEN_CAPTURE_CANCELLED.to_string()))
        .expect("deliver the cancellation");
    engine.tick();

    assert!(
        !engine.call.as_ref().unwrap().camera.sharing_screen,
        "a dismissed chooser must retract the 1:1 share"
    );
    assert!(engine
        .screen
        .as_ref()
        .is_some_and(ScreenCapture::is_stopping));
    assert!(engine.poll_outgoing_frames().iter().any(|frame| {
        frame["type"] == "sendSignal" && frame["command"] == 12064 && frame["data"]["status"] == 0
    }));
    assert!(
        ui.lock().unwrap().iter().any(|message| {
            message["type"] == "screenStopped" && message["requestId"] == "share-1"
        }),
        "the window must learn a dismissed chooser ended the share"
    );
}

#[test]
fn a_stalled_1to1_share_is_retracted_when_frames_stop() {
    let mut engine = announced_1to1_share_engine(None);
    let (capture, _status) = ScreenCapture::test_stub();
    engine.screen = Some(capture);
    engine.screen_lifecycle.ready_since =
        Instant::now().checked_sub(SCREEN_FIRST_FRAME_TIMEOUT + Duration::from_secs(1));

    engine.tick();
    assert!(
        !engine.call.as_ref().unwrap().camera.sharing_screen,
        "a share that produced no frame must not leave the peer a frozen tile"
    );
    assert!(engine.poll_outgoing_frames().iter().any(|frame| {
        frame["type"] == "sendSignal" && frame["command"] == 12064 && frame["data"]["status"] == 0
    }));
}

#[test]
fn group_share_is_announced_only_after_capture_is_ready() {
    let mut engine = connected_group_engine(1);
    engine.media = None;
    let (capture, status) = ScreenCapture::test_stub();
    engine.screen = Some(capture);

    engine.tick();
    assert!(
        !engine.group.as_ref().unwrap().flags.sharing_screen,
        "the share must not start while the portal chooser is still open"
    );
    assert!(
        !engine
            .poll_outgoing_frames()
            .iter()
            .any(|event| event["type"] == "sendSignal" && event["command"] == 12044),
        "a cancelled portal chooser must never announce a share to the room"
    );

    status.send(Ok(())).expect("deliver the ready status");
    engine.tick();
    assert!(engine.group.as_ref().unwrap().flags.sharing_screen);
    assert!(
        engine.poll_outgoing_frames().iter().any(|event| {
            event["type"] == "sendSignal"
                && event["command"] == 12044
                && event["data"]["status"] == 1
        }),
        "the ready status must announce the share once capture exists"
    );
}

#[test]
fn cancelled_portal_chooser_stops_capture_without_announcing_a_share() {
    let mut engine = connected_group_engine(1);
    engine.media = None;
    let (capture, status) = ScreenCapture::test_stub();
    engine.screen = Some(capture);

    status
        .send(Err(crate::screen::SCREEN_CAPTURE_CANCELLED.to_string()))
        .expect("deliver the cancellation");
    engine.tick();
    assert!(
        !engine.group.as_ref().unwrap().flags.sharing_screen,
        "a dismissed chooser must leave the room without a share"
    );
    assert!(
        engine
            .screen
            .as_ref()
            .is_some_and(ScreenCapture::is_stopping),
        "a dismissed chooser must stop the capture immediately"
    );
    assert!(!engine
        .poll_outgoing_frames()
        .iter()
        .any(|event| event["type"] == "sendSignal" && event["command"] == 12044));
}

#[test]
fn group_share_stops_when_the_room_never_answers_the_share_signal() {
    let mut engine = connected_group_engine(1);
    engine.media = None;
    let (capture, _status) = ScreenCapture::test_stub();
    engine.screen = Some(capture);
    engine.group.as_mut().unwrap().camera.on = false;

    engine.activate_screen_share();
    assert!(engine.group.as_ref().unwrap().flags.sharing_screen);
    engine.tick();
    assert!(
        engine.group.as_ref().unwrap().flags.sharing_screen,
        "a fresh share request must be given time to allocate"
    );

    let engine_now = Instant::now();
    engine.group.as_mut().unwrap().share_requested_at =
        engine_now.checked_sub(GROUP_SHARE_ALLOCATION_TIMEOUT + Duration::from_secs(1));
    engine.tick();
    assert!(
        !engine.group.as_ref().unwrap().flags.sharing_screen,
        "an unanswered share signal must stop the stream"
    );
    assert!(engine.poll_outgoing_frames().iter().any(|event| {
        event["type"] == "sendSignal" && event["command"] == 12044 && event["data"]["status"] == 0
    }));
}

#[test]
fn ipv6_relay_and_p2p_candidates_are_parsed() {
    let v6 = SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, 9000));
    assert_eq!(
        parse_server_addresses(&[json!({"rtpIPv6":"[::1]:9000"})]),
        vec![v6]
    );
    assert_eq!(
        parse_server_addresses(&[json!({
            "rtpaddr":"127.0.0.1:9000",
            "rtpIPv6":"[::1]:9000"
        })]),
        vec![SocketAddr::from(([127, 0, 0, 1], 9000))]
    );
    assert_eq!(
        parse_p2p_candidates(Some(&json!([{"ip":"::1","port":9300}]))),
        vec![SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, 9300))]
    );
}

#[test]
fn long_group_ids_stay_text_in_room_signal_payloads() {
    let mut engine = group_engine();
    let group_id = "12345678901234567890";
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"local":{"id":111}}
    }));
    engine.group_outgoing(&json!({
        "type":6,
        "groupInfo":{"id":group_id,"name":"Long id"},
        "partner":[{"id":"222","name":"Member"}]
    }));
    let initial = engine.poll_outgoing_frames();
    assert_eq!(
        command(&initial, "sendSignal", 12433)["data"]["groupId"],
        group_id
    );

    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":12433,"data":{
            "callId":123_456,"hostCall":111,
            "data":{
                "status":0,"callId":123_456,"groupId":group_id,"interval":10,
                "callSetting":{
                    "session":"012345678901234567890123456789",
                    "servers":[{"rtpaddr":"127.0.0.1:9100","rtcpaddr":"127.0.0.1:9101"}],
                    "zrtcConfig":{}
                },
                "toId":[222],"noise":["222"]
            }
        }
    }));
    let joined = engine.poll_outgoing_frames();
    assert_eq!(
        command(&joined, "sendSignal", 12434)["data"]["groupId"],
        group_id
    );
    let join = command(&joined, "sendSignal", 12043);
    let data: Value = serde_json::from_str(join["data"]["data"].as_str().unwrap()).unwrap();
    assert_eq!(data["groupId"], group_id);
}

#[test]
fn outgoing_group_audio_call_starts_with_the_camera_off() {
    let mut engine = group_engine();
    engine.group_outgoing(&json!({
        "type":5,
        "groupInfo":{"name":"Audio Group"},
        "partner":[{"id":"222","name":"Member"}]
    }));
    let group = engine.group.as_ref().unwrap();
    assert_eq!(group.call_type, 0);
    assert!(!group.camera.on);
}

#[test]
fn outgoing_group_video_call_preserves_camera_intent() {
    let mut engine = group_engine();
    engine.group_outgoing(&json!({
        "type":6,
        "groupInfo":{"name":"Video Group"},
        "partner":[{"id":"222","name":"Member"}]
    }));
    let group = engine.group.as_ref().unwrap();
    assert_eq!(group.call_type, 1);
    assert!(group.camera.on);
}

#[test]
fn outgoing_group_call_negotiates_sfu_and_sends_group_join_signal() {
    let mut engine = group_engine();
    engine.on_zalo_frame(&json!({
        "type":"request","command":"makeCall",
        "data":{
            "type":6,
            "groupInfo":{"id":"group-9","name":"Group Nine","avatar":"group.png","maxUsers":8},
            "partner":[{"id":"zalo-2","name":"Member Two","avatar":"member.png"}]
        }
    }));
    let initial = engine.poll_outgoing_frames();
    let request = command(&initial, "sendSignal", 12433);
    assert_eq!(request["data"]["groupId"], "group-9");
    assert_eq!(request["data"]["typeRequest"], 1);
    let request_payload: Value =
        serde_json::from_str(request["data"]["data"].as_str().unwrap()).unwrap();
    assert_eq!(request_payload["groupName"], "Group Nine");
    assert_eq!(request_payload["noiseId"][0], "zalo-2");
    assert_eq!(engine.group.as_ref().unwrap().phase, GroupPhase::Calling);

    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":12433,
        "data":{
            "callId":123_456,
            "hostCall":111,
            "data":{
                "status":0,
                "callId":123_456,
                "groupId":789,
                "interval":10,
                "callSetting":{
                    "session":"012345678901234567890123456789",
                    "servers":[{
                        "rtpaddr":"127.0.0.1:9100",
                        "rtcpaddr":"127.0.0.1:9101"
                    }],
                    "zrtcConfig":{}
                }
            }
        }
    }));
    let joined = engine.poll_outgoing_frames();
    let join = command(&joined, "sendSignal", 12434);
    assert_eq!(join["data"]["callId"], 123_456);
    assert_eq!(join["data"]["groupId"], "789");
    assert_eq!(join["data"]["session"], "012345678901234567890123456789");
    let join_payload: Value = serde_json::from_str(join["data"]["data"].as_str().unwrap()).unwrap();
    assert_eq!(join_payload["rtpAddress"], "127.0.0.1:9100");
    let nested: Value = serde_json::from_str(join_payload["data"].as_str().unwrap()).unwrap();
    assert_eq!(nested["hostCall"], 111);
    assert_eq!(nested["noiseId"][0], "zalo-2");
    assert!(joined
        .iter()
        .any(|frame| frame["type"] == "sendSignal" && frame["command"] == 12098));
    assert_eq!(engine.group.as_ref().unwrap().phase, GroupPhase::Connected);
    assert!(engine.group.as_ref().unwrap().camera.on);

    engine.group.as_mut().unwrap().next_ping_at =
        Some(Instant::now().checked_sub(Duration::from_secs(1)).unwrap());
    engine.tick();
    let ping = engine.poll_outgoing_frames();
    assert_eq!(
        command(&ping, "sendSignal", 12097)["data"]["callId"],
        123_456
    );

    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"group_broadcast",
            "data":{"id":123_456,"fromId":222,"callState":3,"audioState":1,"videoState":1}
        }
    }));
    let group = engine.group.as_ref().unwrap();
    assert!(group.flags.answered);
    assert!(group.deadline.is_none());
    assert!(group.members["222"].muted);

    engine.group_hangup("local");
    let ended = engine.poll_outgoing_frames();
    assert_eq!(
        command(&ended, "sendSignal", 12438)["data"]["callId"],
        123_456
    );
    assert_eq!(command(&ended, "sendSignal", 12446)["data"]["status"], 50);
    assert_eq!(engine.phase, CallPhase::Idle);
    assert!(engine.group.is_none());
}

#[test]
fn incoming_group_call_can_be_accepted_or_rejected_through_ui_actions() {
    let mut engine = group_engine();
    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"group_request",
            "data":{
                "id":654_321,
                "hostCall":222,
                "receiverId":111,
                "groupId":987,
                "callType":1,
                "groupName":"Incoming Group",
                "groupAvatar":"incoming.png",
                "interval":10,
                "callSetting":{
                    "session":"012345678901234567890123456789",
                    "servers":[{
                        "rtpaddr":"127.0.0.1:9200",
                        "rtcpaddr":"127.0.0.1:9201"
                    }],
                    "zrtcConfig":{}
                },
                "partnerInfo":[{"userId":222,"name":"Host","avatar":"host.png","callState":3}]
            }
        }
    }));
    let incoming = engine.poll_outgoing_frames();
    let ring = command(&incoming, "sendSignal", 12439);
    assert_eq!(ring["data"]["status"], 1);
    assert_eq!(ring["data"]["calleeId"], 111);
    assert_eq!(ring["data"]["callType"], 1);
    assert_eq!(engine.group.as_ref().unwrap().phase, GroupPhase::Incoming);
    assert_eq!(engine.group.as_ref().unwrap().members["222"].name, "Host");

    let accept: UiAction = serde_json::from_value(json!({
        "action":"accept","camStartOff":true
    }))
    .unwrap();
    engine.on_ui_action(&accept);
    let accepted = engine.poll_outgoing_frames();
    let answer = command(&accepted, "sendSignal", 12436);
    assert_eq!(answer["data"]["status"], 0);
    assert_eq!(answer["data"]["calleeId"], 111);
    assert_eq!(answer["data"]["callType"], 1);
    assert!(accepted
        .iter()
        .any(|frame| frame["type"] == "sendSignal" && frame["command"] == 12098));
    assert_eq!(engine.group.as_ref().unwrap().phase, GroupPhase::Connected);
    assert!(!engine.group.as_ref().unwrap().camera.on);

    engine.group_hangup("local");
    let ended = engine.poll_outgoing_frames();
    assert_eq!(
        command(&ended, "sendSignal", 12043)["data"]["callId"],
        654_321
    );
    assert_eq!(command(&ended, "sendSignal", 12043)["data"]["status"], 1);
    assert!(!ended
        .iter()
        .any(|frame| frame["type"] == "sendSignal" && frame["command"] == 12438));

    let mut rejected = group_engine();
    rejected.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"group_request",
            "data":{
                "id":654_322,"hostCall":222,"receiverId":111,"groupId":987,
                "callSetting":{
                    "session":"012345678901234567890123456789",
                    "servers":[{"rtpaddr":"127.0.0.1:9200","rtcpaddr":"127.0.0.1:9201"}],
                    "zrtcConfig":{}
                }
            }
        }
    }));
    rejected.poll_outgoing_frames();
    let reject: UiAction = serde_json::from_value(json!({"action":"reject"})).unwrap();
    rejected.on_ui_action(&reject);
    let declined = rejected.poll_outgoing_frames();
    assert_eq!(command(&declined, "sendSignal", 12436)["data"]["status"], 3);
    assert!(rejected.group.is_none());
}

#[test]
fn incoming_group_ring_timeout_answers_not_pickup() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = EngineCore::new(false, true, Some(Box::new(CapturingUi(ui.clone()))));
    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"group_request",
            "data":{
                "id":654_323,"hostCall":222,"receiverId":111,"groupId":987,
                "callType":1,
                "callSetting":{
                    "session":"012345678901234567890123456789",
                    "servers":[{"rtpaddr":"127.0.0.1:9200","rtcpaddr":"127.0.0.1:9201"}],
                    "zrtcConfig":{}
                }
            }
        }
    }));
    engine.poll_outgoing_frames();
    engine.group.as_mut().unwrap().deadline = Some(
        Instant::now()
            .checked_sub(Duration::from_millis(1))
            .unwrap(),
    );
    engine.tick();
    let frames = engine.poll_outgoing_frames();
    let answer = command(&frames, "sendSignal", 12436);
    assert_eq!(answer["data"]["status"], 6);
    assert!(engine.group.is_none());
    let messages = ui.lock().unwrap();
    assert!(messages
        .iter()
        .any(|message| message["type"] == "close" && message["statusCode"] == "groupNoAnswer"));
}

#[test]
fn group_connecting_timeout_reports_not_pickup_not_decline() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = connected_group_engine_with_ui(1, Some(Box::new(CapturingUi(ui.clone()))));
    if let Some(group) = engine.group.as_mut() {
        group.phase = GroupPhase::Connecting;
        group.deadline = Some(
            Instant::now()
                .checked_sub(Duration::from_millis(1))
                .unwrap(),
        );
    }
    engine.tick();
    let frames = engine.poll_outgoing_frames();
    let answer = command(&frames, "sendSignal", 12436);
    assert_eq!(answer["data"]["status"], 6);
    assert!(engine.group.is_none());
    assert!(ui
        .lock()
        .unwrap()
        .iter()
        .any(|message| message["type"] == "close" && message["statusCode"] == "groupJoinRejected"));
}

#[test]
fn incoming_group_call_rejects_missing_negative_and_overflow_ids() {
    for id in [None, Some(-1_i64), Some(4_294_967_296_i64)] {
        let mut engine = group_engine();
        let mut data = json!({
            "type":"control",
            "data":{"act":"group_request","data":{
                "hostCall":222,"receiverId":111,"groupId":987,
                "callSetting":{"session":"session","servers":[],"zrtcConfig":{}}
            }}
        });
        if let Some(id) = id {
            data["data"]["data"]["id"] = json!(id);
        }
        engine.on_zalo_frame(&data);
        assert!(engine.group.is_none());
        assert_eq!(engine.poll_outgoing_frames(), Vec::<Value>::new());
    }
}

#[derive(Default)]
struct CapturingUi(std::sync::Arc<std::sync::Mutex<Vec<Value>>>);

impl UiTransport for CapturingUi {
    fn try_recv_action(&self) -> Option<UiAction> {
        None
    }
    fn send_message(&self, message: &Value) {
        self.0.lock().unwrap().push(message.clone());
    }
    fn send_video_frame(&self, _key: bool, _codec: &str, _data: &[u8], _src: Option<u32>) {}
    fn send_local_video_frame(&self, _key: bool, _codec: &str, _data: &[u8], _src: Option<u32>) {}
}

fn connected_group_engine_with_ui(call_type: u8, ui: Option<Box<dyn UiTransport>>) -> EngineCore {
    let mut members = HashMap::new();
    for key in ["222", "zalo-2"] {
        members.insert(
            key.to_string(),
            GroupMember {
                name: "Member Two".into(),
                avatar: String::new(),
                state: "incall".into(),
                muted: false,
                cam_off: false,
            },
        );
    }
    let mut member_id_aliases = HashMap::new();
    member_id_aliases.insert("zalo-2".to_string(), "222".to_string());
    let mut engine = EngineCore::new(false, true, ui);
    engine.phase = CallPhase::InCall;
    engine.group = Some(GroupCall {
        role: GroupRole::Caller,
        phase: GroupPhase::Connected,
        call_id: 7_777,
        host_call: 111,
        group_id: 789,
        group_id_str: "789".into(),
        local_uid: 111,
        call_type,
        sess_id: "012345678901234567890123456789".into(),
        servers: Vec::new(),
        config: json!({}),
        title: "Group".into(),
        avatar: String::new(),
        max_users: 8,
        invited: vec!["zalo-2".into()],
        members,
        invite_by_uid: HashMap::new(),
        member_id_aliases,
        pending_member_ids: VecDeque::new(),
        pending_sfu_uids: VecDeque::new(),
        observed_sfu_uids: HashSet::new(),
        deadline: None,
        started_at: Some(Instant::now()),
        next_ping_at: None,
        ping_pending_since: None,
        ping_misses: 0,
        camera_state_reassert_at: None,
        ping_interval: Duration::from_secs(10),
        audio: GroupAudioFlags::default(),
        camera: GroupCameraFlags {
            on: true,
            was_on: true,
        },
        flags: GroupCallFlags {
            answered: true,
            sharing_screen: false,
            share_signal_pending: false,
        },
        share_screen_id: 0,
        share_owner: 0,
        share_name: String::new(),
        share_avatar: String::new(),
        share_last_frame_at: None,
        share_requested_at: None,
        disconnected_since: HashMap::new(),
    });
    engine
}

fn connected_group_engine(call_type: u8) -> EngineCore {
    connected_group_engine_with_ui(call_type, None)
}

#[test]
fn json_string_data_is_parsed_for_update_commands() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = EngineCore::new(false, false, Some(Box::new(CapturingUi(ui.clone()))));
    engine.on_zalo_frame(&json!({
        "type": "update",
        "command": "updateLang",
        "data": "{\"language\":\"vi\"}"
    }));
    let messages = ui.lock().unwrap().clone();
    assert!(
        messages
            .iter()
            .any(|message| message["type"] == "language" && message["locale"] == "vi"),
        "{messages:?}"
    );
}

#[test]
fn double_hangup_emits_one_free_state() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = EngineCore::new(false, false, Some(Box::new(CapturingUi(ui.clone()))));
    engine.call = Some(test_call(CallPhase::InCall));
    engine.phase = CallPhase::InCall;

    engine.hangup("local");
    engine.hangup("local");

    let frames = engine.poll_outgoing_frames();
    let signals_409 = frames
        .iter()
        .filter(|frame| frame["type"] == "sendSignal" && frame["command"] == 409)
        .count();
    let signals_406 = frames
        .iter()
        .filter(|frame| frame["type"] == "sendSignal" && frame["command"] == 406)
        .count();
    assert_eq!(signals_409, 1);
    assert_eq!(signals_406, 1);

    let free_states = frames
        .iter()
        .filter(|frame| {
            frame["type"] == "update"
                && frame["command"] == "callState"
                && frame["data"]["state"] == "free"
        })
        .count();
    assert_eq!(free_states, 1);

    let messages = ui.lock().unwrap();
    let closes = messages
        .iter()
        .filter(|message| message["type"] == "close")
        .count();
    assert_eq!(closes, 1);
}

#[test]
fn group_ping_timeout_counts_three_misses() {
    let now = Instant::now();
    let interval = Duration::from_secs(10);
    let stale = now.checked_sub(Duration::from_secs(21)).unwrap();

    assert_eq!(
        group_ping_missed(0, Some(stale), interval, now, 20_000),
        GroupPingDecision::Miss
    );
    assert_eq!(
        group_ping_missed(1, Some(stale), interval, now, 20_000),
        GroupPingDecision::Miss
    );
    assert_eq!(
        group_ping_missed(2, Some(stale), interval, now, 20_000),
        GroupPingDecision::End
    );
    assert_eq!(
        group_ping_missed(0, Some(stale), interval, now, 5_000),
        GroupPingDecision::Miss,
        "flowing media keeps a missed ping from ending the room"
    );
    assert_eq!(
        group_ping_missed(0, Some(now), interval, now, 20_000),
        GroupPingDecision::Wait
    );
    assert_eq!(
        group_ping_missed(0, None, interval, now, 20_000),
        GroupPingDecision::Wait
    );
}

#[test]
fn group_ping_error_ends_the_room_only_when_media_is_idle() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = connected_group_engine_with_ui(1, Some(Box::new(CapturingUi(ui.clone()))));
    assert!(engine.media.is_some(), "group engine media backend");

    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":12097,
        "data":{"callId":7_777,"data":{"error":-2}}
    }));

    assert!(
        engine.group.is_none(),
        "an idle room must end on ping error"
    );
    let frames = engine.poll_outgoing_frames();
    assert!(frames.iter().any(|frame| {
        frame["type"] == "update"
            && frame["command"] == "callState"
            && frame["data"]["state"] == "free"
    }));
    let messages = ui.lock().unwrap();
    assert!(messages
        .iter()
        .any(|message| message["type"] == "close" && message["statusCode"] == "groupEnded"));
}

#[test]
fn group_ping_error_keeps_the_room_while_media_flows() {
    let mut engine = connected_group_engine(1);
    let media = engine.media.as_ref().expect("group engine media backend");
    media.mark_media_connected();

    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":12097,
        "data":{"callId":7_777,"data":{"error":-2}}
    }));

    assert!(engine.group.is_some(), "active media must keep the room");
    let frames = engine.poll_outgoing_frames();
    assert!(!frames.iter().any(|frame| {
        frame["type"] == "update"
            && frame["command"] == "callState"
            && frame["data"]["state"] == "free"
    }));
}

#[test]
fn ui_audio_auto_gain_toggle_updates_media_state() {
    let mut engine = engine();
    let Some(media) = engine.media.as_ref() else {
        return;
    };
    assert!(media.mic_auto_gain());
    let action: UiAction =
        serde_json::from_value(json!({"action":"micAutoGain","on":false})).unwrap();
    engine.on_ui_action(&action);
    assert!(!engine
        .media
        .as_ref()
        .expect("media backend")
        .mic_auto_gain());
}

#[test]
fn ini_audio_and_screen_keys_reach_media_config() {
    let mut engine = engine();
    engine.config =
        crate::config::CallConfig::from_overrides(json!({"audioBitrate":24,"shrScreenFps":15}));
    let effective = engine.effective_config(&json!({"maxBitrate":500}));
    assert_eq!(effective["audioBitrate"], 24);
    assert_eq!(effective["shrScreenFps"], 15);
    assert_eq!(effective["maxBitrate"], 500);
}

#[test]
fn screen_share_settings_follow_session_config() {
    assert_eq!(screen_share_settings(&json!({}), 1500), (30, 1_500_000));
    assert_eq!(
        screen_share_settings(&json!({"maxShrScreenBr":2500,"shrScreenFps":15}), 1500),
        (15, 2_500_000)
    );
    assert_eq!(
        screen_share_settings(&json!({"shrScreenFps":5}), 1200),
        (15, 1_200_000)
    );
    assert_eq!(
        screen_share_settings(&json!({"shrScreenFps":60}), 1200),
        (30, 1_200_000)
    );
}

#[test]
fn screen_watchdog_expires_without_first_frame() {
    let now = Instant::now();
    let ready_old = now.checked_sub(Duration::from_secs(11)).unwrap();
    let ready_recent = now.checked_sub(Duration::from_secs(5)).unwrap();

    assert!(screen_watchdog_expired(Some(ready_old), false, now));
    assert!(!screen_watchdog_expired(Some(ready_recent), false, now));
    assert!(!screen_watchdog_expired(None, false, now));
    assert!(!screen_watchdog_expired(Some(ready_old), true, now));
}

#[test]
fn host_invites_through_zalo_picker_and_sends_group_add_user() {
    let mut engine = connected_group_engine(1);
    let invite: UiAction = serde_json::from_value(json!({"action":"inviteMembers"})).unwrap();
    engine.on_ui_action(&invite);
    let request = engine
        .poll_outgoing_frames()
        .into_iter()
        .find(|frame| frame["type"] == "request" && frame["command"] == "addUser")
        .expect("host invite asks Zalo for its member picker");
    assert_eq!(request["data"]["groupId"], "789");
    assert_eq!(request["data"]["maxUsers"], 8);
    assert!(request["data"]["partners"]
        .as_array()
        .unwrap()
        .iter()
        .any(|id| id == "zalo-2"));

    engine.on_zalo_frame(&json!({
        "type":"response","command":"addUser",
        "data":{"groupId":"789","calleeIds":[{"userId":"zalo-3","avatar":"new.png"}]}
    }));
    let frames = engine.poll_outgoing_frames();
    let add = command(&frames, "sendSignal", 12435);
    assert_eq!(add["data"]["callId"], 7_777);
    assert_eq!(add["data"]["hostCall"], 111);
    assert_eq!(add["data"]["partners"], "[\"zalo-3\"]\n");
    let nested: Value = serde_json::from_str(add["data"]["data"].as_str().unwrap()).unwrap();
    assert_eq!(nested["noiseId"][0], "zalo-3");
    let group = engine.group.as_ref().unwrap();
    assert!(group.invited.iter().any(|id| id == "zalo-3"));
    assert_eq!(group.members["zalo-3"].state, "calling");
    assert_eq!(group.members["zalo-3"].avatar, "new.png");

    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":12435,
        "data":{"data":{"toId":[333],"noise":["zalo-3"]}}
    }));
    let group = engine.group.as_ref().unwrap();
    assert_eq!(group.member_id_aliases["zalo-3"], "333");
}

#[test]
fn group_member_states_follow_server_control_events() {
    let mut engine = connected_group_engine(1);
    engine.group.as_mut().unwrap().members.insert(
        "333".into(),
        GroupMember {
            name: "Other".into(),
            avatar: String::new(),
            state: "incall".into(),
            muted: false,
            cam_off: false,
        },
    );
    for (act, expected) in [
        ("group_busy", "busy"),
        ("group_reject", "declined"),
        ("group_not_pickup", "notPickup"),
        ("group_not_ringring", "notRingring"),
        ("group_disconnected", "disconnected"),
        ("group_leave_call", "left"),
    ] {
        engine.on_zalo_frame(&json!({
            "type":"control","data":{
                "act":act,
                "data":{"id":7_777,"userId":222}
            }
        }));
        assert_eq!(
            engine.group.as_ref().unwrap().members["222"].state,
            expected,
            "{act}"
        );
    }
    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"group_kick",
            "data":{"id":7_777,"userId":222}
        }
    }));
    assert_eq!(engine.group.as_ref().unwrap().members["222"].state, "left");
}

#[test]
fn host_mutes_and_removes_members_with_broadcast_state() {
    let mut engine = connected_group_engine(1);
    let mute: UiAction = serde_json::from_value(json!({
        "action":"muteMember","userId":"zalo-2","on":true
    }))
    .unwrap();
    engine.on_ui_action(&mute);
    let frames = engine.poll_outgoing_frames();
    let broadcast = command(&frames, "sendSignal", 12098);
    assert_eq!(broadcast["data"]["userId"], 222);
    assert_eq!(broadcast["data"]["audioState"], 1);
    assert_eq!(broadcast["data"]["callState"], 3);
    assert!(engine.group.as_ref().unwrap().members["222"].muted);

    let remove: UiAction = serde_json::from_value(json!({
        "action":"removeMember","userId":"zalo-2"
    }))
    .unwrap();
    engine.on_ui_action(&remove);
    let frames = engine.poll_outgoing_frames();
    let remove = command(&frames, "sendSignal", 12098);
    assert_eq!(remove["data"]["callId"], 7_777);
    assert_eq!(remove["data"]["callState"], 4);
    assert_eq!(remove["data"]["userId"], 222);
    assert_eq!(engine.group.as_ref().unwrap().members["222"].state, "left");
}

#[test]
fn screen_share_rejects_audio_group_and_a_second_sharer() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = connected_group_engine_with_ui(0, Some(Box::new(CapturingUi(ui.clone()))));
    let start: UiAction = serde_json::from_value(json!({
        "action":"screen","on":true,"requestId":"r1","source":"monitor"
    }))
    .unwrap();
    engine.on_ui_action(&start);
    let messages = ui.lock().unwrap();
    let state = messages
        .iter()
        .find(|message| message["type"] == "screenError")
        .expect("audio group cannot share");
    assert_eq!(state["message"], "Screen sharing requires a video call");
    drop(messages);

    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = connected_group_engine_with_ui(1, Some(Box::new(CapturingUi(ui.clone()))));
    engine.group.as_mut().unwrap().share_screen_id = 222;
    engine.on_ui_action(&start);
    let messages = ui.lock().unwrap();
    let state = messages
        .iter()
        .find(|message| message["type"] == "screenError")
        .expect("one participant shares at a time");
    assert_eq!(
        state["message"],
        "Another participant is sharing their screen"
    );
}

#[test]
fn device_requests_reply_with_the_zalo_device_list_shape() {
    let mut listed = engine();
    listed.on_zalo_frame(&json!({"type":"request","command":"getListDevice","data":null}));
    let frames = listed.poll_outgoing_frames();
    let response = frames
        .iter()
        .find(|frame| frame["type"] == "response" && frame["command"] == "listDevice")
        .expect("device list response");
    for key in [
        "defaultAudInputDevice",
        "defaultAudOutputDevice",
        "defaultVidDevice",
        "otherAudInputDevice",
        "otherAudOutputDevice",
        "otherVidDevice",
        "autoAudioInput",
        "autoAudioOutput",
    ] {
        assert!(response["data"].get(key).is_some(), "missing {key}");
    }

    let mut checked = engine();
    checked.on_zalo_frame(&json!({"type":"request","command":"checkDevice","data":null}));
    let frames = checked.poll_outgoing_frames();
    let check = frames
        .iter()
        .find(|frame| frame["type"] == "response" && frame["command"] == "checkDevice")
        .expect("device check response");
    assert_eq!(check["data"]["error"], 0);
    assert!(check["data"]["microphone"].is_boolean());
}

#[test]
fn host_ending_the_room_finishes_every_connected_member() {
    let mut engine = connected_group_engine(1);
    {
        let group = engine.group.as_mut().unwrap();
        group.role = GroupRole::Callee;
        group.local_uid = 111;
        group.host_call = 222;
        group.members.insert(
            "222".into(),
            GroupMember {
                name: "Host".into(),
                avatar: String::new(),
                state: "incall".into(),
                muted: false,
                cam_off: false,
            },
        );
    }
    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"group_end_call",
            "data":{"id":7_777,"userId":222}
        }
    }));
    assert!(engine.group.is_none());
    assert_eq!(engine.phase, CallPhase::Idle);
}

#[test]
fn group_state_answer_refreshes_the_room_roster() {
    let mut engine = connected_group_engine(1);
    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":12445,
        "data":{"data":{
            "callId":7_777,
            "partners":[
                {"userId":222,"callState":3,"audioState":1,"videoState":0,
                 "name":"Member Two","avatar":"two.png"},
                {"userId":444,"callState":2,"audioState":0,"videoState":1,
                 "name":"Busy Member"}
            ]
        }}
    }));
    let group = engine.group.as_ref().unwrap();
    assert_eq!(group.members["222"].state, "incall");
    assert!(group.members["222"].muted);
    assert_eq!(group.members["222"].name, "Member Two");
    assert_eq!(group.members["444"].state, "busy");
    assert_eq!(group.members["444"].name, "Busy Member");

    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":12445,
        "data":{"data":{
            "callId":9_999,
            "partners":[{"userId":555,"callState":3,"name":"Other Call"}]
        }}
    }));
    assert!(!engine.group.as_ref().unwrap().members.contains_key("555"));
}

#[test]
fn remote_group_share_start_and_stop_update_the_share_uid() {
    let mut engine = connected_group_engine(1);
    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":12044,
        "data":{"callId":7_777,"status":1,"userId":444,
                "data":{"shareScreenId":444}}
    }));
    assert_eq!(engine.group.as_ref().unwrap().share_screen_id, 444);
    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":12044,
        "data":{"callId":7_777,"status":0,"userId":444,
                "data":{"shareScreenId":444}}
    }));
    assert_eq!(engine.group.as_ref().unwrap().share_screen_id, 0);
}

#[test]
fn hide_request_is_forwarded_to_the_call_window() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = EngineCore::new(false, false, Some(Box::new(CapturingUi(ui.clone()))));
    engine.on_zalo_frame(&json!({"type":"request","command":"hide","data":null}));
    assert!(ui
        .lock()
        .unwrap()
        .iter()
        .any(|message| message["type"] == "hide"));
}

#[test]
fn incoming_group_call_is_refused_while_busy() {
    let mut engine = connected_group_engine(1);
    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"group_request",
            "data":{
                "id":654_999,"hostCall":222,"receiverId":111,"groupId":987,
                "callType":1,
                "callSetting":{"session":"session","servers":[],"zrtcConfig":{}}
            }
        }
    }));
    let frames = engine.poll_outgoing_frames();
    let rejected = command(&frames, "sendSignal", 12436);
    assert_eq!(rejected["data"]["callId"], 654_999);
    assert_eq!(rejected["data"]["status"], 2);
    assert_eq!(engine.group.as_ref().unwrap().call_id, 7_777);
}

#[test]
fn remote_busy_answer_closes_with_a_busy_reason() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = EngineCore::new(false, false, Some(Box::new(CapturingUi(ui.clone()))));
    engine.call = Some(test_call(CallPhase::Outgoing));
    engine.phase = CallPhase::Outgoing;
    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"answer",
            "data":{"callId":1,"status":2,"params":{"status":2}}
        }
    }));
    assert!(engine.call.is_none());
    let messages = ui.lock().unwrap();
    assert!(messages
        .iter()
        .any(|message| { message["type"] == "close" && message["statusCode"] == "recipientBusy" }));
}

#[test]
fn init_log_path_redirects_the_call_log_for_qos_upload() {
    let path = std::env::temp_dir().join(format!("zcall-calllog-{}.log", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let mut engine = engine();
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init",
        "data":{"local":{"id":111},"logPath":path.to_string_lossy()}
    }));
    engine.on_zalo_frame(&json!({"type":"request","command":"unknownProbe","data":null}));
    let log = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(log.contains("call log switched"), "log: {log}");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn finished_calls_request_qos_upload_from_zalo() {
    let mut engine = engine();
    engine.call = Some(test_call(CallPhase::InCall));
    engine.phase = CallPhase::InCall;
    engine.hangup("local");
    let frames = engine.poll_outgoing_frames();
    let upload = frames
        .iter()
        .find(|frame| frame["type"] == "request" && frame["command"] == "uploadLog")
        .expect("connected call asks Zalo to upload its log");
    assert!(upload["data"]["duration"].as_u64().is_some_and(|d| d > 0));
    assert_eq!(upload["data"]["ownerId"], 1);
    assert_eq!(upload["data"]["partnerId"], 2);

    let mut engine = connected_group_engine(1);
    engine.group.as_mut().unwrap().started_at =
        Some(Instant::now().checked_sub(Duration::from_secs(4)).unwrap());
    engine.group_hangup("local");
    let frames = engine.poll_outgoing_frames();
    let upload = frames
        .iter()
        .find(|frame| frame["type"] == "request" && frame["command"] == "uploadLogGroup")
        .expect("group call asks Zalo to upload its log");
    assert!(upload["data"]["duration"].as_u64().is_some_and(|d| d > 0));
    assert_eq!(upload["data"]["hostCall"], 111);
}

#[test]
fn zalo_device_config_is_dispatched_and_native_device_changes_are_reported() {
    let mut configured = engine();
    let config: UiAction = serde_json::from_value(json!({
        "action":"zaloDeviceConfig","data":{"autoAudioInput":true}
    }))
    .unwrap();
    assert!(
        !configured.on_ui_device_action(&config),
        "zaloDeviceConfig must reach on_ui_zalo_device_config_action"
    );

    let mut selected = engine();
    let select: UiAction = serde_json::from_value(json!({
        "action":"device","kind":"mic","id":"test-mic"
    }))
    .unwrap();
    assert!(selected.on_ui_device_action(&select));
    let frames = selected.poll_outgoing_frames();
    let update = frames
        .iter()
        .find(|frame| frame["type"] == "update" && frame["command"] == "listDevice")
        .expect("device change must be reported to Zalo");
    assert!(update["data"].get("defaultAudInputDevice").is_some());
}

#[test]
fn host_forced_mute_targeting_this_member_applies_locally() {
    let mut engine = connected_group_engine(1);
    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"group_broadcast",
            "data":{"id":7_777,"userId":111,"audioState":1,"callState":3}
        }
    }));
    assert!(engine.group.as_ref().unwrap().audio.muted);

    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"group_unmute",
            "data":{"id":7_777,"userId":111}
        }
    }));
    assert!(!engine.group.as_ref().unwrap().audio.muted);
}

#[test]
fn targeted_leave_state_removes_this_member_from_the_room() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = connected_group_engine_with_ui(1, Some(Box::new(CapturingUi(ui.clone()))));
    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"group_broadcast",
            "data":{"id":7_777,"userId":111,"callState":4,"audioState":0}
        }
    }));
    assert!(engine.group.is_none());
    assert!(ui
        .lock()
        .unwrap()
        .iter()
        .any(|message| { message["type"] == "close" && message["statusCode"] == "groupKicked" }));
}

#[test]
fn incoming_audio_group_rings_with_its_own_call_type() {
    let mut engine = group_engine();
    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"group_request",
            "data":{
                "id":654_321,"hostCall":222,"receiverId":111,"groupId":987,
                "callType":0,
                "callSetting":{
                    "session":"012345678901234567890123456789",
                    "servers":[],"zrtcConfig":{}
                },
                "partnerInfo":[]
            }
        }
    }));
    let frames = engine.poll_outgoing_frames();
    let ring = command(&frames, "sendSignal", 12439);
    let nested: Value = serde_json::from_str(ring["data"]["data"].as_str().unwrap()).unwrap();
    assert_eq!(nested["callType"], 0);
    assert_eq!(engine.group.as_ref().unwrap().call_type, 0);
}

#[test]
fn last_other_member_leaving_ends_the_room_for_this_member() {
    let mut engine = connected_group_engine(1);
    engine.group.as_mut().unwrap().members.remove("zalo-2");
    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"group_broadcast",
            "data":{"id":7_777,"userId":222,"callState":4,"audioState":0}
        }
    }));
    assert!(engine.group.is_none());
    assert_eq!(engine.phase, CallPhase::Idle);
}

#[test]
fn exit_request_stops_the_engine_loop() {
    let mut engine = engine();
    engine.call = Some(test_call(CallPhase::InCall));
    engine.phase = CallPhase::InCall;
    engine.on_zalo_frame(&json!({"type":"request","command":"exit","data":null}));
    assert!(engine.exit_requested());
    assert!(engine.call.is_none());
}

#[test]
fn aliased_invite_placeholder_is_folded_into_the_sfu_member() {
    let mut engine = connected_group_engine(1);
    engine.group_member_update_inner(
        "222",
        GroupMember {
            name: String::new(),
            avatar: String::new(),
            state: "ringing".into(),
            muted: false,
            cam_off: true,
        },
    );
    let group = engine.group.as_ref().unwrap();
    assert!(!group.members.contains_key("zalo-2"));
    assert_eq!(group.members["222"].state, "ringing");
    assert_eq!(group.members["222"].name, "Member Two");
}

#[test]
fn audio_device_faults_surface_one_ui_notice_that_recovery_clears() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = EngineCore::new(false, false, Some(Box::new(CapturingUi(ui.clone()))));
    engine.call = Some(test_call(CallPhase::InCall));
    engine.phase = CallPhase::InCall;

    let notice = |ui: &std::sync::Arc<std::sync::Mutex<Vec<Value>>>| {
        let messages = ui.lock().unwrap();
        messages
            .iter()
            .rev()
            .find(|message| message["type"] == "state")
            .and_then(|message| message["noticeCode"].as_str().map(str::to_owned))
    };

    engine.on_group_media_event(GroupMediaEvent::AudioFault("mic".into()));
    assert_eq!(notice(&ui).as_deref(), Some("audioMicFailed"));
    engine.on_group_media_event(GroupMediaEvent::AudioFault("speaker".into()));
    assert_eq!(notice(&ui).as_deref(), Some("audioMicSpeakerFailed"));
    engine.on_group_media_event(GroupMediaEvent::AudioRecovered("mic".into()));
    assert_eq!(notice(&ui).as_deref(), Some("audioSpeakerFailed"));
    engine.on_group_media_event(GroupMediaEvent::AudioRecovered("speaker".into()));
    assert_eq!(notice(&ui), None);
}

#[test]
fn init_language_reaches_the_call_window_before_update_lang() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = EngineCore::new(false, false, Some(Box::new(CapturingUi(ui.clone()))));
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"language":"en-US"}
    }));
    let messages = ui.lock().unwrap();
    assert!(messages
        .iter()
        .any(|message| message["type"] == "language" && message["locale"] == "en"));
}

#[test]
fn update_lang_accepts_tagged_and_uppercase_locales() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = EngineCore::new(false, false, Some(Box::new(CapturingUi(ui.clone()))));
    engine.on_zalo_frame(&json!({
        "type":"update","command":"updateLang","data":{"language":"VI"}
    }));
    engine.on_zalo_frame(&json!({
        "type":"update","command":"updateLang","data":{"language":"en_GB"}
    }));
    engine.on_zalo_frame(&json!({
        "type":"update","command":"updateLang","data":{"language":"fr"}
    }));
    let messages = ui.lock().unwrap();
    let locales = messages
        .iter()
        .filter(|message| message["type"] == "language")
        .map(|message| message["locale"].as_str().unwrap_or_default())
        .collect::<Vec<_>>();
    assert_eq!(locales, ["vi", "en"]);
}

#[test]
fn device_notice_clears_when_the_call_ends() {
    let mut engine = engine();
    engine.call = Some(test_call(CallPhase::InCall));
    engine.phase = CallPhase::InCall;
    engine.on_group_media_event(GroupMediaEvent::AudioFault("speaker".into()));
    assert_eq!(engine.audio_notice_code(), Some("audioSpeakerFailed"));
    engine.hangup("local");
    assert_eq!(engine.audio_notice_code(), None);
}

#[test]
fn screen_share_in_an_audio_only_call_asks_for_a_video_call() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = EngineCore::new(false, false, Some(Box::new(CapturingUi(ui.clone()))));
    let mut call = test_call(CallPhase::InCall);
    call.kind = 1;
    call.camera.on = false;
    engine.call = Some(call);
    engine.phase = CallPhase::InCall;
    let action: UiAction =
        serde_json::from_value(json!({"action":"screen","on":true,"requestId":"share-1"}))
            .expect("screen action");
    engine.on_ui_screen_action(&action);
    let messages = ui.lock().unwrap();
    assert!(messages.iter().any(|message| {
        message["type"] == "screenError"
            && message["message"] == "Screen sharing requires a video call"
            && message["requestId"] == "share-1"
    }));
}

#[test]
fn network_quality_events_reach_the_call_window() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = EngineCore::new(false, false, Some(Box::new(CapturingUi(ui.clone()))));
    engine.on_group_media_event(GroupMediaEvent::NetworkStatus("unstable"));
    engine.on_group_media_event(GroupMediaEvent::NetworkStatus("stable"));
    let messages = ui.lock().unwrap();
    let notices = messages
        .iter()
        .filter(|message| message["type"] == "networkNotice")
        .map(|message| message["state"].as_str().unwrap_or_default())
        .collect::<Vec<_>>();
    assert_eq!(notices, ["unstable", "stable"]);
}

#[test]
fn media_timeout_closes_with_the_lost_connection_notice() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = EngineCore::new(false, false, Some(Box::new(CapturingUi(ui.clone()))));
    engine.call = Some(test_call(CallPhase::InCall));
    engine.phase = CallPhase::InCall;
    engine.hangup("media-timeout");
    let messages = ui.lock().unwrap();
    assert!(messages
        .iter()
        .any(|message| message["type"] == "close" && message["statusCode"] == "poorConnection"));
}

#[test]
fn zalo_end_call_request_ends_an_active_group_room() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = connected_group_engine_with_ui(1, Some(Box::new(CapturingUi(ui.clone()))));
    engine.on_zalo_frame(&json!({"type":"request","command":"endCall","data":null}));
    assert!(engine.group.is_none());
    let messages = ui.lock().unwrap();
    assert!(messages
        .iter()
        .any(|message| message["type"] == "close" && message["statusCode"] == "endedWithDuration"));
}

#[test]
fn stale_end_call_request_does_not_end_a_newer_call() {
    let mut engine = engine();
    engine.call = Some(test_call(CallPhase::InCall));
    engine.phase = CallPhase::InCall;
    engine.on_zalo_frame(&json!({
        "type":"request","command":"endCall","data":{"callId":2}
    }));
    assert!(
        engine.call.is_some(),
        "a stale endCall ended the active call"
    );
    engine.on_zalo_frame(&json!({
        "type":"request","command":"endCall","data":{"callId":1}
    }));
    assert!(engine.call.is_none());

    engine.call = Some(test_call(CallPhase::InCall));
    engine.phase = CallPhase::InCall;
    engine.on_zalo_frame(&json!({
        "type":"request","command":"endCall","data":{"callId":0}
    }));
    assert!(engine.call.is_none(), "callId 0 means the current call");
}

#[test]
fn stale_end_call_request_does_not_end_a_newer_group_room() {
    let mut engine = connected_group_engine(1);
    let call_id = engine.group.as_ref().unwrap().call_id;
    engine.on_zalo_frame(&json!({
        "type":"request","command":"endCall","data":{"callId":call_id + 1}
    }));
    assert!(
        engine.group.is_some(),
        "a stale endCall ended the active room"
    );
    engine.on_zalo_frame(&json!({
        "type":"request","command":"endCall","data":{"callId":call_id}
    }));
    assert!(engine.group.is_none());
}

#[test]
fn late_group_invite_for_an_ended_room_is_ignored() {
    let mut engine = connected_group_engine(1);
    let call_id = engine.group.as_ref().unwrap().call_id;
    engine.hangup("zalo");
    assert!(engine.group.is_none());
    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"group_request",
            "data":{
                "id":call_id,"hostCall":222,"receiverId":111,"groupId":987,
                "callType":0,
                "callSetting":{
                    "session":"012345678901234567890123456789",
                    "servers":[],"zrtcConfig":{}
                },
                "partnerInfo":[]
            }
        }
    }));
    assert!(
        engine.group.is_none(),
        "a retransmitted invite re-opened the room after it ended"
    );
}

#[test]
fn room_ending_the_share_stops_the_local_capture() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = connected_group_engine_with_ui(1, Some(Box::new(CapturingUi(ui.clone()))));
    {
        let group = engine.group.as_mut().unwrap();
        group.flags.sharing_screen = true;
        group.share_screen_id = 777;
        group.camera.was_on = false;
    }
    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":12044,"data":{
            "callId":7_777,"status":0,"userId":111,
            "data":{"shareScreenId":777}
        }
    }));
    let group = engine.group.as_ref().expect("room stays open");
    assert!(!group.flags.sharing_screen);
    assert_eq!(group.share_screen_id, 0);
    let messages = ui.lock().unwrap();
    assert!(messages
        .iter()
        .any(|message| message["type"] == "screenStopped"));
}

#[test]
fn a_late_device_fault_from_the_previous_call_does_not_leak_into_the_next() {
    let mut engine = engine();
    engine.call = Some(test_call(CallPhase::InCall));
    engine.phase = CallPhase::InCall;
    engine.hangup("local");
    assert!(engine.call.is_none());
    engine.on_group_media_event(GroupMediaEvent::AudioFault("mic".into()));
    assert_eq!(engine.audio_notice_code(), None);
    engine.on_zalo_frame(&json!({
        "type":"request","command":"makeCall",
        "data":{"type":1,"partner":[{"id":"peer-next"}]}
    }));
    assert_eq!(engine.audio_notice_code(), None);
}

#[test]
fn callee_cancel_during_group_join_declines_the_room() {
    let mut engine = connected_group_engine(1);
    {
        let group = engine.group.as_mut().unwrap();
        group.role = GroupRole::Callee;
        group.phase = GroupPhase::Connecting;
        group.flags.answered = false;
        group.local_uid = 222;
        group.host_call = 111;
    }
    engine.hangup("local");
    assert!(engine.group.is_none());
    let frames = engine.poll_outgoing_frames();
    assert!(frames.iter().any(|frame| {
        frame["type"] == "sendSignal" && frame["command"] == 12436 && frame["data"]["status"] == 3
    }));
}

#[test]
fn incoming_call_keeps_every_advertised_relay_candidate() {
    let mut engine = engine();
    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"request",
            "data":{
                "callId":555_001,"uidN":"caller","uidFrom":222,"uidTo":111,
                "session":"012345678901234567890123456789",
                "params":{
                    "Dname":"Caller",
                    "extendData":"{\"callType\":0,\"serverAddr\":[{\"rtp\":\"127.0.0.1:9300\",\"rtcp\":\"127.0.0.1:9301\"},{\"rtp\":\"127.0.0.1:9400\",\"rtcp\":\"127.0.0.1:9401\"}]}",
                    "zrtc_config":{}
                }
            }
        }
    }));
    assert_eq!(engine.call.as_ref().unwrap().servers.len(), 2);
    engine.answer_call(false);
    let answered = engine.poll_outgoing_frames();
    let response = command(&answered, "sendSignal", 402);
    assert_eq!(response["data"]["rtpAddress"], "127.0.0.1:9300");
}

#[test]
fn another_share_start_while_sharing_is_ignored() {
    let mut engine = connected_group_engine(1);
    {
        let group = engine.group.as_mut().unwrap();
        group.flags.sharing_screen = true;
        group.share_screen_id = 777;
    }
    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":12044,"data":{
            "callId":7_777,"status":1,"userId":444,
            "data":{"shareScreenId":888}
        }
    }));
    let group = engine.group.as_ref().unwrap();
    assert!(group.flags.sharing_screen);
    assert_eq!(group.share_screen_id, 777);
    assert!(!engine
        .poll_outgoing_frames()
        .iter()
        .any(|frame| frame["command"] == 12044));
}

#[test]
fn host_ends_the_room_when_sfu_setup_fails_after_12433() {
    let mut engine = group_engine();
    engine.media = None;
    engine.group_outgoing(&json!({
        "type":5,
        "groupInfo":{"name":"Fail"},
        "partner":[{"id":"222","name":"Member"}]
    }));
    engine.poll_outgoing_frames();
    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":12433,"data":{
            "callId":123_456,"hostCall":111,
            "data":{
                "status":0,"callId":123_456,"groupId":789,"interval":10,
                "callSetting":{
                    "session":"012345678901234567890123456789",
                    "servers":[{"rtpaddr":"127.0.0.1:9100"}],
                    "zrtcConfig":{}
                },
                "toId":[222],"noise":["222"]
            }
        }
    }));
    let frames = engine.poll_outgoing_frames();
    assert!(frames.iter().any(|frame| {
        frame["type"] == "sendSignal"
            && frame["command"] == 12438
            && frame["data"]["hostCall"] == 111
    }));
}

#[test]
fn incoming_ring_timeout_answers_status_six_instead_of_declining() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = EngineCore::new(false, false, Some(Box::new(CapturingUi(ui.clone()))));
    let mut call = test_call(CallPhase::Incoming);
    call.role = CallRole::Callee;
    call.started_at = None;
    call.deadline = Some(
        Instant::now()
            .checked_sub(Duration::from_millis(1))
            .unwrap(),
    );
    engine.call = Some(call);
    engine.phase = CallPhase::Incoming;
    engine.tick();
    let frames = engine.poll_outgoing_frames();
    let answer = command(&frames, "sendSignal", 402);
    assert_eq!(answer["data"]["status"], 6);
    let ended = command(&frames, "sendSignal", 406);
    assert_eq!(ended["data"]["status"], 103);
    assert_eq!(ended["data"]["role"], false);
    let bubble = frames
        .iter()
        .find(|frame| frame["type"] == "update" && frame["command"] == "bubble")
        .expect("a ring timeout must create a missed-call bubble");
    assert_eq!(bubble["data"]["missed"], true);
    assert_eq!(bubble["data"]["reason"], 2);
    let messages = ui.lock().unwrap();
    assert!(messages
        .iter()
        .any(|message| message["type"] == "close" && message["statusCode"] == "notPickup"));
}

#[test]
fn incoming_reject_logs_rejected_status_and_reason() {
    let mut engine = engine();
    let mut call = test_call(CallPhase::Incoming);
    call.role = CallRole::Callee;
    engine.call = Some(call);
    engine.phase = CallPhase::Incoming;
    let reject: UiAction = serde_json::from_value(json!({"action":"reject"})).unwrap();
    engine.on_ui_action(&reject);
    let frames = engine.poll_outgoing_frames();
    let answer = command(&frames, "sendSignal", 402);
    assert_eq!(answer["data"]["status"], 3);
    let ended = command(&frames, "sendSignal", 406);
    assert_eq!(ended["data"]["status"], 160);
    let bubble = frames
        .iter()
        .find(|frame| frame["type"] == "update" && frame["command"] == "bubble")
        .expect("a rejected call must update the bubble");
    assert_eq!(bubble["data"]["missed"], true);
    assert_eq!(bubble["data"]["reason"], 3);
}

#[test]
fn setup_end_controls_map_reject_busy_and_cancel_statuses() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut caller = EngineCore::new(false, false, Some(Box::new(CapturingUi(ui.clone()))));
    caller.call = Some(test_call(CallPhase::Ringing));
    caller.phase = CallPhase::Ringing;
    caller.on_zalo_frame(&json!({
        "type":"control","data":{"act":"reject","data":{"callId":1}}
    }));
    let frames = caller.poll_outgoing_frames();
    assert_eq!(command(&frames, "sendSignal", 406)["data"]["status"], 160);
    let bubble = frames
        .iter()
        .find(|frame| frame["type"] == "update" && frame["command"] == "bubble")
        .unwrap();
    assert_eq!(bubble["data"]["missed"], true);
    assert_eq!(bubble["data"]["reason"], 3);
    assert!(ui.lock().unwrap().iter().any(|message| {
        message["type"] == "close" && message["statusCode"] == "recipientDeclined"
    }));

    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut caller = EngineCore::new(false, false, Some(Box::new(CapturingUi(ui.clone()))));
    caller.call = Some(test_call(CallPhase::Outgoing));
    caller.phase = CallPhase::Outgoing;
    caller.on_zalo_frame(&json!({
        "type":"control","data":{"act":"busy","data":{"callId":1}}
    }));
    let frames = caller.poll_outgoing_frames();
    assert_eq!(command(&frames, "sendSignal", 406)["data"]["status"], 160);
    let bubble = frames
        .iter()
        .find(|frame| frame["type"] == "update" && frame["command"] == "bubble")
        .unwrap();
    assert_eq!(bubble["data"]["missed"], true);
    assert_eq!(bubble["data"]["reason"], 1);
    assert!(ui
        .lock()
        .unwrap()
        .iter()
        .any(|message| { message["type"] == "close" && message["statusCode"] == "recipientBusy" }));

    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut callee = EngineCore::new(false, false, Some(Box::new(CapturingUi(ui.clone()))));
    let mut call = test_call(CallPhase::Incoming);
    call.role = CallRole::Callee;
    callee.call = Some(call);
    callee.phase = CallPhase::Incoming;
    callee.on_zalo_frame(&json!({
        "type":"control","data":{"act":"cancel","data":{"callId":1}}
    }));
    let frames = callee.poll_outgoing_frames();
    assert_eq!(command(&frames, "sendSignal", 406)["data"]["status"], 103);
    let bubble = frames
        .iter()
        .find(|frame| frame["type"] == "update" && frame["command"] == "bubble")
        .unwrap();
    assert_eq!(bubble["data"]["missed"], true);
    assert_eq!(bubble["data"]["reason"], 2);
    assert!(ui
        .lock()
        .unwrap()
        .iter()
        .any(|message| message["type"] == "close" && message["statusCode"] == "notPickup"));
}

#[test]
fn recv_signal_cancel_on_incoming_logs_not_pickup() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = EngineCore::new(false, false, Some(Box::new(CapturingUi(ui.clone()))));
    let mut call = test_call(CallPhase::Incoming);
    call.role = CallRole::Callee;
    engine.call = Some(call);
    engine.phase = CallPhase::Incoming;
    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":405,"data":{"callId":1}
    }));
    let frames = engine.poll_outgoing_frames();
    assert_eq!(command(&frames, "sendSignal", 406)["data"]["status"], 103);
    let bubble = frames
        .iter()
        .find(|frame| frame["type"] == "update" && frame["command"] == "bubble")
        .unwrap();
    assert_eq!(bubble["data"]["missed"], true);
    assert_eq!(bubble["data"]["reason"], 2);
    assert!(ui
        .lock()
        .unwrap()
        .iter()
        .any(|message| message["type"] == "close" && message["statusCode"] == "notPickup"));
}

#[test]
fn caller_reservation_statuses_map_busy_declined_and_unanswered() {
    for (status, log_status, close_code, reason) in [
        (2, 160, "recipientBusy", 1),
        (3, 160, "recipientDeclined", 3),
        (6, 103, "recipientNoAnswer", 2),
    ] {
        let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut engine = EngineCore::new(false, false, Some(Box::new(CapturingUi(ui.clone()))));
        engine.call = Some(test_call(CallPhase::Outgoing));
        engine.phase = CallPhase::Outgoing;
        engine.on_zalo_frame(&json!({
            "type":"recvSignal","command":401,"data":{"status":status}
        }));
        let frames = engine.poll_outgoing_frames();
        assert_eq!(
            command(&frames, "sendSignal", 406)["data"]["status"],
            log_status
        );
        let bubble = frames
            .iter()
            .find(|frame| frame["type"] == "update" && frame["command"] == "bubble")
            .unwrap();
        assert_eq!(bubble["data"]["missed"], true);
        assert_eq!(bubble["data"]["reason"], reason);
        assert!(ui
            .lock()
            .unwrap()
            .iter()
            .any(|message| message["type"] == "close" && message["statusCode"] == close_code));
    }
}

#[test]
fn end_bubble_mapping_matches_electron_reason_enum() {
    let mut caller_ringing = test_call(CallPhase::Ringing);
    caller_ringing.role = CallRole::Caller;
    assert_eq!(
        end_bubble(&caller_ringing, 103, Some("recipientNoAnswer")),
        (true, 2)
    );
    assert_eq!(
        end_bubble(&caller_ringing, 103, Some("recipientUnreachable")),
        (true, 2)
    );
    assert_eq!(end_bubble(&caller_ringing, 103, Some("ended")), (true, 4));

    let caller_outgoing = test_call(CallPhase::Outgoing);
    assert_eq!(
        end_bubble(&caller_outgoing, 103, Some("recipientUnreachable")),
        (true, 5)
    );
    assert_eq!(end_bubble(&caller_outgoing, 103, Some("ended")), (true, 5));
    assert_eq!(
        end_bubble(&caller_outgoing, 160, Some("recipientBusy")),
        (true, 1)
    );
    assert_eq!(
        end_bubble(&caller_outgoing, 160, Some("recipientDeclined")),
        (true, 3)
    );
    assert_eq!(
        end_bubble(&caller_outgoing, 103, Some("serverUnreachable")),
        (true, 0)
    );

    let mut callee = test_call(CallPhase::Incoming);
    callee.role = CallRole::Callee;
    assert_eq!(end_bubble(&callee, 103, Some("notPickup")), (true, 2));
    assert_eq!(end_bubble(&callee, 160, Some("declined")), (true, 3));

    let mut connected = test_call(CallPhase::InCall);
    connected.role = CallRole::Caller;
    assert_eq!(
        end_bubble(&connected, 50, Some("endedWithDuration")),
        (false, 0)
    );
    assert_eq!(
        end_bubble(&connected, 50, Some("poorConnection")),
        (false, 0)
    );
}

#[test]
fn one_to_one_state_carries_the_local_avatar() {
    let mut engine = engine();
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init",
        "data":{"local":{"id":111,"avatar":"me.png"}}
    }));
    engine.call = Some(test_call(CallPhase::InCall));
    engine.phase = CallPhase::InCall;
    let state = engine.ui_state_value("connected", "connected", engine.call.as_ref().unwrap());
    assert_eq!(state["selfAvatar"], "me.png");
}

#[test]
fn update_local_republishes_the_active_call_state_immediately() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = EngineCore::new(false, false, Some(Box::new(CapturingUi(ui.clone()))));
    engine.call = Some(test_call(CallPhase::InCall));
    engine.phase = CallPhase::InCall;
    engine.on_zalo_frame(&json!({
        "type":"update","command":"updateLocal",
        "data":{"local":{"avatar":"new-avatar.png"}}
    }));
    let messages = ui.lock().unwrap();
    let state = messages
        .iter()
        .rev()
        .find(|message| message["type"] == "state")
        .expect("updateLocal republishes call state");
    assert_eq!(state["selfAvatar"], "new-avatar.png");
}

#[test]
fn group_status_updates_keep_share_and_camera_state_for_reconnect() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = connected_group_engine_with_ui(1, Some(Box::new(CapturingUi(ui.clone()))));
    {
        let group = engine.group.as_mut().unwrap();
        group.flags.sharing_screen = true;
        group.camera.on = true;
        group.camera.was_on = false;
    }
    engine.group_update_status();
    let messages = ui.lock().unwrap();
    let state = messages
        .iter()
        .rev()
        .find(|message| message["type"] == "state")
        .expect("group state");
    assert_eq!(state["sharing"], true);
    assert_eq!(state["cameraOn"], true);
}

#[test]
fn incoming_video_state_keeps_the_video_status_after_a_state_refresh() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = EngineCore::new(false, false, Some(Box::new(CapturingUi(ui.clone()))));
    let mut call = test_call(CallPhase::Incoming);
    call.role = CallRole::Callee;
    call.kind = 3;
    engine.call = Some(call);
    engine.phase = CallPhase::Incoming;
    engine.sync_ui_state();
    let messages = ui.lock().unwrap();
    let state = messages
        .iter()
        .rev()
        .find(|message| message["type"] == "state")
        .expect("incoming state");
    assert_eq!(state["statusCode"], "incomingVideo");
}

#[test]
fn camera_enabled_during_a_group_share_stays_on_after_it_ends() {
    let mut engine = connected_group_engine(1);
    {
        let group = engine.group.as_mut().unwrap();
        group.flags.sharing_screen = true;
        group.camera.was_on = false;
        group.camera.on = false;
    }
    // The user turns the camera on while the screen share is running.
    engine.group.as_mut().unwrap().camera.on = true;
    engine.stop_group_screen_share();
    assert!(engine.group.as_ref().unwrap().camera.on);
}

#[test]
fn incoming_call_fills_an_empty_first_relay_from_the_call_request() {
    let mut engine = engine();
    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"request",
            "data":{
                "callId":555_002,"uidN":"caller","uidFrom":222,"uidTo":111,
                "session":"012345678901234567890123456789",
                "rtpAddress":"127.0.0.1:9500","rtcpAddress":"127.0.0.1:9501",
                "params":{
                    "Dname":"Caller",
                    "extendData":"{\"callType\":0,\"serverAddr\":[{\"rtp\":\"\",\"rtcp\":\"\"}]}",
                    "zrtc_config":{}
                }
            }
        }
    }));
    engine.answer_call(false);
    let answered = engine.poll_outgoing_frames();
    let response = command(&answered, "sendSignal", 402);
    assert_eq!(response["data"]["rtpAddress"], "127.0.0.1:9500");
}

#[test]
fn incoming_group_call_without_receiver_or_host_ids_is_ignored() {
    let mut engine = group_engine();
    for (receiver, host) in [(111, 0), (0, 222)] {
        engine.on_zalo_frame(&json!({
            "type":"control","data":{
                "act":"group_request",
                "data":{
                    "id":654_322,"hostCall":host,"receiverId":receiver,"groupId":987,
                    "callType":1,
                    "callSetting":{
                        "session":"012345678901234567890123456789",
                        "servers":[],"zrtcConfig":{}
                    },
                    "partnerInfo":[]
                }
            }
        }));
        assert!(engine.group.is_none());
    }
    assert!(!engine
        .poll_outgoing_frames()
        .iter()
        .any(|frame| frame["command"] == 12439));
}

#[test]
fn outgoing_group_call_opens_the_window_before_the_room_answer() {
    let ui = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = EngineCore::new(false, true, Some(Box::new(CapturingUi(ui.clone()))));
    engine.group_outgoing(&json!({
        "type":5,
        "groupInfo":{"name":"Early UI"},
        "partner":[{"id":"222","name":"Member"}]
    }));
    let messages = ui.lock().unwrap();
    let state = messages
        .iter()
        .find(|message| message["type"] == "state")
        .expect("group call window state");
    assert_eq!(state["phase"], "outgoing");
    assert_eq!(state["statusCode"], "groupCalling");
}

#[test]
fn mute_chosen_while_ringing_reaches_the_peer_on_connect() {
    let mut engine = engine();
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"local":{"id":111}}
    }));
    engine.on_zalo_frame(&json!({
        "type":"request","command":"makeCall",
        "data":{"type":1,"partner":[{"id":"peer-voice","name":"Peer"}]}
    }));
    let initial = engine.poll_outgoing_frames();
    let call_id = command(&initial, "sendSignal", 401)["data"]["callId"]
        .as_u64()
        .unwrap();
    engine.call.as_mut().unwrap().audio.muted = true;
    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":401,"data":{
            "status":0,"sessId":"012345678901234567890123456789",
            "fromId":111,"toId":222,
            "servers":[{"rtpaddr":"127.0.0.1:9000","rtcpaddr":"127.0.0.1:9001"}]
        }
    }));
    engine.poll_outgoing_frames();
    engine.on_zalo_frame(&json!({
        "type":"control","data":{"act":"answer","data":{
            "callId":call_id,"params":{"status":0}
        }}
    }));
    let connected = engine.poll_outgoing_frames();
    assert!(connected.iter().any(|frame| {
        frame["type"] == "sendSignal"
            && frame["command"] == 12006
            && frame["data"]["isOnMic"] == 1
            && frame["data"]["isOnCam"] == -1
    }));
}

#[test]
fn joined_group_asks_zalo_for_the_room_roster() {
    let mut engine = connected_group_engine(1);
    engine.group_request_state();
    let frames = engine.poll_outgoing_frames();
    let state = command(&frames, "sendSignal", 12445);
    assert_eq!(state["data"]["callId"], 7_777);
    assert_eq!(state["data"]["hostCall"], 111);
    assert_eq!(state["data"]["callType"], 1);
}

#[test]
fn zalo_busy_state_rejects_a_new_one_to_one_offer() {
    let mut engine = engine();
    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"request","inCallStatus":"zalo",
            "data":{
                "callId":123_999,"uidN":"caller","uidFrom":222,"uidTo":111,
                "session":"012345678901234567890123456789",
                "rtpAddress":"127.0.0.1:9100","rtcpAddress":"127.0.0.1:9101",
                "params":{"Dname":"Caller","extendData":"{\"callType\":0}"}
            }
        }
    }));
    assert!(engine.call.is_none());
    let frames = engine.poll_outgoing_frames();
    let busy = command(&frames, "sendSignal", 402);
    assert_eq!(busy["data"]["status"], 2);
    assert_eq!(busy["data"]["callId"], 123_999);
}

#[test]
fn zalo_busy_state_rejects_a_new_group_offer() {
    let mut engine = group_engine();
    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"group_request","inCallStatus":"zalo",
            "data":{
                "id":654_000,"hostCall":222,"receiverId":111,"groupId":987,
                "callType":0,
                "callSetting":{
                    "session":"012345678901234567890123456789",
                    "servers":[],"zrtcConfig":{}
                },
                "partnerInfo":[]
            }
        }
    }));
    assert!(engine.group.is_none());
    let frames = engine.poll_outgoing_frames();
    let busy = command(&frames, "sendSignal", 12436);
    assert_eq!(busy["data"]["status"], 2);
}

#[test]
fn host_no_answer_after_room_join_reports_zero_duration() {
    let mut engine = connected_group_engine(1);
    {
        let group = engine.group.as_mut().unwrap();
        group.flags.answered = false;
        group.started_at = Some(Instant::now().checked_sub(Duration::from_secs(10)).unwrap());
    }
    engine.group_cancel("no-answer");
    let frames = engine.poll_outgoing_frames();
    let end = command(&frames, "sendSignal", 12446);
    assert_eq!(end["data"]["duration"], 0);
    assert_eq!(end["data"]["status"], 0);
    assert!(engine.group.is_none());
}

#[test]
fn empty_outgoing_room_before_answer_closes_as_no_answer() {
    let messages = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine =
        connected_group_engine_with_ui(1, Some(Box::new(CapturingUi(messages.clone()))));
    {
        let group = engine.group.as_mut().unwrap();
        group.flags.answered = false;
        for member in group.members.values_mut() {
            member.state = "left".into();
        }
    }
    engine.group_check_empty();
    assert!(engine.group.is_none());
    let frames = engine.poll_outgoing_frames();
    assert_eq!(command(&frames, "sendSignal", 12446)["data"]["duration"], 0);
    assert!(messages
        .lock()
        .unwrap()
        .iter()
        .any(|message| message["type"] == "close" && message["statusCode"] == "groupNoAnswer"));
}

#[test]
fn group_state_update_removing_the_last_member_ends_the_room() {
    let mut engine = connected_group_engine(1);
    engine.group.as_mut().unwrap().members.remove("zalo-2");
    engine.on_recv_signal(
        &json!(12445),
        &json!({"callId":7_777,"partners":[{"userId":222,"callState":4}]}),
    );
    assert!(engine.group.is_none());
}

#[test]
fn late_member_media_does_not_revive_a_failed_group() {
    let mut engine = connected_group_engine(1);
    {
        let group = engine.group.as_mut().unwrap();
        group.phase = GroupPhase::Failed;
        group.flags.answered = false;
        group.deadline = Some(Instant::now() + Duration::from_secs(3));
    }
    engine.group_member_update_from_media(
        "222",
        GroupMember {
            name: "Late".into(),
            avatar: String::new(),
            state: "incall".into(),
            muted: false,
            cam_off: false,
        },
    );
    let group = engine.group.as_ref().expect("failed group still pending");
    assert_eq!(group.phase, GroupPhase::Failed);
    assert!(group.deadline.is_some());
    assert!(!group.flags.answered);
}

#[test]
fn hanging_up_a_failed_group_does_not_send_a_second_cancel() {
    let mut engine = connected_group_engine(1);
    engine.group.as_mut().unwrap().phase = GroupPhase::Failed;
    engine.group_hangup("local");
    assert!(engine.group.is_none());
    let frames = engine.poll_outgoing_frames();
    assert!(!frames
        .iter()
        .any(|frame| frame["type"] == "sendSignal" && frame["command"] == 12437));
}

#[test]
fn repeated_ready_does_not_restart_1to1_screen_share() {
    let mut engine = engine();
    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"request","data":{
                "callId":123_456,"uidN":"caller-zalo","uidFrom":222,"uidTo":111,
                "session":"012345678901234567890123456789",
                "rtpAddress":"127.0.0.1:9100","rtcpAddress":"127.0.0.1:9101",
                "params":{"Dname":"Caller","extendData":"{}", "zrtc_config":{}}
            }
        }
    }));
    engine.poll_outgoing_frames();
    engine.answer_call(false);
    engine.poll_outgoing_frames();
    {
        let call = engine.call.as_mut().unwrap();
        call.phase = CallPhase::InCall;
        call.kind = 3;
        call.camera.on = true;
        engine.phase = CallPhase::InCall;
    }
    engine.activate_screen_share();
    engine.poll_outgoing_frames();
    engine.activate_screen_share();
    let frames = engine.poll_outgoing_frames();
    assert_eq!(
        frames
            .iter()
            .filter(|frame| frame["type"] == "sendSignal" && frame["command"] == 12064)
            .count(),
        0
    );
    let call = engine.call.as_ref().unwrap();
    assert!(call.camera.sharing_screen);
    assert!(call.camera.was_on);
    assert!(!call.camera.on);
}

#[test]
fn group_share_status_zero_with_new_uid_starts_the_local_share_peer() {
    let mut engine = group_engine();
    engine.media = None;
    engine.on_zalo_frame(&json!({
        "type":"update","command":"init","data":{"local":{"id":111}}
    }));
    engine.group_outgoing(&json!({
        "groupInfo":{"name":"Share Test"},
        "partner":[{"id":"222","name":"Member 222"}]
    }));
    {
        let group = engine.group.as_mut().unwrap();
        group.phase = GroupPhase::Connected;
        group.local_uid = 111;
        group.host_call = 111;
        group.call_id = 1234;
        group.flags.sharing_screen = true;
        group.flags.share_signal_pending = false;
    }
    engine.group_share_response(&json!({
        "status":0,
        "data":json_cpp(&json!({"shareScreenId":95}))
    }));
    let group = engine.group.as_ref().expect("share stays active");
    assert!(group.flags.sharing_screen);
    assert_eq!(group.share_screen_id, 95);
    let frames = engine.poll_outgoing_frames();
    assert!(frames.iter().any(|frame| {
        frame["type"] == "sendSignal"
            && frame["command"] == 12044
            && frame["data"]["status"] == 1
            && frame["data"]["data"]
                .as_str()
                .is_some_and(|value| value.contains("\"shareScreenId\":95"))
    }));
}

#[test]
fn group_camera_can_toggle_while_screen_share_stays_active() {
    let mut engine = connected_group_engine(1);
    {
        let group = engine.group.as_mut().unwrap();
        group.flags.sharing_screen = true;
        group.share_screen_id = 95;
        group.camera.on = true;
    }
    let off: UiAction = serde_json::from_value(json!({"action":"camera","on":false})).unwrap();
    engine.on_ui_action(&off);
    {
        let group = engine.group.as_ref().unwrap();
        assert!(!group.camera.on);
        assert!(group.flags.sharing_screen);
    }
    let on: UiAction = serde_json::from_value(json!({"action":"camera","on":true})).unwrap();
    engine.on_ui_action(&on);
    let group = engine.group.as_ref().unwrap();
    assert!(group.camera.on);
    assert!(group.flags.sharing_screen);
}

#[test]
fn a_second_remote_share_start_does_not_replace_the_current_sharer() {
    let mut engine = connected_group_engine(1);
    {
        let group = engine.group.as_mut().unwrap();
        group.flags.sharing_screen = false;
        group.share_screen_id = 777;
        group.share_name = "Alice".into();
    }
    engine.group_share_response(&json!({
        "status":1,
        "data":json_cpp(&json!({"shareScreenId":888}))
    }));
    let group = engine.group.as_ref().unwrap();
    assert_eq!(group.share_screen_id, 777);
    assert_eq!(group.share_name, "Alice");
    assert!(group.members.contains_key("222"));
}

#[test]
fn group_add_users_enforces_room_capacity() {
    let messages = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine =
        connected_group_engine_with_ui(1, Some(Box::new(CapturingUi(messages.clone()))));
    engine.group.as_mut().unwrap().max_users = 2;
    engine.group_add_users(&json!({"calleeIds":["333"]}));
    assert!(!engine.group.as_ref().unwrap().members.contains_key("333"));
    assert!(messages
        .lock()
        .unwrap()
        .iter()
        .any(|message| message["type"] == "notice" && message["code"] == "groupFull"));
}

#[test]
fn remote_sharer_leaving_clears_the_share() {
    let mut engine = connected_group_engine(1);
    {
        let group = engine.group.as_mut().unwrap();
        group.share_screen_id = 95;
        group.share_owner = 222;
        group.share_name = "Alice".into();
        group.members.insert(
            "333".into(),
            GroupMember {
                name: "Bob".into(),
                avatar: String::new(),
                state: "incall".into(),
                muted: false,
                cam_off: false,
            },
        );
    }
    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"group_leave",
            "data":{"id":7_777,"userId":222}
        }
    }));
    let group = engine.group.as_ref().unwrap();
    assert_eq!(group.share_screen_id, 0);
    assert_eq!(group.share_owner, 0);
    assert!(engine
        .group_members_ui()
        .iter()
        .all(|member| member["screen"] != true));
}

#[test]
fn host_stops_a_remote_share_without_removing_the_member() {
    let mut engine = connected_group_engine(1);
    {
        let group = engine.group.as_mut().unwrap();
        group.share_screen_id = 95;
        group.share_owner = 222;
        group.share_name = "Alice".into();
    }
    engine.group_moderate("222", "stop_share");
    let group = engine.group.as_ref().unwrap();
    assert_eq!(group.share_screen_id, 0);
    assert_eq!(group.share_owner, 0);
    assert!(group.members.contains_key("222"));
    let frames = engine.poll_outgoing_frames();
    assert!(frames.iter().any(|frame| {
        frame["type"] == "sendSignal"
            && frame["command"] == 12044
            && frame["data"]["status"] == 0
            && frame["data"]["userId"] == 222
    }));
}

#[test]
fn group_disconnect_timeout_removes_member_after_thirty_seconds() {
    let mut engine = connected_group_engine(1);
    {
        let group = engine.group.as_mut().unwrap();
        group.members.insert(
            "333".into(),
            GroupMember {
                name: "Bob".into(),
                avatar: String::new(),
                state: "incall".into(),
                muted: false,
                cam_off: false,
            },
        );
        for key in ["222", "zalo-2"] {
            if let Some(member) = group.members.get_mut(key) {
                member.state = "disconnected".into();
            }
            group.disconnected_since.insert(
                key.into(),
                Instant::now().checked_sub(Duration::from_secs(31)).unwrap(),
            );
        }
    }
    engine.tick_group_disconnects();
    let group = engine.group.as_ref().expect("group still has Bob");
    assert_eq!(
        group.members.get("222").map(|m| m.state.as_str()),
        Some("left")
    );
    assert!(!group.disconnected_since.contains_key("222"));
}

#[test]
fn group_state_refresh_marks_absent_incall_member_left() {
    let mut engine = connected_group_engine(1);
    engine.group.as_mut().unwrap().members.insert(
        "333".into(),
        GroupMember {
            name: "Bob".into(),
            avatar: String::new(),
            state: "incall".into(),
            muted: false,
            cam_off: false,
        },
    );
    engine.group_state_updated(&json!({
        "partners":[{"userId":333,"callState":1}]
    }));
    let group = engine.group.as_ref().unwrap();
    assert_eq!(
        group.members.get("222").map(|m| m.state.as_str()),
        Some("left")
    );
    assert_eq!(
        group.members.get("333").map(|m| m.state.as_str()),
        Some("ringing")
    );
}

#[test]
fn remote_share_without_frames_times_out() {
    let mut engine = connected_group_engine(1);
    {
        let group = engine.group.as_mut().unwrap();
        group.share_screen_id = 95;
        group.share_owner = 222;
        group.share_name = "Alice".into();
        group.share_last_frame_at =
            Some(Instant::now().checked_sub(Duration::from_secs(11)).unwrap());
    }
    engine.tick_group_share_timeout();
    let group = engine.group.as_ref().unwrap();
    assert_eq!(group.share_screen_id, 0);
    assert_eq!(group.share_owner, 0);
    assert!(group.members.contains_key("222"));
}

#[test]
fn incoming_group_call_rejects_when_room_is_full() {
    let messages = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine =
        connected_group_engine_with_ui(1, Some(Box::new(CapturingUi(messages.clone()))));
    engine.group = None;
    engine.phase = CallPhase::Idle;
    engine.on_zalo_frame(&json!({
        "type":"control","data":{
            "act":"group_request",
            "data":{
                "id":654_321,"hostCall":222,"receiverId":111,"groupId":987,
                "callType":1,"maxUsers":1,
                "callSetting":{
                    "session":"012345678901234567890123456789",
                    "servers":[],"zrtcConfig":{}
                },
                "partnerInfo":[{"userId":222,"name":"Host","callState":3}]
            }
        }
    }));
    let frames = engine.poll_outgoing_frames();
    let rejected = command(&frames, "sendSignal", 12436);
    assert_eq!(rejected["data"]["status"], 3);
    assert!(messages
        .lock()
        .unwrap()
        .iter()
        .any(|message| message["type"] == "notice" && message["code"] == "groupFull"));
    assert!(engine.group.is_none());
}

#[test]
fn setup_failure_reports_unsupported_group_as_its_own_status() {
    let messages = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine =
        connected_group_engine_with_ui(1, Some(Box::new(CapturingUi(messages.clone()))));
    engine.group_setup_failed("groupCallFailed", "unsupported client version");
    assert!(messages
        .lock()
        .unwrap()
        .iter()
        .any(|message| message["type"] == "state" && message["statusCode"] == "groupUnsupported"));
}

#[test]
fn remote_share_tile_carries_its_owner_for_host_moderation() {
    let mut engine = connected_group_engine(1);
    engine.on_zalo_frame(&json!({
        "type":"recvSignal","command":12044,"data":{
            "callId":7_777,"status":1,"userId":222,
            "data":{"shareScreenId":95}
        }
    }));
    let group = engine.group.as_ref().unwrap();
    assert_eq!(group.share_screen_id, 95);
    assert_eq!(group.share_owner, 222);
    let screen = engine
        .group_members_ui()
        .into_iter()
        .find(|member| member["screen"] == true)
        .expect("screen tile");
    assert_eq!(screen["ownerUid"], 222);
    engine.group_moderate("222", "stop_share");
    assert_eq!(engine.group.as_ref().unwrap().share_screen_id, 0);
}

#[test]
fn first_advanced_options_after_start_does_not_probe_the_audio_backend() {
    // Zalo sends advancedOptions with every init; probing then opened the
    // microphone and speaker at each launch and froze the session's audio.
    assert!(!backend_preference_changed(
        None,
        crate::devices::AudioBackend::Auto
    ));
    assert!(!backend_preference_changed(
        None,
        crate::devices::AudioBackend::PipeWire
    ));
}

#[test]
fn advanced_options_probe_only_when_the_saved_audio_backend_changes() {
    use crate::devices::AudioBackend;
    assert!(!backend_preference_changed(
        Some(AudioBackend::Auto),
        AudioBackend::Auto
    ));
    assert!(backend_preference_changed(
        Some(AudioBackend::Auto),
        AudioBackend::PipeWire
    ));
    assert!(backend_preference_changed(
        Some(AudioBackend::PipeWire),
        AudioBackend::Pulse
    ));
}
