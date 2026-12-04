//! Fonts loaded from the deployment folder beside the binary.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use ab_glyph::FontArc;

fn font_dirs(exe_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = crate::assets::env_dir("ZCAP_FONT_DIR") {
        dirs.push(dir);
    }
    for root in crate::assets::roots(exe_dir) {
        dirs.push(root.join("fonts"));
        dirs.push(root.join("ui/fonts"));
    }
    dirs
}

fn font_files(exe_dir: &Path) -> Vec<PathBuf> {
    let mut files = BTreeMap::new();
    for dir in font_dirs(exe_dir) {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "ttf")
                && let Some(name) = path.file_name()
            {
                files.entry(name.to_owned()).or_insert(path);
            }
        }
    }
    files.into_values().collect()
}

fn is_ui_face(path: &Path) -> bool {
    let name = path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    [
        "Segoe-UI-Variable-Static-Text.ttf",
        "Segoe-UI-Variable-Static-Text-Semibold.ttf",
    ]
    .contains(&name.as_str())
}

/// Register the bundled Segoe UI faces the overlay actually uses.
#[must_use]
pub fn load_ui_fonts(exe_dir: &Path) -> Vec<Vec<u8>> {
    font_files(exe_dir)
        .into_iter()
        .filter(|path| is_ui_face(path))
        .filter_map(|path| std::fs::read(path).ok())
        .collect()
}

/// Pick the body family from the bundled faces.
#[must_use]
pub fn ui_family(fonts: &[Vec<u8>]) -> Option<String> {
    let mut db = fontdb::Database::new();
    for bytes in fonts {
        db.load_font_data(bytes.clone());
    }
    let mut fallback = None;
    for face in db.faces() {
        let Some((name, _)) = face.families.first() else {
            continue;
        };
        if name == crate::ui::theme::UI_FONT {
            return Some(name.clone());
        }
        if fallback.is_none()
            && name.contains("Text")
            && !name.contains("Light")
            && !name.contains("Bold")
        {
            fallback = Some(name.clone());
        }
    }
    fallback
}

/// A normal text face for annotations. Zalo bundles Segoe UI; the system sans
/// face is the fallback when assets are missing.
pub fn load_text_font(exe_dir: &Path) -> Option<Arc<FontArc>> {
    let files = font_files(exe_dir);
    let preferred = files
        .iter()
        .find(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy() == "Segoe-UI-Variable-Static-Text.ttf")
        })
        .or_else(|| {
            files.iter().find(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().contains("-Text"))
            })
        })
        .cloned();
    if let Some(path) = preferred
        && let Ok(bytes) = std::fs::read(path)
        && let Ok(font) = FontArc::try_from_vec(bytes)
    {
        return Some(Arc::new(font));
    }
    system_text_font()
}

fn system_text_font() -> Option<Arc<FontArc>> {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    let query = fontdb::Query {
        families: &[fontdb::Family::SansSerif],
        weight: fontdb::Weight::NORMAL,
        stretch: fontdb::Stretch::Normal,
        style: fontdb::Style::Normal,
    };
    let id = db.query(&query)?;
    let (source, _) = db.face_source(id)?;
    let bytes: Vec<u8> = match source {
        fontdb::Source::Binary(data) | fontdb::Source::SharedFile(_, data) => {
            data.as_ref().as_ref().to_vec()
        }
        fontdb::Source::File(path) => std::fs::read(path).ok()?,
    };
    FontArc::try_from_vec(bytes).ok().map(Arc::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_is_empty_without_assets() {
        let dir = std::env::temp_dir().join(format!("zcap-fonts-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        assert_eq!(load_ui_fonts(&dir).len(), 0);
        assert!(ui_family(&[]).is_none());
    }
}
