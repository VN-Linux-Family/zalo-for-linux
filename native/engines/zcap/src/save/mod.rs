//! Screenshot paths and the portal save dialog.

use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result};
use image::RgbaImage;

#[must_use]
pub fn epoch_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[must_use]
pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/tmp"), PathBuf::from)
}

fn xdg_pictures() -> PathBuf {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map_or_else(|| home_dir().join(".config"), PathBuf::from)
        .join("user-dirs.dirs");
    if let Ok(text) = std::fs::read_to_string(config) {
        for line in text.lines() {
            if let Some(value) = line.trim().strip_prefix("XDG_PICTURES_DIR=") {
                let value = value.trim().trim_matches('"');
                if value != "$HOME" {
                    return PathBuf::from(value.replace("$HOME", &home_dir().to_string_lossy()));
                }
            }
        }
    }
    home_dir().join("Pictures")
}

#[must_use]
pub fn forward_path() -> Option<PathBuf> {
    let dir = std::env::temp_dir().join("zscr");
    std::fs::create_dir_all(&dir).ok()?;
    let stamp = epoch_seconds();
    for index in 0..100 {
        let path = dir.join(format!("zscr_{stamp}_{index}.png"));
        if !path.exists() {
            return Some(path);
        }
    }
    None
}

#[must_use]
pub fn default_save_path() -> PathBuf {
    xdg_pictures().join(format!("screenshot_{}.png", epoch_seconds()))
}

/// Ask the desktop portal for a target.
/// `Err` means the portal is unavailable; `Ok(None)` means the user cancelled.
pub fn ask_save_path(default: &Path) -> Result<Option<PathBuf>> {
    use ashpd::desktop::file_chooser::SelectedFiles;

    let name = default
        .file_name()
        .context("default save name")?
        .to_string_lossy()
        .into_owned();
    let request = SelectedFiles::save_file()
        .title("Save as")
        .modal(true)
        .current_name(Some(name.as_str()))
        .filter(
            ashpd::desktop::file_chooser::FileFilter::new("PNG image")
                .mimetype("image/png")
                .glob("*.png"),
        );
    let request = request.current_folder(xdg_pictures())?;
    let request = request.send();
    let selected = crate::runtime::block_on(async {
        let request = request.await.map_err(|error| anyhow::anyhow!(error))?;
        request.response().map_err(|error| anyhow::anyhow!(error))
    });
    let selected = match selected {
        Ok(selected) => selected,
        Err(error) => {
            let text = error.to_string().to_ascii_lowercase();
            if text.contains("cancel") {
                return Ok(None);
            }
            return Err(error);
        }
    };
    Ok(selected
        .uris()
        .first()
        .and_then(|uri| file_uri_to_path(uri.as_str())))
}

fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let encoded = uri.strip_prefix("file://")?;
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(&encoded[i + 1..i + 3], 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    Some(PathBuf::from(String::from_utf8_lossy(&out).into_owned()))
}

pub fn write_png(path: &Path, image: &RgbaImage) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    image
        .save(path)
        .with_context(|| format!("write {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_portal_uris() {
        assert_eq!(
            file_uri_to_path("file:///tmp/a%20b.png"),
            Some(PathBuf::from("/tmp/a b.png"))
        );
        assert_eq!(file_uri_to_path("https://example.com/x"), None);
    }

    #[test]
    fn default_name_has_png_extension() {
        assert_eq!(default_save_path().extension().unwrap(), "png");
    }
}
