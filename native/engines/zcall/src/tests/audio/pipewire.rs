use super::{pipewire_inventory_from_globals, selected_audio_global};
use pipewire_client::PipeWireGlobal;

fn global(id: u32, interface: &str, properties: &[(&str, &str)]) -> PipeWireGlobal {
    PipeWireGlobal {
        id,
        permissions: 0,
        interface: interface.into(),
        version: 3,
        properties: properties
            .iter()
            .map(|(key, value)| ((*key).into(), (*value).into()))
            .collect(),
    }
}

#[test]
fn selected_audio_node_matches_name_serial_or_global_id_and_class() {
    let globals = vec![
        global(
            11,
            "PipeWire:Interface:Node",
            &[
                ("media.class", "Audio/Source"),
                ("node.name", "mic.usb"),
                ("object.serial", "101"),
            ],
        ),
        global(
            12,
            "PipeWire:Interface:Node",
            &[
                ("media.class", "Audio/Sink"),
                ("node.name", "speaker.usb"),
                ("object.serial", "102"),
            ],
        ),
    ];
    assert_eq!(
        selected_audio_global(&globals, Some("mic.usb"), "Audio/Source", None)
            .unwrap()
            .id,
        11
    );
    assert_eq!(
        selected_audio_global(&globals, Some("101"), "Audio/Source", None)
            .unwrap()
            .id,
        11
    );
    assert_eq!(
        selected_audio_global(&globals, Some("12"), "Audio/Sink", None)
            .unwrap()
            .id,
        12
    );
    assert!(
        selected_audio_global(&globals, Some("speaker.usb"), "Audio/Source", None).is_err()
    );
    assert!(selected_audio_global(&globals, Some("missing"), "Audio/Sink", None).is_err());
}

#[test]
fn server_default_audio_node_overrides_session_priority() {
    let globals = vec![
        global(
            11,
            "PipeWire:Interface:Node",
            &[
                ("media.class", "Audio/Source"),
                ("node.name", "mic.default"),
                ("priority.session", "10"),
            ],
        ),
        global(
            12,
            "PipeWire:Interface:Node",
            &[
                ("media.class", "Audio/Source"),
                ("node.name", "mic.high-priority"),
                ("priority.session", "100"),
            ],
        ),
    ];
    assert_eq!(
        selected_audio_global(&globals, None, "Audio/Source", Some("mic.default"))
            .unwrap()
            .id,
        11
    );
    assert_eq!(
        selected_audio_global(&globals, None, "Audio/Source", Some("missing"))
            .unwrap()
            .id,
        12
    );
}

#[test]
fn default_audio_node_uses_highest_session_priority() {
    let globals = vec![
        global(
            11,
            "PipeWire:Interface:Node",
            &[
                ("media.class", "Audio/Sink"),
                ("node.name", "speaker.low"),
                ("priority.session", "10"),
            ],
        ),
        global(
            12,
            "PipeWire:Interface:Node",
            &[
                ("media.class", "Audio/Sink"),
                ("node.name", "speaker.default"),
                ("priority.session", "100"),
            ],
        ),
    ];
    assert_eq!(
        selected_audio_global(&globals, None, "Audio/Sink", None)
            .unwrap()
            .id,
        12
    );
}

#[test]
fn pipewire_inventory_lists_only_audio_nodes_with_stable_ids_and_labels() {
    let globals = vec![
        global(
            11,
            "PipeWire:Interface:Node",
            &[
                ("media.class", "Audio/Source"),
                ("node.name", "mic.usb"),
                ("node.description", "USB Microphone"),
            ],
        ),
        global(
            12,
            "PipeWire:Interface:Node",
            &[
                ("media.class", "Audio/Sink"),
                ("object.serial", "202"),
                ("node.nick", "USB Speakers"),
            ],
        ),
        global(
            13,
            "PipeWire:Interface:Node",
            &[("media.class", "Video/Source")],
        ),
        global(14, "PipeWire:Interface:Client", &[]),
        global(
            15,
            "PipeWire:Interface:Node",
            &[("media.class", "Audio/Source")],
        ),
    ];
    let inventory = pipewire_inventory_from_globals(&globals, Some("mic.usb"), Some("202"));
    assert_eq!(inventory.sources.len(), 2);
    assert_eq!(inventory.sources[0].id, "mic.usb");
    assert_eq!(inventory.sources[0].label, "USB Microphone");
    assert_eq!(inventory.sources[1].id, "15");
    assert_eq!(inventory.sources[1].label, "15");
    assert_eq!(inventory.sinks.len(), 1);
    assert_eq!(inventory.sinks[0].id, "202");
    assert_eq!(inventory.sinks[0].label, "USB Speakers");
    assert_eq!(inventory.default_source, "mic.usb");
    assert_eq!(inventory.default_sink, "202");
}

