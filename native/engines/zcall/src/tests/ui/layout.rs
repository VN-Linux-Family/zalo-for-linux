use super::*;

#[test]
fn video_window_uses_the_darwin_size_on_a_1080p_screen() {
    let scale = vec2(1920.0, 1080.0);
    let size = crate::ui::size::video_for_screen(scale);
    assert_eq!(size, vec2(960.0, 540.0));
    assert_eq!(centered(size, scale), pos2(480.0, 270.0));
}

#[test]
fn voice_window_keeps_the_legacy_js_size() {
    let scale = vec2(1920.0, 1080.0);
    let size = crate::ui::size::voice_for_screen(scale);
    assert_eq!(size, vec2(450.0, 672.0));
    assert_eq!(centered(size, scale), pos2(735.0, 204.0));
}

#[test]
fn incoming_notice_uses_the_right_height_and_corner() {
    assert_eq!(crate::ui::size::incoming(true, false), vec2(344.0, 291.0));
    assert_eq!(crate::ui::size::incoming(true, true), vec2(344.0, 232.0));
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
fn compact_window_uses_the_js_spec_size_and_stays_top_right() {
    assert_eq!(crate::ui::size::compact(), vec2(300.0, 264.0));
    assert_eq!(compact_pos(vec2(1920.0, 1080.0)), pos2(1581.0, 64.0));
}

#[test]
fn bar_centre_cluster_is_clamped() {
    assert_eq!(center_x(960.0), 480.0);
    assert_eq!(center_x(300.0), 208.0);
}
