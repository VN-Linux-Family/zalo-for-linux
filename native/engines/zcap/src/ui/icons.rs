//! Runtime icon lookup for the helper's deployed asset folder.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use eframe::egui::{
    self, Align2, Color32, ColorImage, FontFamily, FontId, Painter, Rect, TextureHandle,
    TextureOptions,
};

const FILES: &[(&str, &str)] = &[
    ("text", "light-text-icon.svg"),
    ("draw", "light-draw-icon.svg"),
    ("rectangle", "light-rectangle-icon.svg"),
    ("arrow", "light-arrow-icon.svg"),
    ("oval", "light-oval-icon.svg"),
    ("line", "light-line-icon.svg"),
    ("blur", "light-blur-icon.svg"),
    ("undo", "light-undo-icon.svg"),
    ("ocr", "ocr.svg"),
    ("cancel", "light-cancel-icon.svg"),
    ("forward", "light-forward-icon.svg"),
    ("truyenfile", "light-truyenfile-icon.svg"),
    ("save", "light-save-icon.svg"),
    ("copy", "light-copy-icon.svg"),
    ("done", "light-done-icon.svg"),
    ("zoom", "zoom-in.svg"),
    ("close", "Close.svg"),
];

/// SVGs are rendered at twice the requested size as an alpha mask, then tinted
/// with the foreground color. Keep the same mask and cache it per
/// (icon, size, tint).
pub(super) type IconCache = HashMap<(String, u32, [u8; 4]), TextureHandle>;

#[derive(Clone, Copy)]
pub(super) struct IconSpec<'a> {
    pub name: &'a str,
    pub rect: Rect,
    pub size: f32,
    pub color: Color32,
}

#[derive(Clone, Default)]
pub struct Icons {
    paths: HashMap<&'static str, PathBuf>,
}

impl Icons {
    #[must_use]
    pub fn discover(exe_dir: &Path) -> Self {
        let dir = crate::assets::root(exe_dir).join("icons");
        let mut paths = HashMap::new();
        for (name, file) in FILES {
            let path = dir.join(file);
            if path.is_file() {
                paths.insert(*name, path);
            }
        }
        Self { paths }
    }

    #[must_use]
    pub fn path(&self, name: &str) -> Option<&Path> {
        self.paths.get(name).map(PathBuf::as_path)
    }

    /// Paint one icon, tinted with `color` while keeping the SVG alpha mask.
    pub(super) fn paint(
        &self,
        painter: &Painter,
        ctx: &egui::Context,
        cache: &mut IconCache,
        spec: IconSpec<'_>,
        ui_font: &FontFamily,
    ) {
        if let Some(path) = self.path(spec.name)
            && let Some(texture) = Self::texture(ctx, cache, path, spec.name, spec.size, spec.color)
        {
            painter.image(
                texture.id(),
                spec.rect,
                Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
            return;
        }
        let label = spec
            .name
            .chars()
            .next()
            .map_or_else(String::new, |ch| ch.to_ascii_uppercase().to_string());
        painter.text(
            spec.rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::new(spec.size * 0.55, ui_font.clone()),
            spec.color,
        );
    }

    fn texture(
        ctx: &egui::Context,
        cache: &mut IconCache,
        path: &Path,
        name: &str,
        size: f32,
        color: Color32,
    ) -> Option<TextureHandle> {
        let pixels = (size * ctx.pixels_per_point() * 2.0).round().max(1.0) as u32;
        let key = (name.to_owned(), pixels, color.to_array());
        if !cache.contains_key(&key) {
            let mask = rasterized_alpha(path, pixels)?;
            let mut rgba = Vec::with_capacity(mask.len() * 4);
            let [red, green, blue, alpha] = color.to_srgba_unmultiplied();
            for coverage in mask {
                rgba.extend_from_slice(&[
                    red,
                    green,
                    blue,
                    u8::try_from(u32::from(coverage) * u32::from(alpha) / 255).unwrap_or(0),
                ]);
            }
            let image =
                ColorImage::from_rgba_unmultiplied([pixels as usize, pixels as usize], &rgba);
            let texture = ctx.load_texture(
                format!("zcap-icon-{name}-{pixels}-{color:?}"),
                image,
                TextureOptions::LINEAR,
            );
            cache.insert(key.clone(), texture);
        }
        cache.get(&key).cloned()
    }
}

/// Render an SVG to a square alpha mask, the representation the painter tints.
fn rasterized_alpha(path: &Path, pixels: u32) -> Option<Vec<u8>> {
    let data = std::fs::read(path).ok()?;
    let tree = resvg::usvg::Tree::from_data(&data, &resvg::usvg::Options::default()).ok()?;
    let source = tree.size();
    let side = source.width().max(source.height());
    if side <= 0.0 {
        return None;
    }
    let scale = f64::from(pixels) as f32 / side;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(pixels, pixels)?;
    let transform = resvg::tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Some(pixmap.pixels().iter().map(|pixel| pixel.alpha()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_deployed_icons() {
        let root = std::env::temp_dir().join(format!("zcap-icons-{}", std::process::id()));
        let icons = root.join("assets/icons");
        std::fs::create_dir_all(&icons).unwrap();
        std::fs::write(icons.join("light-rectangle-icon.svg"), b"<svg/>").unwrap();
        let found = Icons::discover(&root);
        assert!(found.path("rectangle").is_some());
        assert!(found.path("text").is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn svg_becomes_a_square_alpha_mask() {
        let root = std::env::temp_dir().join(format!("zcap-mask-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("icon.svg");
        std::fs::write(
            &path,
            br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#000"/></svg>"##,
        )
        .unwrap();
        let mask = rasterized_alpha(&path, 8).unwrap();
        assert_eq!(mask.len(), 64);
        assert!(mask.contains(&255));
        let _ = std::fs::remove_dir_all(root);
    }
}