#[test]
#[ignore = "requires a live PipeWire session with an audio source; query-only"]
fn native_pipewire_audio_inventory_is_queryable() {
    let inventory = super::pipewire_device_inventory().expect("connect to PipeWire");
    assert!(
        !inventory.sources.is_empty(),
        "PipeWire reported no audio sources"
    );
    assert!(
        !inventory.sinks.is_empty(),
        "PipeWire reported no audio sinks"
    );
    if !inventory.default_source.is_empty() {
        assert!(
            inventory
                .sources
                .iter()
                .any(|device| device.id == inventory.default_source),
            "default PipeWire source must be listed"
        );
    }
    if !inventory.default_sink.is_empty() {
        assert!(
            inventory
                .sinks
                .iter()
                .any(|device| device.id == inventory.default_sink),
            "default PipeWire sink must be listed"
        );
    }
}

#[test]
#[ignore = "requires a live PipeWire session with default audio metadata"]
fn native_pipewire_defaults_resolve_to_audio_nodes() {
    let (mut client, globals) =
        super::connect_control_client().expect("connect to PipeWire control client");
    let (source, sink) = super::default_audio_names(&mut client, &globals);
    if let Some(source) = source {
        assert!(
            globals.iter().any(|global| {
                global.interface == "PipeWire:Interface:Node"
                    && global.property("media.class") == Some("Audio/Source")
                    && global.property("node.name") == Some(source.as_str())
            }),
            "default source '{source}' must match an audio source node"
        );
    }
    if let Some(sink) = sink {
        assert!(
            globals.iter().any(|global| {
                global.interface == "PipeWire:Interface:Node"
                    && global.property("media.class") == Some("Audio/Sink")
                    && global.property("node.name") == Some(sink.as_str())
            }),
            "default sink '{sink}' must match an audio sink node"
        );
    }
}

#[test]
#[ignore = "requires a live PipeWire session with an audio source; reads a short PCM block"]
fn native_pipewire_microphone_stream_exposes_pcm_meter() {
    let mut recorder = super::PipeWireRecorder::new(None).expect("open PipeWire microphone");
    let mut pcm = [0_u8; 640];
    recorder.read(&mut pcm).expect("capture microphone PCM");
    let meter = recorder.last_meter().expect("capture stream meter");
    assert_eq!(meter.channels.len(), 2);
    assert!(meter.frames > 0);
    assert!(meter.peak.is_finite() && meter.peak >= 0.0);
    assert!(meter.rms.is_finite() && meter.rms >= 0.0);
}

