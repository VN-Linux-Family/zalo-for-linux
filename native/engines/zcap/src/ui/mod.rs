//! Screenshot overlay UI: state, theme, icons, toolbar and shortcuts.
//!
//! The protocol/session code below stays independent of GPUI; everything that
//! touches a window lives in this module.

pub mod icons;
mod loupe;
pub mod overlay;
mod shortcuts;
mod strings;
pub mod theme;
mod toolbar;
mod tooltip;

use std::sync::{Arc, atomic::AtomicBool};

use ab_glyph::FontArc;
use gpui::{FocusHandle, RenderImage, SharedString};
use image::RgbaImage;
use smallvec::SmallVec;

use crate::{
    annotate::{PointF, Selection, Tool},
    clipboard::Clipboard,
    ocr::OcrClient,
    protocol::Writer,
};

pub use overlay::Config;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HostFlags {
    pub send2me: bool,
    pub accept: bool,
}

impl Default for HostFlags {
    fn default() -> Self {
        Self {
            send2me: true,
            accept: true,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OcrFlags {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub can_share: bool,
}

impl Default for OcrFlags {
    fn default() -> Self {
        Self {
            enabled: true,
            can_share: true,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CaptureOptions {
    pub locale: String,
    #[serde(flatten)]
    pub host: HostFlags,
    #[serde(flatten)]
    pub ocr: OcrFlags,
    #[serde(default)]
    pub vi_my_cloud: String,
    #[serde(default)]
    pub en_my_cloud: String,
}

fn default_true() -> bool {
    true
}

impl Default for CaptureOptions {
    fn default() -> Self {
        Self {
            locale: "vi".into(),
            host: HostFlags::default(),
            ocr: OcrFlags::default(),
            vi_my_cloud: String::new(),
            en_my_cloud: String::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectF {
    pub(crate) fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub(crate) fn contains(self, p: PointF) -> bool {
        self.w > 0.0
            && self.h > 0.0
            && p.x >= self.x
            && p.x <= self.x + self.w
            && p.y >= self.y
            && p.y <= self.y + self.h
    }

    pub(crate) fn right(self) -> f32 {
        self.x + self.w
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Chrome {
    pub toolbar: RectF,
    pub actions: RectF,
    pub menu: RectF,
    pub palette: RectF,
    pub ocr: RectF,
}

impl Chrome {
    pub(crate) fn contains(self, p: PointF) -> bool {
        self.toolbar.contains(p)
            || self.actions.contains(p)
            || self.menu.contains(p)
            || self.palette.contains(p)
            || self.ocr.contains(p)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Idle,
    Selecting,
    Selected,
    Moving,
    Resizing,
    Drawing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Handle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Accept,
    Copy,
    Save,
    Send2me,
    Forward,
    ForwardText,
    Cancel,
}

pub(crate) struct TextEdit {
    pub pos: PointF,
    pub text: String,
    pub font_size: f32,
    /// Byte range of the input method's uncommitted text, if composing.
    pub marked: Option<std::ops::Range<usize>>,
}

#[derive(Debug, Clone, Copy, Default)]
struct WindowState {
    removed: bool,
    x11_ready: bool,
}

pub struct Overlay {
    pub focus: FocusHandle,
    display: Arc<RenderImage>,
    image_w: u32,
    image_h: u32,
    blurred: Option<Arc<RenderImage>>,
    options: CaptureOptions,
    standalone: bool,
    writer: Writer,
    clipboard: Clipboard,
    busy: Arc<AtomicBool>,
    icons: icons::Icons,
    theme: theme::Theme,
    hint_index: usize,
    ui_font: SharedString,
    text_font: Option<Arc<FontArc>>,
    ocr: Option<OcrClient>,
    ocr_text: Option<String>,
    ocr_status: Option<String>,
    toast: Option<String>,

    win_w: f32,
    win_h: f32,
    scale_x: f32,
    scale_y: f32,
    zoom: f32,
    pan: PointF,
    pan_drag: Option<(PointF, PointF)>,
    mouse: PointF,
    sel: Option<Selection>,
    phase: Phase,
    handle: Option<Handle>,
    drag_origin: PointF,
    drag_sel: Selection,
    tool: Option<Tool>,
    shape: Tool,
    color_index: usize,
    stroke: f32,
    annotations: Vec<crate::annotate::Annotation>,
    draft: Option<crate::annotate::Annotation>,
    text_edit: Option<TextEdit>,
    undo: Vec<Vec<crate::annotate::Annotation>>,
    redo: Vec<Vec<crate::annotate::Annotation>>,
    chrome: Chrome,
    menu_open: bool,
    palette_open: bool,
    window_state: WindowState,
}

/// The action bar carries a Done (accept) button only when Zalo enables it:
/// captures started from the conversation pass `enableAccept`, main-window
/// captures do not. "Send to My Cloud" follows the host capability flag.
pub(crate) fn action_bar_actions(options: &CaptureOptions) -> Vec<Action> {
    let mut actions = vec![Action::Cancel, Action::Forward];
    if options.host.send2me {
        actions.push(Action::Send2me);
    }
    actions.push(Action::Save);
    actions.push(Action::Copy);
    if options.host.accept {
        actions.push(Action::Accept);
    }
    actions
}

#[must_use]
pub fn to_render_image(image: &RgbaImage) -> Arc<RenderImage> {
    to_render_image_owned(image.clone())
}

pub fn to_render_image_owned(mut image: RgbaImage) -> Arc<RenderImage> {
    for pixel in image.as_mut().as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Arc::new(RenderImage::new(SmallVec::from_elem(
        image::Frame::new(image),
        1,
    )))
}

pub(crate) fn annotation_rgba(color: gpui::Hsla) -> image::Rgba<u8> {
    let rgb = gpui::hsla_to_rgba(color);
    image::Rgba([
        (rgb.color.red * 255.0).round().clamp(0.0, 255.0) as u8,
        (rgb.color.green * 255.0).round().clamp(0.0, 255.0) as u8,
        (rgb.color.blue * 255.0).round().clamp(0.0, 255.0) as u8,
        (rgb.alpha * 255.0).round().clamp(0.0, 255.0) as u8,
    ])
}

pub(crate) fn hsla_from(color: image::Rgba<u8>) -> gpui::Hsla {
    let packed = (u32::from(color[0]) << 24)
        | (u32::from(color[1]) << 16)
        | (u32::from(color[2]) << 8)
        | u32::from(color[3]);
    gpui::rgb_to_hsla(gpui::rgba(packed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(accept: bool, send2me: bool) -> CaptureOptions {
        CaptureOptions {
            host: HostFlags { send2me, accept },
            ..CaptureOptions::default()
        }
    }

    #[test]
    fn done_is_only_offered_when_the_host_accepts_captures() {
        assert!(action_bar_actions(&options(true, true)).contains(&Action::Accept));
        assert!(!action_bar_actions(&options(false, true)).contains(&Action::Accept));
    }

    #[test]
    fn cloud_button_follows_the_host_flag() {
        assert!(action_bar_actions(&options(true, true)).contains(&Action::Send2me));
        assert!(!action_bar_actions(&options(true, false)).contains(&Action::Send2me));
    }
}
