//! Deployed asset paths beside the helper.

use std::path::{Path, PathBuf};

/// The only asset directory: `<exe dir>/assets`.
#[must_use]
pub fn root(exe_dir: &Path) -> PathBuf {
    exe_dir.join("assets")
}

/// `assets/icons/zalo.ico`, editable beside the deployed helper.
#[must_use]
pub fn window_icon(exe_dir: &Path) -> Option<PathBuf> {
    let path = root(exe_dir).join("icons/zalo.ico");
    path.is_file().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_icon_is_found_beside_the_binary() {
        let exe = std::env::temp_dir().join(format!("zcap-icon-{}", std::process::id()));
        let icons = exe.join("assets/icons");
        std::fs::create_dir_all(&icons).unwrap();
        std::fs::write(icons.join("zalo.ico"), b"ico").unwrap();
        let found = window_icon(&exe).unwrap();
        assert!(found.ends_with("icons/zalo.ico"));
        let _ = std::fs::remove_dir_all(&exe);
    }

    #[test]
    fn window_icon_is_empty_without_assets() {
        let exe = std::env::temp_dir().join(format!("zcap-no-icon-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&exe);
        assert!(window_icon(&exe).is_none());
        let _ = std::fs::remove_dir_all(&exe);
    }
}
