use super::*;
use serde_json::json;

#[test]
fn parses_the_engine_state_contract() {
    let state = CallState::from_json(&json!({
        "type":"state","phase":"connected","name":"An","video":true,
        "muted":false,"since":1_700_000_000_000u64,
        "statusCode":"groupParticipants",
        "statusParams":{"count":2,"names":["Bình"]},
        "members":[{"src":"41","name":"Bình","muted":true,"camOff":true}]
    }));
    assert_eq!(state.phase, Phase::Connected);
    assert_eq!(state.name, "An");
    assert!(state.flags.video);
    assert_eq!(state.status_params.count, Some(2));
    assert_eq!(state.members[0].src, "41");
    assert!(state.members[0].media.muted);
}

#[test]
fn incoming_voice_and_video_phases_are_distinct() {
    assert_eq!(Phase::parse("incoming"), Phase::Incoming);
    assert_eq!(Phase::parse("outgoing"), Phase::Outgoing);
    assert_eq!(Phase::parse("connecting"), Phase::Connecting);
    assert_eq!(Phase::parse("connected"), Phase::Connected);
    assert_eq!(Phase::parse(""), Phase::Ended);
}
