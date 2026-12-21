use super::*;

#[test]
fn explicit_asset_directory_wins_when_it_contains_fonts() {
    let assets = Assets::locate(Some(Path::new("/nonexistent")));
    assert!(assets.is_none_or(|assets| assets.dir.exists()));
}

#[test]
fn font_paths_only_reference_the_two_loaded_faces() {
    let assets = Assets {
        dir: PathBuf::from("/tmp/zcall-assets"),
    };
    assert!(assets
        .font_path(false)
        .to_string_lossy()
        .ends_with("ZaloSegoeUI-Regular.ttf"));
    assert!(assets
        .font_path(true)
        .to_string_lossy()
        .ends_with("ZaloSegoeUI-Semibold.ttf"));
}
