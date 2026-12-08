use super::select_audio_backend;
use crate::devices::AudioBackend;
use std::cell::RefCell;

#[test]
fn explicit_pulse_never_probes_pipewire() {
    let calls = RefCell::new(Vec::new());
    let selected = select_audio_backend(
        AudioBackend::Pulse,
        "audio capture",
        || {
            calls.borrow_mut().push("pulse");
            Ok("Pulse")
        },
        || {
            calls.borrow_mut().push("pipewire");
            Ok("PipeWire")
        },
    )
    .unwrap();
    assert_eq!(selected, "Pulse");
    assert_eq!(*calls.borrow(), ["pulse"]);
}

#[test]
fn explicit_pipewire_never_probes_pulse() {
    let calls = RefCell::new(Vec::new());
    let selected = select_audio_backend(
        AudioBackend::PipeWire,
        "audio playback",
        || {
            calls.borrow_mut().push("pulse");
            Ok("Pulse")
        },
        || {
            calls.borrow_mut().push("pipewire");
            Ok("PipeWire")
        },
    )
    .unwrap();
    assert_eq!(selected, "PipeWire");
    assert_eq!(*calls.borrow(), ["pipewire"]);
}

#[test]
fn auto_prefers_pulse_and_does_not_probe_pipewire_on_success() {
    let calls = RefCell::new(Vec::new());
    let selected = select_audio_backend(
        AudioBackend::Auto,
        "audio playback",
        || {
            calls.borrow_mut().push("pulse");
            Ok("Pulse")
        },
        || {
            calls.borrow_mut().push("pipewire");
            Ok("PipeWire")
        },
    )
    .unwrap();
    assert_eq!(selected, "Pulse");
    assert_eq!(*calls.borrow(), ["pulse"]);
}

#[test]
fn auto_falls_back_to_pipewire_only_after_pulse_fails() {
    let calls = RefCell::new(Vec::new());
    let selected = select_audio_backend(
        AudioBackend::Auto,
        "audio capture",
        || {
            calls.borrow_mut().push("pulse");
            Err("Pulse unavailable".into())
        },
        || {
            calls.borrow_mut().push("pipewire");
            Ok("PipeWire")
        },
    )
    .unwrap();
    assert_eq!(selected, "PipeWire");
    assert_eq!(*calls.borrow(), ["pulse", "pipewire"]);
}

#[test]
fn auto_reports_both_backend_failures() {
    let error = select_audio_backend::<()>(
        AudioBackend::Auto,
        "audio playback",
        || Err("Pulse unavailable".into()),
        || Err("PipeWire unavailable".into()),
    )
    .unwrap_err();
    assert!(error.contains("audio playback auto-detect failed"));
    assert!(error.contains("PulseAudio: Pulse unavailable"));
    assert!(error.contains("PipeWire: PipeWire unavailable"));
}
