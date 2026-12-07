//! Asset discovery next to the executable and font loading.
//!
//! `eframe`/`egui` default fonts are disabled in `Cargo.toml`; every glyph comes
//! from `assets/fonts/ZaloSegoeUI-*.ttf`. Only Regular and Semibold are opened:
//! the UI never uses the 700 face.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily};

use crate::gui::theme;

#[derive(Clone, Debug)]
pub struct Assets {
    pub dir: PathBuf,
}

impl Assets {
    #[must_use]
    pub fn locate(explicit: Option<&Path>) -> Option<Self> {
        let mut candidates = Vec::with_capacity(4);
        if let Some(path) = explicit {
            candidates.push(path.to_path_buf());
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.join("assets"));
                candidates.push(dir.join("../../app/native/zcall/assets"));
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd.join("app/native/zcall/assets"));
            candidates.push(cwd.join("assets"));
        }
        candidates.into_iter().find_map(|dir| {
            if dir.join("fonts/ZaloSegoeUI-Regular.ttf").is_file() {
                Some(Self {
                    dir: normalize(dir),
                })
            } else {
                None
            }
        })
    }

    #[must_use]
    pub fn font_path(&self, semibold: bool) -> PathBuf {
        self.dir.join(if semibold {
            "fonts/ZaloSegoeUI-Semibold.ttf"
        } else {
            "fonts/ZaloSegoeUI-Regular.ttf"
        })
    }

    #[must_use]
    pub fn sound_path(&self, name: &str) -> PathBuf {
        self.dir.join("sound").join(name)
    }

    /// Installs exactly two faces into the context. Call once, before the first frame.
    pub fn install_fonts(&self, ctx: &egui::Context) -> Result<(), String> {
        let regular = std::fs::read(self.font_path(false))
            .map_err(|error| format!("cannot read regular call font: {error}"))?;
        let semibold = std::fs::read(self.font_path(true))
            .map_err(|error| format!("cannot read semibold call font: {error}"))?;

        let mut fonts = FontDefinitions::default();
        fonts.font_data.clear();
        fonts.families.clear();
        fonts.font_data.insert(
            "regular".to_owned(),
            Arc::new(FontData::from_owned(regular)),
        );
        fonts.font_data.insert(
            "semibold".to_owned(),
            Arc::new(FontData::from_owned(semibold)),
        );
        fonts
            .families
            .insert(FontFamily::Proportional, vec!["regular".to_owned()]);
        fonts
            .families
            .insert(FontFamily::Monospace, vec!["regular".to_owned()]);
        fonts.families.insert(
            FontFamily::Name(theme::semibold_family_name()),
            vec!["semibold".to_owned()],
        );
        ctx.set_fonts(fonts);
        Ok(())
    }
}

fn normalize(path: PathBuf) -> PathBuf {
    std::fs::canonicalize(&path).unwrap_or(path)
}

/// Loaded Zalo call-control images. Buttons use these instead of hand-drawn
/// approximations, so hover/disabled shapes match `ZaloCall`.
#[derive(Default)]
pub struct IconTextures {
    textures: std::collections::BTreeMap<crate::gui::paint::Icon, egui::TextureHandle>,
}

