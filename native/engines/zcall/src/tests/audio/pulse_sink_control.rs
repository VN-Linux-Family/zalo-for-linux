
#[test]
#[ignore = "requires a live PulseAudio-compatible server; changes and restores output sink controls"]
fn pulse_sink_volume_and_mute_are_applied_and_restored() {
    let before =
        super::pulse_get_sink_info(None).expect("read default PulseAudio output sink controls");
    let exercise = || -> Result<(u8, bool), String> {
        let changed_volume = if before.pct >= 90 { 70 } else { 95 };
        super::set_sink_volume(None, changed_volume)?;
        let volume = super::pulse_get_sink_info(None)
            .ok_or_else(|| "read changed PulseAudio sink volume".to_owned())?;
        super::set_sink_mute(None, !before.muted)?;
        let mute = super::pulse_get_sink_info(None)
            .ok_or_else(|| "read changed PulseAudio sink mute".to_owned())?;
        Ok((volume.pct, mute.muted))
    };
    let exercise_result = exercise();
    let restore_volume = super::set_sink_volume(None, before.pct);
    let restore_mute = super::set_sink_mute(None, before.muted);
    let (changed_volume, changed_mute) =
        exercise_result.expect("PulseAudio sink controls must take effect");
    restore_volume.expect("restore original PulseAudio sink volume");
    restore_mute.expect("restore original PulseAudio sink mute");
    assert_eq!(changed_volume, if before.pct >= 90 { 70 } else { 95 });
    assert_eq!(changed_mute, !before.muted);
    let after =
        super::pulse_get_sink_info(None).expect("read restored PulseAudio sink controls");
    assert_eq!(after.pct, before.pct);
    assert_eq!(after.muted, before.muted);
}
