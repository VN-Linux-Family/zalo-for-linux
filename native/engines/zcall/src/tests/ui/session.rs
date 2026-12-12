use super::*;

#[test]
fn custom_controls_map_to_engine_actions() {
    assert_eq!(action_json(Action::Hangup)["action"], "hangup");
    assert_eq!(action_json(Action::Mute { on: true })["on"], true);
    assert_eq!(action_json(Action::Camera { on: false })["on"], false);
    assert_eq!(action_json(Action::Speaker { off: true })["on"], true);
    assert_eq!(
        action_json(Action::Accept { cam_off: true })["camStartOff"],
        true
    );
    assert_eq!(action_json(Action::Reject)["action"], "reject");
    assert_eq!(
        action_json(Action::InviteMembers)["action"],
        "inviteMembers"
    );
    assert_eq!(action_json(Action::ScreenStop)["on"], false);
    assert_eq!(action_json(Action::MicVolume { value: 42 })["value"], 42);
    assert_eq!(action_json(Action::MicAutoGain { on: false })["on"], false);
    assert_eq!(action_json(Action::Tile { src: 7, width: 640 })["src"], 7);
    assert_eq!(
        action_json(Action::ScreenStartMonitor { request: 3 })["source"],
        "monitor"
    );
}