#[test]
#[ignore = "requires a live PipeWire session with an output sink; writes silence"]
fn native_pipewire_playback_accepts_silence() {
    let mut player = super::PipeWirePlayer::new(None).expect("open PipeWire playback");
    for _ in 0..5 {
        player
            .write(&[0_u8; 640])
            .expect("write a 20 ms silence frame to PipeWire playback");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
#[ignore = "requires a live PipeWire session; changes and restores output sink controls"]
fn native_pipewire_sink_volume_and_mute_are_applied_and_restored() {
    let before = super::pipewire_get_sink_info(None)
        .expect("read default PipeWire output sink controls");
    let exercise = || -> Result<(u8, bool), String> {
        let changed_volume = if before.pct >= 90 { 70 } else { 95 };
        super::pipewire_set_sink_volume(None, changed_volume)?;
        std::thread::sleep(std::time::Duration::from_millis(100));
        let volume = super::pipewire_get_sink_info(None)
            .ok_or_else(|| "read changed PipeWire sink volume".to_owned())?;
        super::pipewire_set_sink_mute(None, !before.muted)?;
        std::thread::sleep(std::time::Duration::from_millis(100));
        let mute = super::pipewire_get_sink_info(None)
            .ok_or_else(|| "read changed PipeWire sink mute".to_owned())?;
        Ok((volume.pct, mute.muted))
    };
    let exercise_result = exercise();
    let restore_volume = super::pipewire_set_sink_volume(None, before.pct);
    let restore_mute = super::pipewire_set_sink_mute(None, before.muted);
    let (changed_volume, changed_mute) =
        exercise_result.expect("PipeWire sink controls must take effect");
    restore_volume.expect("restore original PipeWire sink volume");
    restore_mute.expect("restore original PipeWire sink mute");
    assert_eq!(changed_volume, if before.pct >= 90 { 70 } else { 95 });
    assert_eq!(changed_mute, !before.muted);
    let after =
        super::pipewire_get_sink_info(None).expect("read restored PipeWire sink controls");
    assert_eq!(after.pct, before.pct);
    assert_eq!(after.muted, before.muted);
}

#[test]
#[ignore = "requires a live PipeWire session; syncs source controls while capturing"]
fn native_pipewire_source_controls_track_external_changes() {
    let before = super::pipewire_get_source_info(None).expect("read source controls");
    let mut recorder = super::PipeWireRecorder::new(None).expect("open capture");
    let mut pcm = [0_u8; 640];
    recorder.read(&mut pcm).expect("prime capture");

    let changed_volume = if before.pct >= 90 { 70 } else { 95 };
    super::pipewire_set_source_volume(None, changed_volume).expect("set volume");
    std::thread::sleep(std::time::Duration::from_millis(100));
    let volume = super::pipewire_get_source_info(None).expect("read changed volume");
    assert_eq!(volume.pct, changed_volume);

    super::pipewire_set_source_mute(None, !before.muted).expect("toggle mute");
    std::thread::sleep(std::time::Duration::from_millis(100));
    let mute = super::pipewire_get_source_info(None).expect("read toggled mute");
    assert_eq!(mute.muted, !before.muted);

    super::pipewire_set_source_volume(None, before.pct).expect("restore volume");
    super::pipewire_set_source_mute(None, before.muted).expect("restore mute");
    recorder.read(&mut pcm).expect("capture after control");
}

#[test]
#[ignore = "requires a live PipeWire session; changes and restores microphone controls"]
fn native_pipewire_microphone_volume_and_mute_are_applied_and_restored() {
    let before = super::pipewire_get_source_info(None)
        .expect("read default PipeWire microphone controls");
    let exercise = || -> Result<(u8, bool), String> {
        let changed_volume = if before.pct >= 90 { 70 } else { 95 };
        super::pipewire_set_source_volume(None, changed_volume)?;
        std::thread::sleep(std::time::Duration::from_millis(100));
        let volume = super::pipewire_get_source_info(None)
            .ok_or_else(|| "read changed PipeWire microphone volume".to_owned())?;
        super::pipewire_set_source_mute(None, !before.muted)?;
        std::thread::sleep(std::time::Duration::from_millis(100));
        let mute = super::pipewire_get_source_info(None)
            .ok_or_else(|| "read changed PipeWire microphone mute".to_owned())?;
        Ok((volume.pct, mute.muted))
    };
    let exercise_result = exercise();

    // Restore the user's original microphone settings even if an assertion fails.
    let restore_volume = super::pipewire_set_source_volume(None, before.pct);
    let restore_mute = super::pipewire_set_source_mute(None, before.muted);
    let (changed_volume, changed_mute) =
        exercise_result.expect("PipeWire microphone controls must take effect");
    restore_volume.expect("restore original PipeWire microphone volume");
    restore_mute.expect("restore original PipeWire microphone mute");
    assert_eq!(changed_volume, if before.pct >= 90 { 70 } else { 95 });
    assert_eq!(changed_mute, !before.muted);
    let after = super::pipewire_get_source_info(None)
        .expect("verify restored PipeWire microphone controls");
    assert_eq!(after.pct, before.pct);
    assert_eq!(after.muted, before.muted);
}