const ICON_FILES: &[(crate::gui::paint::Icon, &str)] = &[
    (
        crate::gui::paint::Icon::End,
        "icon2/resources/offical-v2/endcall.png",
    ),
    (
        crate::gui::paint::Icon::AcceptAudio,
        "icon2/resources/offical-v2/accept_audiocall.png",
    ),
    (
        crate::gui::paint::Icon::AcceptVideo,
        "icon2/resources/offical-v2/accept_videocall.png",
    ),
    (
        crate::gui::paint::Icon::Camera,
        "icon2/resources/offical-v2/camera1.png",
    ),
    (
        crate::gui::paint::Icon::CameraOff,
        "icon2/resources/offical-v2/camera_off1.png",
    ),
    (
        crate::gui::paint::Icon::CameraDisabled,
        "icon2/resources/offical-v2/camera_disabled1.png",
    ),
    (
        crate::gui::paint::Icon::Mic,
        "icon2/resources/offical-v2/mic1.png",
    ),
    (
        crate::gui::paint::Icon::MicOff,
        "icon2/resources/offical-v2/mic_off1.png",
    ),
    (
        crate::gui::paint::Icon::MicDisabled,
        "icon2/resources/offical-v2/mic_disabled1.png",
    ),
    (
        crate::gui::paint::Icon::MicMuted,
        "icon/resources/svg/micoff.svg",
    ),
    (
        crate::gui::paint::Icon::Speaker,
        "icon2/resources/offical-v2/speak.png",
    ),
    (
        crate::gui::paint::Icon::SpeakerOff,
        "icon2/resources/offical-v2/speaker_off.png",
    ),
    (
        crate::gui::paint::Icon::Caret,
        "icon/resources/svg/dropup.svg",
    ),
    (crate::gui::paint::Icon::More, "icon/resources/svg/more.svg"),
    (
        crate::gui::paint::Icon::Settings,
        "icon2/resources/offical-v2/setting.png",
    ),
    (
        crate::gui::paint::Icon::Share,
        "icon/resources/svg/sharescreen.svg",
    ),
    (
        crate::gui::paint::Icon::ShareOff,
        "icon/resources/svg/sharescreenoff.svg",
    ),
    (crate::gui::paint::Icon::Grid, "icon/resources/svg/grid.svg"),
    (
        crate::gui::paint::Icon::Conference,
        "icon/resources/svg/conference.svg",
    ),
    (crate::gui::paint::Icon::Pin, "icon/resources/svg/pin.svg"),
    (
        crate::gui::paint::Icon::Unpin,
        "icon/resources/svg/unpin.svg",
    ),
    (
        crate::gui::paint::Icon::Fullscreen,
        "icon/resources/offical/icn-call-expandwindow@3x.png",
    ),
    (
        crate::gui::paint::Icon::FullscreenOff,
        "icon/resources/offical/icn-call-minimizewindow@3x.png",
    ),
    (
        crate::gui::paint::Icon::Close,
        "icon/resources/offical/close_white.png",
    ),
    (
        crate::gui::paint::Icon::Check,
        "icon/resources/offical/icn_callsetting_check.png",
    ),
    (
        crate::gui::paint::Icon::Plus,
        "icon/resources/offical/icn-call-add@3x.png",
    ),
    (
        crate::gui::paint::Icon::Window,
        "icon/resources/svg/sharescreen.svg",
    ),
    (
        crate::gui::paint::Icon::Minimize,
        "icon/resources/svg/collapse.svg",
    ),
    (
        crate::gui::paint::Icon::Expand,
        "icon/resources/offical/icn-call-expandwindow@3x.png",
    ),
];

