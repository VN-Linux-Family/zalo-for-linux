use super::*;

#[test]
fn translates_both_shipped_locales() {
    let mut i18n = I18n::new(Locale::Vi);
    assert_eq!(i18n.tr("end"), "Kết thúc");
    i18n.set_locale(Locale::En);
    assert_eq!(i18n.tr("end"), "End call");
}

#[test]
fn unknown_keys_fall_back_to_the_key() {
    let i18n = I18n::new(Locale::En);
    assert_eq!(i18n.tr("not.a.message"), "not.a.message");
}

#[test]
fn expands_invite_counts_and_durations() {
    let i18n = I18n::new(Locale::En);
    let text = i18n.t(
        "groupParticipants",
        &Params {
            count: Some(3),
            names: vec!["An".into(), "Bình".into()],
            ..Params::default()
        },
    );
    assert_eq!(text, "3 people: You, An, Bình");

    let text = i18n.t(
        "endedWithDuration",
        &Params {
            duration: Some(12),
            ..Params::default()
        },
    );
    assert_eq!(text, "Ended — 12 s");
}
