//! Fonts loaded from the deployment folder beside the binary.

use std::{path::Path, sync::Arc};

use ab_glyph::FontArc;

const TEXT_FACE: &str = "Segoe-UI-Variable-Static-Text.ttf";
const SEMIBOLD_FACE: &str = "Segoe-UI-Variable-Static-Text-Semibold.ttf";

fn font_path(exe_dir: &Path, name: &str) -> Option<std::path::PathBuf> {
    let path = crate::assets::root(exe_dir).join("fonts").join(name);
    path.is_file().then_some(path)
}

/// Load exactly the two faces the overlay uses: Segoe UI Text for body text and
/// Semibold for medium labels. The annotation font is parsed from the same Text
/// bytes instead of reading that file a second time.
#[must_use]
pub fn load_overlay_fonts(exe_dir: &Path) -> (Vec<Vec<u8>>, Option<Arc<FontArc>>) {
    let text_bytes = font_path(exe_dir, TEXT_FACE).and_then(|path| std::fs::read(path).ok());
    let semibold_bytes =
        font_path(exe_dir, SEMIBOLD_FACE).and_then(|path| std::fs::read(path).ok());
    let text_font = text_bytes
        .as_deref()
        .and_then(|bytes| FontArc::try_from_vec(bytes.to_vec()).ok())
        .map(Arc::new)
        .or_else(system_text_font);
    let mut ui = Vec::with_capacity(2);
    if let Some(bytes) = text_bytes {
        ui.push(bytes);
    }
    if let Some(bytes) = semibold_bytes {
        ui.push(bytes);
    }
    (ui, text_font)
}

/// A normal text face for annotations. Zalo bundles Segoe UI; the system sans
/// face is the fallback when assets are missing.
pub fn load_text_font(exe_dir: &Path) -> Option<Arc<FontArc>> {
    if let Some(path) = font_path(exe_dir, TEXT_FACE)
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
        assert_eq!(load_overlay_fonts(&dir).0.len(), 0);
    }
}
