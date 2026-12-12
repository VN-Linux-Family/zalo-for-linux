use super::*;

#[test]
fn connecting_clears_the_stale_pre_answer_receive_timer() {
    let media = ZrtcMediaBackend::new().expect("media backend");
    media.force_media_timeout_for_test();
    assert!(
        media.media_timed_out(),
        "the stale pre-answer timer must look expired"
    );
    media.mark_media_connected();
    assert!(
        !media.media_timed_out(),
        "a newly connected call must not inherit the pre-answer silence timer"
    );
}
