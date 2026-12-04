//! Search roots for bundled fonts, icons and optional OCR files.
//!
//! The helper is deployed beside Zalo, from a system install, from an
//! `AppImage` and from this workspace during development. Assets must be found
//! in every one of those layouts, not only next to the running binary.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

fn push(roots: &mut Vec<PathBuf>, seen: &mut HashSet<PathBuf>, path: PathBuf) {
    if path.as_os_str().is_empty() {
        return;
    }
    if seen.insert(path.clone()) {
        roots.push(path);
    }
}

/// Directories that contain `icons/`, `fonts/` or `ui/fonts/`.
#[must_use]
pub fn roots(exe_dir: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut seen = HashSet::new();

    for key in ["ZCAP_ASSETS_DIR", "ZCAP_ASSET_DIR", "ZALOCAP_ASSETS_DIR"] {
        if let Some(value) = std::env::var_os(key) {
            let path = PathBuf::from(value);
            push(&mut roots, &mut seen, path.join("assets"));
            push(&mut roots, &mut seen, path);
        }
    }

    push(&mut roots, &mut seen, exe_dir.join("assets"));
    push(&mut roots, &mut seen, exe_dir.join("../assets"));
    push(&mut roots, &mut seen, exe_dir.join("../screenshot-assets"));
    push(
        &mut roots,
        &mut seen,
        exe_dir.join("../../screenshot-assets"),
    );
    push(&mut roots, &mut seen, exe_dir.join("../../assets"));

    for base in ["/usr/share", "/usr/local/share", "/opt"] {
        push(&mut roots, &mut seen, PathBuf::from(base).join("zcap"));
    }
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME") {
        push(&mut roots, &mut seen, PathBuf::from(data_home).join("zcap"));
    } else if let Some(home) = std::env::var_os("HOME") {
        push(
            &mut roots,
            &mut seen,
            PathBuf::from(home).join(".local/share/zcap"),
        );
    }

    // Development builds live under target/{debug,release}; the workspace is
    // still the reliable source for the reference assets.
    if let Some(manifest) = option_env!("CARGO_MANIFEST_DIR") {
        push(
            &mut roots,
            &mut seen,
            PathBuf::from(manifest).join("assets"),
        );
        push(
            &mut roots,
            &mut seen,
            PathBuf::from(manifest).join("../../screenshot-assets"),
        );
    }

    roots
}

/// `icons/zalo.ico`, editable beside the deployed helper.
#[must_use]
pub fn window_icon(exe_dir: &Path) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = roots(exe_dir)
        .into_iter()
        .map(|root| root.join("icons"))
        .collect();
    if let Some(dir) = env_dir("ZCAP_ICON_DIR") {
        dirs.insert(0, dir);
    }
    dirs.iter()
        .map(|dir| dir.join("zalo.ico"))
        .find(|p| p.is_file())
}

/// Extra directories explicitly configured for one asset type.
#[must_use]
pub fn env_dir(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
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
    fn deployment_and_manifest_roots_are_both_present() {
        let exe = std::env::temp_dir().join(format!("zcap-assets-{}", std::process::id()));
        let roots = roots(&exe);
        assert!(roots.contains(&exe.join("assets")));
        if let Some(manifest) = option_env!("CARGO_MANIFEST_DIR") {
            assert!(roots.contains(&PathBuf::from(manifest).join("assets")));
        }
    }
}
