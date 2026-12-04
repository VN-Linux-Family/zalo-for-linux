//! Runtime icon lookup for the helper's deployed asset folder.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use gpui::prelude::*;
use gpui::{AnyElement, Hsla, IntoElement, SharedString, Styled, div, px, svg};

const FILES: &[(&str, &str)] = &[
    ("text", "light-text-icon.svg"),
    ("draw", "light-draw-icon.svg"),
    ("rectangle", "light-rectangle-icon.svg"),
    ("arrow", "light-arrow-icon.svg"),
    ("oval", "light-oval-icon.svg"),
    ("line", "light-line-icon.svg"),
    ("blur", "light-blur-icon.svg"),
    ("undo", "light-undo-icon.svg"),
    ("redo", "redo-icon.svg"),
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

#[derive(Clone, Default)]
pub struct Icons {
    paths: HashMap<&'static str, PathBuf>,
}

impl Icons {
    #[must_use]
    pub fn discover(exe_dir: &Path) -> Self {
        let mut roots: Vec<PathBuf> = crate::assets::roots(exe_dir)
            .into_iter()
            .map(|root| root.join("icons"))
            .collect();
        if let Some(dir) = crate::assets::env_dir("ZCAP_ICON_DIR") {
            roots.insert(0, dir);
        }
        let mut paths = HashMap::new();
        for (name, file) in FILES {
            if let Some(path) = roots
                .iter()
                .map(|root| root.join(file))
                .find(|p| p.is_file())
            {
                paths.insert(*name, path);
            }
        }
        Self { paths }
    }

    #[must_use]
    pub fn path(&self, name: &str) -> Option<&Path> {
        self.paths.get(name).map(PathBuf::as_path)
    }

    #[must_use]
    pub fn element(&self, name: &str, size: f32, color: Hsla) -> AnyElement {
        if let Some(path) = self.path(name) {
            return svg()
                .external_path(SharedString::from(path.to_string_lossy().into_owned()))
                .w(px(size))
                .h(px(size))
                .text_color(color)
                .into_any_element();
        }
        let label = name
            .chars()
            .next()
            .map_or_else(String::new, |ch| ch.to_ascii_uppercase().to_string());
        div()
            .w(px(size))
            .h(px(size))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(size * 0.55))
            .text_color(color)
            .child(label)
            .into_any_element()
    }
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
}
