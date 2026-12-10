use super::*;
use serde_json::json;

#[test]
fn first_state_selects_the_surface_and_never_a_startup_window() {
    let incoming = WindowKind::from_state(&json!({
        "type":"state","phase":"incoming","video":true,"group":false
    }));
    assert_eq!(
        incoming,
        WindowKind::Incoming {
            video: true,
            no_answer: false
        }
    );
    assert_eq!(incoming.size(), [344.0, 290.0]);

    let unsupported = WindowKind::from_state(&json!({
        "type":"state","phase":"incoming","video":true,"group":true,
        "statusCode":"incomingGroupUnsupported"
    }));
    assert_eq!(
        unsupported,
        WindowKind::Incoming {
            video: false,
            no_answer: true
        }
    );
    assert_eq!(unsupported.size(), [344.0, 232.0]);

    assert_eq!(
        WindowKind::from_state(&json!({"type":"state","phase":"connected","video":false})),
        WindowKind::Voice
    );
    assert_eq!(
        WindowKind::from_state(&json!({"type":"state","phase":"outgoing","video":true})),
        WindowKind::Video
    );
    assert_eq!(
        WindowKind::from_state(&json!({"type":"state","phase":"connected","group":true})),
        WindowKind::Video
    );
}