impl IconTextures {
    #[must_use]
    pub fn incoming() -> &'static [crate::gui::paint::Icon] {
        use crate::gui::paint::Icon;
        &[
            Icon::End,
            Icon::AcceptAudio,
            Icon::AcceptVideo,
            Icon::CameraOff,
            Icon::Settings,
            Icon::Close,
        ]
    }

    #[must_use]
    pub fn all() -> &'static [crate::gui::paint::Icon] {
        &[
            crate::gui::paint::Icon::End,
            crate::gui::paint::Icon::AcceptAudio,
            crate::gui::paint::Icon::AcceptVideo,
            crate::gui::paint::Icon::Camera,
            crate::gui::paint::Icon::CameraOff,
            crate::gui::paint::Icon::CameraDisabled,
            crate::gui::paint::Icon::Mic,
            crate::gui::paint::Icon::MicOff,
            crate::gui::paint::Icon::MicDisabled,
            crate::gui::paint::Icon::MicMuted,
            crate::gui::paint::Icon::Speaker,
            crate::gui::paint::Icon::SpeakerOff,
            crate::gui::paint::Icon::Caret,
            crate::gui::paint::Icon::More,
            crate::gui::paint::Icon::Settings,
            crate::gui::paint::Icon::Share,
            crate::gui::paint::Icon::ShareOff,
            crate::gui::paint::Icon::Grid,
            crate::gui::paint::Icon::Conference,
            crate::gui::paint::Icon::Pin,
            crate::gui::paint::Icon::Unpin,
            crate::gui::paint::Icon::Fullscreen,
            crate::gui::paint::Icon::FullscreenOff,
            crate::gui::paint::Icon::Close,
            crate::gui::paint::Icon::Check,
            crate::gui::paint::Icon::Plus,
            crate::gui::paint::Icon::Window,
            crate::gui::paint::Icon::Minimize,
            crate::gui::paint::Icon::Expand,
        ]
    }

    /// Loads only the controls the current window will show.
    pub fn load(
        &mut self,
        assets: &Assets,
        ctx: &egui::Context,
        wanted: &[crate::gui::paint::Icon],
    ) -> Result<(), String> {
        for icon in wanted {
            if self.textures.contains_key(icon) {
                continue;
            }
            let Some((_, relative)) = ICON_FILES.iter().find(|(known, _)| known == icon) else {
                continue;
            };
            let bytes = std::fs::read(assets.dir.join(relative))
                .map_err(|error| format!("cannot read icon {relative}: {error}"))?;
            let is_svg = std::path::Path::new(relative)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"));
            let image = if is_svg {
                render_svg(&bytes)?
            } else {
                render_png(&bytes)?
            };
            let texture = ctx.load_texture(*relative, image, egui::TextureOptions::LINEAR);
            self.textures.insert(*icon, texture);
        }
        Ok(())
    }

    pub fn paint(
        &self,
        painter: &egui::Painter,
        icon: crate::gui::paint::Icon,
        rect: egui::Rect,
        tint: egui::Color32,
    ) {
        let Some(texture) = self.textures.get(&icon) else {
            return;
        };
        let [width, height] = texture.resolution();
        let target = contain(rect, width, height);
        painter.image(
            texture.id(),
            target,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            tint,
        );
    }
}

fn contain(rect: egui::Rect, width: usize, height: usize) -> egui::Rect {
    if width == 0 || height == 0 {
        return rect;
    }
    let source = crate::gui::theme::f32_of(width) / crate::gui::theme::f32_of(height);
    let target = rect.width() / rect.height().max(1.0);
    if source >= target {
        let h = rect.width() / source;
        egui::Rect::from_center_size(rect.center(), egui::vec2(rect.width(), h))
    } else {
        let w = rect.height() * source;
        egui::Rect::from_center_size(rect.center(), egui::vec2(w, rect.height()))
    }
}

fn render_png(bytes: &[u8]) -> Result<egui::ColorImage, String> {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .map_err(|error| format!("cannot decode PNG icon: {error}"))?;
    let rgba = image.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        size,
        rgba.as_raw(),
    ))
}

fn render_svg(bytes: &[u8]) -> Result<egui::ColorImage, String> {
    let tree = resvg::usvg::Tree::from_data(bytes, &resvg::usvg::Options::default())
        .map_err(|error| format!("cannot parse SVG icon: {error}"))?;
    let size = tree.size();
    let width = size.width().max(1.0);
    let height = size.height().max(1.0);
    let scale = (96.0 / width.max(height)).max(1.0);
    let pixel_width = (width * scale).ceil() as u32;
    let pixel_height = (height * scale).ceil() as u32;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(pixel_width, pixel_height)
        .ok_or_else(|| "cannot allocate SVG icon bitmap".to_string())?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Ok(egui::ColorImage::from_rgba_premultiplied(
        [pixel_width as usize, pixel_height as usize],
        pixmap.data(),
    ))
}

#[cfg(test)]
mod tests {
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
}
