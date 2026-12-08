use super::*;

#[test]
fn video_window_matches_the_960x540_reference_on_a_1080p_screen() {
    assert_eq!(video_size(vec2(1920.0, 1080.0)), vec2(960.0, 540.0));
}

#[test]
fn voice_window_matches_the_448x550_reference() {
    assert_eq!(voice_size(vec2(1920.0, 1080.0)), vec2(448.0, 550.0));
}

#[test]
fn incoming_notice_uses_the_right_height_and_corner() {
    assert_eq!(incoming_size(true, false), vec2(344.0, 291.0));
    assert_eq!(incoming_size(true, true), vec2(344.0, 232.0));
    assert_eq!(incoming_pos(vec2(1920.0, 1080.0)), pos2(1566.0, 10.0));
}

#[test]
fn grid_uses_the_largest_cell_and_centres_it() {
    let layout = grid_layout(4, 960.0, 490.0);
    assert!(layout.valid);
    assert_eq!(layout.cols, 2);
    assert_eq!(layout.rows, 2);
    let first = grid_cell(&layout, 0);
    let last = grid_cell(&layout, 3);
    assert!(first.width() > 0.0);
    assert!((first.center().x - (960.0 - last.center().x)).abs() < 0.01);
}

#[test]
fn compact_window_sits_at_the_top_right() {
    assert_eq!(compact_pos(vec2(1920.0, 1080.0)), pos2(1581.0, 64.0));
}

#[test]
fn bar_centre_cluster_is_clamped() {
    assert_eq!(center_x(960.0), 480.0);
    assert_eq!(center_x(300.0), 208.0);
}
