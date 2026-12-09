//! Asset discovery next to the executable and font loading.
//!
//! `eframe`/`egui` default fonts are disabled in `Cargo.toml`; every glyph comes
//! from `assets/fonts/ZaloSegoeUI-*.ttf`. Only Regular and Semibold are opened:
//! the UI never uses the 700 face.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily};

use crate::ui::theme;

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
    textures: std::collections::BTreeMap<crate::ui::paint::Icon, egui::TextureHandle>,
}

/// Icons from the old macOS window chrome. They are never loaded: the desktop
/// environment owns the title bar and its close/minimize/maximize buttons.
const LEGACY_WINDOW_CHROME_ASSETS: &[&str] = &[
    "icon/resources/offical/icn-call-expandwindow@3x.png",
    "icon/resources/offical/icn-call-minimizewindow@3x.png",
    "icon/resources/offical/close_white.png",
];

const ICON_FILES: &[(crate::ui::paint::Icon, &str)] = &[
    (
        crate::ui::paint::Icon::End,
        "icon2/resources/offical-v2/endcall.png",
    ),
    (
        crate::ui::paint::Icon::AcceptAudio,
        "icon2/resources/offical-v2/accept_audiocall.png",
    ),
    (
        crate::ui::paint::Icon::AcceptVideo,
        "icon2/resources/offical-v2/accept_videocall.png",
    ),
    (
        crate::ui::paint::Icon::Camera,
        "icon2/resources/offical-v2/camera1.png",
    ),
    (
        crate::ui::paint::Icon::CameraOff,
        "icon2/resources/offical-v2/camera_off1.png",
    ),
    (
        crate::ui::paint::Icon::CameraDisabled,
        "icon2/resources/offical-v2/camera_disabled1.png",
    ),
    (
        crate::ui::paint::Icon::Mic,
        "icon2/resources/offical-v2/mic1.png",
    ),
    (
        crate::ui::paint::Icon::MicOff,
        "icon2/resources/offical-v2/mic_off1.png",
    ),
    (
        crate::ui::paint::Icon::MicDisabled,
        "icon2/resources/offical-v2/mic_disabled1.png",
    ),
    (
        crate::ui::paint::Icon::MicMuted,
        "icon/resources/svg/micoff.svg",
    ),
    (
        crate::ui::paint::Icon::Speaker,
        "icon2/resources/offical-v2/speak.png",
    ),
    (
        crate::ui::paint::Icon::SpeakerOff,
        "icon2/resources/offical-v2/speaker_off.png",
    ),
    (
        crate::ui::paint::Icon::Caret,
        "icon/resources/svg/dropup.svg",
    ),
    (crate::ui::paint::Icon::More, "icon/resources/svg/more.svg"),
    (
        crate::ui::paint::Icon::Settings,
        "icon2/resources/offical-v2/setting.png",
    ),
    (
        crate::ui::paint::Icon::Share,
        "icon/resources/svg/sharescreen.svg",
    ),
    (
        crate::ui::paint::Icon::ShareOff,
        "icon/resources/svg/sharescreenoff.svg",
    ),
    (crate::ui::paint::Icon::Grid, "icon/resources/svg/grid.svg"),
    (
        crate::ui::paint::Icon::Conference,
        "icon/resources/svg/conference.svg",
    ),
    (crate::ui::paint::Icon::Pin, "icon/resources/svg/pin.svg"),
    (
        crate::ui::paint::Icon::Unpin,
        "icon/resources/svg/unpin.svg",
    ),
    (
        crate::ui::paint::Icon::Close,
        "icon2/resources/offical-v2/close.png",
    ),
    (
        crate::ui::paint::Icon::Check,
        "icon/resources/offical/icn_callsetting_check.png",
    ),
    (
        crate::ui::paint::Icon::Plus,
        "icon/resources/offical/icn-call-add@3x.png",
    ),
    (
        crate::ui::paint::Icon::Window,
        "icon/resources/svg/sharescreen.svg",
    ),
    (
        crate::ui::paint::Icon::Minimize,
        "icon/resources/svg/collapse.svg",
    ),
    (
        crate::ui::paint::Icon::Expand,
        "icon/resources/offical/icn-call-cameraview-expand@3x.png",
    ),
];

impl IconTextures {
    #[must_use]
    pub fn incoming() -> &'static [crate::ui::paint::Icon] {
        use crate::ui::paint::Icon;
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
    pub fn all() -> &'static [crate::ui::paint::Icon] {
        &[
            crate::ui::paint::Icon::End,
            crate::ui::paint::Icon::AcceptAudio,
            crate::ui::paint::Icon::AcceptVideo,
            crate::ui::paint::Icon::Camera,
            crate::ui::paint::Icon::CameraOff,
            crate::ui::paint::Icon::CameraDisabled,
            crate::ui::paint::Icon::Mic,
            crate::ui::paint::Icon::MicOff,
            crate::ui::paint::Icon::MicDisabled,
            crate::ui::paint::Icon::MicMuted,
            crate::ui::paint::Icon::Speaker,
            crate::ui::paint::Icon::SpeakerOff,
            crate::ui::paint::Icon::Caret,
            crate::ui::paint::Icon::More,
            crate::ui::paint::Icon::Settings,
            crate::ui::paint::Icon::Share,
            crate::ui::paint::Icon::ShareOff,
            crate::ui::paint::Icon::Grid,
            crate::ui::paint::Icon::Conference,
            crate::ui::paint::Icon::Pin,
            crate::ui::paint::Icon::Unpin,
            crate::ui::paint::Icon::Close,
            crate::ui::paint::Icon::Check,
            crate::ui::paint::Icon::Plus,
            crate::ui::paint::Icon::Window,
            crate::ui::paint::Icon::Minimize,
            crate::ui::paint::Icon::Expand,
        ]
    }

    /// Loads only the controls the current window will show.
    pub fn load(
        &mut self,
        assets: &Assets,
        ctx: &egui::Context,
        wanted: &[crate::ui::paint::Icon],
    ) -> Result<(), String> {
        for icon in wanted {
            if self.textures.contains_key(icon) {
                continue;
            }
            let Some((_, relative)) = ICON_FILES.iter().find(|(known, _)| known == icon) else {
                continue;
            };
            if LEGACY_WINDOW_CHROME_ASSETS.contains(relative) {
                return Err(format!(
                    "window chrome is drawn by the desktop environment: {relative}"
                ));
            }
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
        icon: crate::ui::paint::Icon,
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
    let source = crate::ui::theme::f32_of(width) / crate::ui::theme::f32_of(height);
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
mod chrome_policy_tests {
    use super::*;

    #[test]
    fn never_loads_legacy_window_chrome_assets() {
        for forbidden in LEGACY_WINDOW_CHROME_ASSETS {
            assert!(
                !ICON_FILES.iter().any(|(_, path)| *path == *forbidden),
                "{forbidden} must be provided by the desktop environment"
            );
        }
    }
}

#[cfg(test)]
#[path = "../tests/ui/assets.rs"]
mod tests;
