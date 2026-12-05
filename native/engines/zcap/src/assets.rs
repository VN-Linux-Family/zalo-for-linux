//! Search roots for bundled fonts, icons and optional OCR files.
//!
//! The helper is deployed beside Zalo, from a system install, from an
//! `AppImage` and from this workspace during development. Assets must be found
//! in every one of those layouts, not only next to the running binary.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use image::RgbaImage;
use x11rb::{
    connection::Connection,
    protocol::xproto::{AtomEnum, ConnectionExt as _, Window},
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

/// `_NET_WM_ICON` of a window owned by the parent process, i.e. Zalo itself.
/// Keeps the helper's titlebar icon identical to the application that spawned
/// it; X11 only, since Wayland has no window icon property.
#[must_use]
pub fn parent_window_icon() -> Option<RgbaImage> {
    let pid = std::os::unix::process::parent_id();
    let (conn, screen_num) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen_num)?.root;
    let atom = |name: &[u8]| -> Option<u32> {
        Some(conn.intern_atom(false, name).ok()?.reply().ok()?.atom)
    };
    let pid_atom = atom(b"_NET_WM_PID")?;
    let icon_atom = atom(b"_NET_WM_ICON")?;

    let mut stack = vec![root];
    let mut best = None;
    while let Some(window) = stack.pop() {
        if window_belongs_to(&conn, window, pid_atom, pid)
            && let Some(icon) = window_argb_icon(&conn, window, icon_atom)
        {
            let area = u64::from(icon.width()) * u64::from(icon.height());
            if best.as_ref().is_none_or(|(best_area, _)| area > *best_area) {
                best = Some((area, icon));
            }
        }
        if let Ok(reply) = conn.query_tree(window).ok()?.reply() {
            stack.extend(reply.children);
        }
    }
    best.map(|(_, icon)| icon)
}

fn window_belongs_to(conn: &impl Connection, window: Window, atom: u32, pid: u32) -> bool {
    conn.get_property(false, window, atom, AtomEnum::CARDINAL, 0, 1)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .and_then(|reply| reply.value32().and_then(|mut values| values.next()))
        == Some(pid)
}

fn window_argb_icon(conn: &impl Connection, window: Window, atom: u32) -> Option<RgbaImage> {
    let reply = conn
        .get_property(false, window, atom, AtomEnum::CARDINAL, 0, u32::MAX)
        .ok()?
        .reply()
        .ok()?;
    let data: Vec<u32> = reply.value32()?.collect();
    icon_from_argb(&data)
}

/// `_NET_WM_ICON` is a sequence of `width, height, ARGB pixels` images; keep
/// the largest one (icons usually ship several sizes).
fn icon_from_argb(data: &[u32]) -> Option<RgbaImage> {
    let mut best: Option<(u64, RgbaImage)> = None;
    let mut offset = 0;
    while offset + 2 <= data.len() {
        let width = data[offset];
        let height = data[offset + 1];
        offset += 2;
        let count = usize::try_from(u64::from(width) * u64::from(height)).ok()?;
        let pixels = data.get(offset..offset.checked_add(count)?)?;
        offset += count;
        if width == 0 || height == 0 {
            continue;
        }
        let area = u64::from(width) * u64::from(height);
        if best
            .as_ref()
            .is_some_and(|(best_area, _)| area <= *best_area)
        {
            continue;
        }
        let mut image = RgbaImage::new(width, height);
        for (pixel, argb) in image.pixels_mut().zip(pixels) {
            pixel.0 = [
                (argb >> 16) as u8,
                (argb >> 8) as u8,
                *argb as u8,
                (argb >> 24) as u8,
            ];
        }
        best = Some((area, image));
    }
    best.map(|(_, image)| image)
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
    fn net_wm_icon_keeps_the_largest_image() {
        // 1x1 red, then 2x2 blue; the second must win.
        let data = [
            1,
            1,
            0xffff_0000,
            2,
            2,
            0xff00_00ff,
            0xff00_00ff,
            0xff00_00ff,
            0xff00_00ff,
        ];
        let icon = icon_from_argb(&data).unwrap();
        assert_eq!((icon.width(), icon.height()), (2, 2));
        assert_eq!(icon.get_pixel(0, 0).0, [0, 0, 255, 255]);
    }

    #[test]
    fn net_wm_icon_rejects_truncated_data() {
        assert!(icon_from_argb(&[4, 4, 0xffff_ffff]).is_none());
        assert!(icon_from_argb(&[]).is_none());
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
