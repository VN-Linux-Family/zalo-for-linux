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
        let mut candidates = Vec::with_capacity(8);
        if let Some(path) = explicit {
            candidates.push(path.to_path_buf());
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.join("assets"));
                candidates.extend(nearby_asset_dirs(dir));
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd.join("app/native/zcall/assets"));
            candidates.push(cwd.join("assets"));
            candidates.extend(nearby_asset_dirs(&cwd));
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

fn nearby_asset_dirs(start: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    start.ancestors().take(8).flat_map(|ancestor| {
        [
            ancestor.join("app/native/zcall/assets"),
            ancestor.join("native/engines/zcall/assets"),
        ]
    })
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
        crate::ui::paint::Icon::MenuMic,
        "icon2/resources/offical-v2/voice.png",
    ),
    (
        crate::ui::paint::Icon::MenuCamera,
        "icon2/resources/offical-v2/video.png",
    ),
    (
        crate::ui::paint::Icon::MenuSpeaker,
        "icon2/resources/offical-v2/speak.png",
    ),
    (
        crate::ui::paint::Icon::Caret,
        "icon/resources/svg/dropup.svg",
    ),
    (
        crate::ui::paint::Icon::CaretDisabled,
        "icon/resources/svg/dropupdisable.svg",
    ),
    (
        crate::ui::paint::Icon::Settings,
        "icon/resources/svg/setting.svg",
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
        crate::ui::paint::Icon::Fullscreen,
        "icon/resources/offical/icn-call-expandwindow@3x.png",
    ),
    (
        crate::ui::paint::Icon::FullscreenOff,
        "icon/resources/offical/icn-call-minimizewindow@3x.png",
    ),
    (
        crate::ui::paint::Icon::Close,
        "icon/resources/offical/close_white.png",
    ),
    (
        crate::ui::paint::Icon::Check,
        "icon/resources/offical/icn_callsetting_check.png",
    ),
    (
        crate::ui::paint::Icon::Speaker,
        "icon2/resources/offical-v2/speaker.png",
    ),
    (
        crate::ui::paint::Icon::SpeakerOff,
        "icon2/resources/offical-v2/speaker_off.png",
    ),
    (crate::ui::paint::Icon::More, "icon/resources/svg/more.svg"),
    (
        crate::ui::paint::Icon::Plus,
        "icon/resources/offical/icn-call-add@3x.png",
    ),
    (
        crate::ui::paint::Icon::Window,
        "icon/resources/svg/sharescreen.svg",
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
            Icon::MenuMic,
            Icon::MenuSpeaker,
            Icon::MenuCamera,
            Icon::Check,
        ]
    }

    #[must_use]
    pub fn all() -> &'static [crate::ui::paint::Icon] {
        use crate::ui::paint::Icon;
        &[
            Icon::End,
            Icon::AcceptAudio,
            Icon::AcceptVideo,
            Icon::Camera,
            Icon::CameraOff,
            Icon::CameraDisabled,
            Icon::Mic,
            Icon::MicOff,
            Icon::MicDisabled,
            Icon::MicMuted,
            Icon::MenuMic,
            Icon::MenuCamera,
            Icon::MenuSpeaker,
            Icon::Caret,
            Icon::CaretDisabled,
            Icon::Settings,
            Icon::Share,
            Icon::ShareOff,
            Icon::Grid,
            Icon::Conference,
            Icon::Pin,
            Icon::Unpin,
            Icon::Fullscreen,
            Icon::FullscreenOff,
            Icon::Close,
            Icon::Check,
            Icon::Speaker,
            Icon::SpeakerOff,
            Icon::More,
            Icon::Plus,
            Icon::Window,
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
    // tiny-skia keeps straight colour in fully transparent pixels. epaint
    // blends premultiplied alpha, so zero those RGB values (and clamp the
    // anti-aliased edges) or transparent shapes paint as opaque white.
    for pixel in pixmap.data_mut().as_chunks_mut::<4>().0 {
        let alpha = pixel[3];
        if alpha == 0 {
            pixel[0] = 0;
            pixel[1] = 0;
            pixel[2] = 0;
        } else {
            pixel[0] = pixel[0].min(alpha);
            pixel[1] = pixel[1].min(alpha);
            pixel[2] = pixel[2].min(alpha);
        }
    }
    Ok(egui::ColorImage::from_rgba_premultiplied(
        [pixel_width as usize, pixel_height as usize],
        pixmap.data(),
    ))
}

#[cfg(test)]
mod icon_registry_tests {
    use super::*;

    #[test]
    fn every_icon_has_a_registered_file() {
        for icon in IconTextures::all() {
            assert!(
                ICON_FILES.iter().any(|(known, _)| known == icon),
                "{icon:?} has no file in the icon registry"
            );
        }
    }

    #[test]
    fn registry_uses_the_javascript_asset_paths() {
        let expected = [
            "icon2/resources/offical-v2/endcall.png",
            "icon2/resources/offical-v2/accept_audiocall.png",
            "icon2/resources/offical-v2/accept_videocall.png",
            "icon2/resources/offical-v2/camera1.png",
            "icon2/resources/offical-v2/camera_off1.png",
            "icon2/resources/offical-v2/camera_disabled1.png",
            "icon2/resources/offical-v2/mic1.png",
            "icon2/resources/offical-v2/mic_off1.png",
            "icon2/resources/offical-v2/mic_disabled1.png",
            "icon/resources/svg/micoff.svg",
            "icon2/resources/offical-v2/voice.png",
            "icon2/resources/offical-v2/video.png",
            "icon2/resources/offical-v2/speak.png",
            "icon/resources/svg/dropup.svg",
            "icon/resources/svg/dropupdisable.svg",
            "icon/resources/svg/setting.svg",
            "icon/resources/svg/sharescreen.svg",
            "icon/resources/svg/sharescreenoff.svg",
            "icon/resources/svg/grid.svg",
            "icon/resources/svg/conference.svg",
            "icon/resources/svg/pin.svg",
            "icon/resources/svg/unpin.svg",
            "icon/resources/offical/icn-call-expandwindow@3x.png",
            "icon/resources/offical/icn-call-minimizewindow@3x.png",
            "icon/resources/offical/close_white.png",
            "icon/resources/offical/icn_callsetting_check.png",
        ];
        for path in expected {
            assert!(
                ICON_FILES.iter().any(|(_, known)| *known == path),
                "legacy JavaScript icon {path} is missing from the Rust registry"
            );
        }
    }

    #[test]
    fn registered_files_exist_in_the_source_assets() {
        let Some(assets) = Assets::locate(None) else {
            return;
        };
        for (icon, path) in ICON_FILES {
            assert!(
                assets.dir.join(*path).is_file(),
                "{icon:?} points at missing asset {path}"
            );
        }
    }
}

#[cfg(test)]
#[path = "../tests/ui/assets.rs"]
mod tests;
