//! Overlay state, editing and rendering.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use ab_glyph::FontArc;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, BorderStyle, Bounds, Context, Corners, CursorStyle, Element,
    ElementInputHandler, Entity, EntityInputHandler, Hsla, KeyDownEvent, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels, Point, Render, ScrollDelta,
    ScrollWheelEvent, SharedString, Style, UTF16Selection, Window, canvas, div, hsla, point, px,
    quad, size,
};
use image::RgbaImage;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde_json::json;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::wrapper::ConnectionExt as _;

use super::{
    Action, CaptureOptions, Chrome, Handle, Overlay, Phase, RectF, TextEdit, WindowState,
    hsla_from, icons::Icons, loupe, shortcuts, strings, theme, to_render_image,
    to_render_image_owned,
};
use crate::{
    annotate::{Annotation, PointF, Selection, Tool},
    clipboard::Clipboard,
    log,
    ocr::OcrClient,
    protocol::Writer,
    save,
    ui::annotation_rgba,
};

pub struct Config {
    pub base: RgbaImage,
    pub options: CaptureOptions,
    pub standalone: bool,
    pub writer: Writer,
    pub clipboard: Clipboard,
    pub busy: Arc<AtomicBool>,
    pub icons: Icons,
    pub ui_font: SharedString,
    pub text_font: Option<Arc<FontArc>>,
    pub ocr: Option<OcrClient>,
    pub theme: theme::Theme,
}

impl Overlay {
    pub fn new(cx: &mut Context<Self>, config: Config) -> Self {
        let image_w = config.base.width();
        let image_h = config.base.height();
        let display = to_render_image_owned(config.base);
        Self {
            focus: cx.focus_handle(),
            display,
            image_w,
            image_h,
            blurred: None,
            options: config.options,
            standalone: config.standalone,
            writer: config.writer,
            clipboard: config.clipboard,
            busy: config.busy,
            icons: config.icons,
            theme: config.theme,
            hint_index: strings::random_hint_index(),
            ui_font: config.ui_font,
            text_font: config.text_font,
            ocr: config.ocr,
            ocr_text: None,
            ocr_status: None,
            toast: None,
            win_w: 1.0,
            win_h: 1.0,
            scale_x: 1.0,
            scale_y: 1.0,
            zoom: 1.0,
            pan: PointF::new(0.0, 0.0),
            pan_drag: None,
            mouse: PointF::new(-1.0, -1.0),
            sel: None,
            phase: Phase::Idle,
            handle: None,
            drag_origin: PointF::new(0.0, 0.0),
            drag_sel: Selection {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            },
            tool: None,
            shape: Tool::Rect,
            color_index: 0,
            stroke: 4.0,
            annotations: Vec::new(),
            draft: None,
            text_edit: None,
            undo: Vec::new(),
            redo: Vec::new(),
            chrome: Chrome::default(),
            menu_open: false,
            palette_open: false,
            window_state: WindowState::default(),
        }
    }

    /// On X11, make the overlay a managed fullscreen window: the WM then owns
    /// focus (needed for XIM/fcitx5) and fullscreen state covers panels. The
    /// WM is allowed to drop fullscreen at any time, so a guard puts it back
    /// and the size hints stop the window from shrinking in the meantime.
    fn configure_x11(&mut self, window: &Window) {
        use x11rb::protocol::xproto;

        if self.window_state.x11_ready || crate::capture::is_wayland() {
            return;
        }
        self.window_state.x11_ready = true;
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let xid = match handle.as_raw() {
            RawWindowHandle::Xlib(handle) => handle.window as u32,
            RawWindowHandle::Xcb(handle) => handle.window.get(),
            _ => return,
        };
        let Ok((connection, screen)) = x11rb::connect(None) else {
            return;
        };
        let root = connection.setup().roots[screen].root;
        let Some(atoms) = X11Ewmh::query(&connection) else {
            return;
        };
        let Some(root_geometry) = connection
            .get_geometry(root)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
        else {
            return;
        };
        let root_width = u32::from(root_geometry.width);
        let root_height = u32::from(root_geometry.height);
        if let Some((property, property_type)) = atoms.size_hints {
            set_x11_size_hints(
                &connection,
                xid,
                property,
                property_type,
                root_width,
                root_height,
            );
        }
        // The overlay spans the whole X11 desktop, so tell the WM which
        // Xinerama monitors define its four edges before going fullscreen.
        request_fullscreen_monitors(&connection, root, xid);
        let _ = connection.change_property32(
            xproto::PropMode::REPLACE,
            xid,
            atoms.state,
            xproto::AtomEnum::ATOM,
            &[atoms.above, atoms.skip_taskbar, atoms.skip_pager],
        );
        // The property above only covers the initial map; EWMH state changes
        // after that go through ClientMessage. The guard adds fullscreen once
        // the window is viewable, so the WM cannot keep its tiled geometry.
        send_x11_state(&connection, root, xid, atoms.state, 1, atoms.above);
        send_x11_state(&connection, root, xid, atoms.state, 1, atoms.skip_taskbar);
        send_x11_state(&connection, root, xid, atoms.state, 1, atoms.skip_pager);
        let _ = connection.flush();
        spawn_x11_fullscreen_guard(connection, root, xid, atoms, root_width, root_height);
    }

    fn update_scale(&mut self, window: &Window) {
        let bounds = window.bounds();
        self.win_w = f32::from(bounds.size.width).max(1.0);
        self.win_h = f32::from(bounds.size.height).max(1.0);
        self.scale_x = f64::from(self.image_w) as f32 / self.win_w;
        self.scale_y = f64::from(self.image_h) as f32 / self.win_h;
    }

    fn to_image(&self, screen: PointF) -> PointF {
        PointF::new(
            (screen.x - self.pan.x) / self.zoom,
            (screen.y - self.pan.y) / self.zoom,
        )
    }

    fn to_screen(&self, image: PointF) -> PointF {
        PointF::new(
            image.x * self.zoom + self.pan.x,
            image.y * self.zoom + self.pan.y,
        )
    }

    fn image_extent(&self) -> PointF {
        PointF::new(self.win_w / self.zoom, self.win_h / self.zoom)
    }

    fn clamp_pan(&mut self) {
        let min_x = self.win_w * (1.0 - self.zoom);
        let min_y = self.win_h * (1.0 - self.zoom);
        self.pan.x = self.pan.x.clamp(min_x.min(0.0), 0.0);
        self.pan.y = self.pan.y.clamp(min_y.min(0.0), 0.0);
    }

    fn zoom_by(&mut self, factor: f32, anchor: PointF) {
        let image_anchor = self.to_image(anchor);
        let next = (self.zoom * factor).clamp(1.0, 8.0);
        if (next - self.zoom).abs() < f32::EPSILON {
            return;
        }
        self.zoom = next;
        self.pan = PointF::new(
            anchor.x - image_anchor.x * next,
            anchor.y - image_anchor.y * next,
        );
        self.clamp_pan();
    }

    fn on_scroll(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let dy = match event.delta {
            ScrollDelta::Pixels(delta) => f32::from(delta.y),
            ScrollDelta::Lines(delta) => delta.y * 24.0,
        };
        if dy.abs() < 0.01 {
            return;
        }
        let screen = PointF::new(f32::from(event.position.x), f32::from(event.position.y));
        self.zoom_by((dy * 0.0015).exp(), screen);
        cx.notify();
    }

    fn cursor_style(&self) -> CursorStyle {
        if self.pan_drag.is_some() {
            return CursorStyle::ClosedHand;
        }
        let screen = self.to_screen(self.mouse);
        if self.chrome.contains(screen) {
            return CursorStyle::PointingHand;
        }
        let image = self.to_image(screen);
        if self.text_edit.is_some() || self.tool == Some(Tool::Text) {
            return CursorStyle::IBeam;
        }
        if let Some(handle) = self.hit_handle(image) {
            return match handle {
                Handle::Top | Handle::Bottom => CursorStyle::ResizeUpDown,
                Handle::Left | Handle::Right => CursorStyle::ResizeLeftRight,
                Handle::TopLeft | Handle::BottomRight => CursorStyle::ResizeUpLeftDownRight,
                Handle::TopRight | Handle::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
            };
        }
        if let Some(selection) = self.sel
            && selection.normalized().contains(image)
        {
            return if self.tool.is_some() {
                CursorStyle::Crosshair
            } else {
                CursorStyle::OpenHand
            };
        }
        CursorStyle::Crosshair
    }

    pub(super) fn selection(&self) -> Option<Selection> {
        self.sel
            .map(Selection::normalized)
            .filter(|s| s.w > 1.0 && s.h > 1.0)
    }

    fn pen_color(&self) -> Hsla {
        theme::PALETTE[self.color_index.min(theme::PALETTE.len() - 1)]
    }

    fn text_size(&self) -> f32 {
        if self.stroke <= 2.0 {
            14.0
        } else if self.stroke <= 4.0 {
            20.0
        } else {
            28.0
        }
    }

    fn push_undo(&mut self) {
        self.undo.push(self.annotations.clone());
        self.redo.clear();
    }

    fn add_annotation(&mut self, annotation: Annotation) {
        self.push_undo();
        self.annotations.push(annotation);
    }

    pub(super) fn undo(&mut self) {
        if let Some(previous) = self.undo.pop() {
            self.redo
                .push(std::mem::replace(&mut self.annotations, previous));
        }
    }

    fn redo(&mut self) {
        if let Some(next) = self.redo.pop() {
            self.undo
                .push(std::mem::replace(&mut self.annotations, next));
        }
    }

    fn set_tool(&mut self, tool: Option<Tool>) {
        self.tool = tool;
        self.draft = None;
        self.text_edit = None;
        self.menu_open = false;
        self.palette_open = false;
    }

    pub(super) fn toggle_tool(&mut self, tool: Tool) {
        if tool == Tool::Mosaic {
            self.ensure_blurred();
        }
        if matches!(tool, Tool::Rect | Tool::Ellipse | Tool::Arrow | Tool::Line) {
            self.shape = tool;
        }
        let next = if self.tool == Some(tool) {
            None
        } else {
            Some(tool)
        };
        self.set_tool(next);
    }

    fn ensure_blurred(&mut self) {
        if self.blurred.is_some() {
            return;
        }
        let block = (8.0 * self.scale_x.max(self.scale_y))
            .round()
            .clamp(4.0, 32.0) as u32;
        if let Some(base) = self.rgba_image() {
            let image = crate::annotate::mosaic(&base, block);
            self.blurred = Some(to_render_image(&image));
        }
    }

    /// One RGBA copy of the captured image, only when editing pixels needs it.
    pub(super) fn rgba_image(&self) -> Option<RgbaImage> {
        let mut bytes = self.display.as_bytes(0)?.to_vec();
        for pixel in bytes.as_mut_slice().as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        RgbaImage::from_raw(self.image_w, self.image_h, bytes)
    }

    fn annotations_for_export(&self) -> Vec<Annotation> {
        let mut annotations = self.annotations.clone();
        if let Some(draft) = self.draft.clone() {
            annotations.push(draft);
        }
        annotations
    }

    fn render_selection_image(&self) -> Option<(RgbaImage, u32, u32)> {
        let sel = self.selection()?;
        let base = self.rgba_image()?;
        let image = crate::annotate::render_crop(
            &base,
            sel,
            self.scale_x,
            self.scale_y,
            &self.annotations_for_export(),
            self.text_font.as_deref(),
        );
        let (w, h) = image.dimensions();
        Some((image, w, h))
    }

    pub(super) fn toast(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.toast = Some(text.into());
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(2000))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.toast = None;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn copy_text(&self, text: String) {
        let payload = self.standalone.then(|| json!(&text));
        self.clipboard.set_text(text);
        if let Some(payload) = payload {
            // Keep the text on the parent's clipboard after this child exits.
            self.writer.send("zcap:textClipboard", payload);
        }
    }

    fn publish_image(&mut self, image: RgbaImage) {
        // The helper owns the clipboard thread. A short wait closes the race
        // between the action response and the renderer reading the clipboard.
        let _ = self.clipboard.set_image_wait(image);
    }

    fn release_window_images(&self, window: &mut Window) {
        let _ = window.drop_image(self.display.clone());
        if let Some(blurred) = &self.blurred {
            let _ = window.drop_image(blurred.clone());
        }
    }

    fn close(&mut self, window: &mut Window) {
        self.busy.store(false, Ordering::Relaxed);
        if !self.window_state.removed {
            self.release_window_images(window);
            self.window_state.removed = true;
            window.remove_window();
        }
        // The response frame is already flushed; the pipe keeps it readable
        // after this process exits.
        std::process::exit(0);
    }

    /// Clipboard owners die with the process on Wayland, so image actions give
    /// the renderer a short window to read the selection first.
    fn close_clipboard(&mut self, window: &mut Window) {
        self.busy.store(false, Ordering::Relaxed);
        if !self.window_state.removed {
            self.release_window_images(window);
            self.window_state.removed = true;
            window.remove_window();
        }
        if self.standalone {
            std::process::exit(0);
        }
        let busy = self.busy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            if !busy.load(Ordering::Relaxed) {
                std::process::exit(0);
            }
        });
    }

    pub(super) fn action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::ForwardText => {
                if let Some(text) = &self.ocr_text {
                    self.writer
                        .send("cap:forwardTextScrs", json!({ "text": text.clone() }));
                    self.close(window);
                }
            }
            Action::Cancel => {
                self.writer.send("cap:cancelScrs", json!(null));
                log::info("capture cancelled");
                self.close(window);
            }
            Action::Accept | Action::Copy | Action::Save | Action::Send2me | Action::Forward => {
                if action == Action::Accept && !self.options.host.accept {
                    return;
                }
                if action == Action::Send2me && !self.options.host.send2me {
                    return;
                }
                let Some((image, width, height)) = self.render_selection_image() else {
                    return;
                };
                let size = format!("w={width}#h={height}");
                match action {
                    Action::Send2me => {
                        self.publish_image(image);
                        self.writer.send("cap:send2meScrs", json!(size));
                        log::info(format!("send to me {size}"));
                        self.close_clipboard(window);
                    }
                    Action::Forward => {
                        match save::forward_path() {
                            Some(path) if save::write_png(&path, &image).is_ok() => {
                                self.writer.send(
                                    "cap:forwardScrs",
                                    json!(path.to_string_lossy().into_owned()),
                                );
                                log::info(format!("Shared to : {}", path.display()));
                            }
                            _ => {
                                self.writer.send("cap:cancelScrs", json!(null));
                            }
                        }
                        self.close(window);
                    }
                    Action::Accept => {
                        self.publish_image(image);
                        self.writer.send("cap:acceptScrs", json!(size));
                        log::info(format!("accepted {size}"));
                        self.close_clipboard(window);
                    }
                    Action::Copy => {
                        self.publish_image(image);
                        self.writer.send("cap:copyScrs", json!(size));
                        // Electron turns this into `clipboard-change` once it
                        // has seen cap:copyScrs (pe flag).
                        self.writer.send("zalo:changeDataClipboard", json!({}));
                        log::info(format!("copied {size}"));
                        self.close_clipboard(window);
                    }
                    Action::Save => {
                        // Hand the portal to a detached helper: it keeps the
                        // dialog open independently while this overlay closes.
                        let temp = std::env::temp_dir().join(format!(
                            "zcap-save-{}-{}.png",
                            std::process::id(),
                            save::epoch_seconds()
                        ));
                        let spawned = image
                            .save(&temp)
                            .ok()
                            .and_then(|()| std::env::current_exe().ok())
                            .and_then(|exe| {
                                std::process::Command::new(exe)
                                    .arg("--save-portal")
                                    .arg(&temp)
                                    .stdout(std::process::Stdio::inherit())
                                    .stderr(std::process::Stdio::null())
                                    .spawn()
                                    .ok()
                            });
                        self.release_window_images(window);
                        self.window_state.removed = true;
                        window.remove_window();
                        if let Some(mut child) = spawned {
                            // Keep the helper (and its message loop) alive until
                            // the portal closes and the child has sent its
                            // response, then terminate the whole helper.
                            std::thread::spawn(move || {
                                let _ = child.wait();
                                std::process::exit(0);
                            });
                        } else {
                            let _ = std::fs::remove_file(&temp);
                            self.writer.send("cap:cancelScrs", json!(null));
                            self.close(window);
                        }
                    }
                    _ => {}
                }
            }
        }
        cx.notify();
    }

    fn hit_handle(&self, p: PointF) -> Option<Handle> {
        let sel = self.sel?;
        let radius = 9.0 / self.zoom;
        let points = [
            (Handle::TopLeft, sel.x, sel.y),
            (Handle::Top, sel.x + sel.w / 2.0, sel.y),
            (Handle::TopRight, sel.x + sel.w, sel.y),
            (Handle::Right, sel.x + sel.w, sel.y + sel.h / 2.0),
            (Handle::BottomRight, sel.x + sel.w, sel.y + sel.h),
            (Handle::Bottom, sel.x + sel.w / 2.0, sel.y + sel.h),
            (Handle::BottomLeft, sel.x, sel.y + sel.h),
            (Handle::Left, sel.x, sel.y + sel.h / 2.0),
        ];
        points
            .into_iter()
            .find(|(_, x, y)| (p.x - x).abs() <= radius && (p.y - y).abs() <= radius)
            .map(|(handle, _, _)| handle)
    }

    fn resize(&mut self, p: PointF) {
        let Some(handle) = self.handle else { return };
        let sel = self.drag_sel;
        let min = 4.0;
        let left = sel.x;
        let top = sel.y;
        let right = sel.x + sel.w;
        let bottom = sel.y + sel.h;
        let extent = self.image_extent();
        let x = p.x.clamp(0.0, extent.x);
        let y = p.y.clamp(0.0, extent.y);
        let next = match handle {
            Handle::TopLeft => Selection {
                x: x.clamp(0.0, right - min),
                y: y.clamp(0.0, bottom - min),
                w: right - x.clamp(0.0, right - min),
                h: bottom - y.clamp(0.0, bottom - min),
            },
            Handle::Top => Selection {
                y: y.clamp(0.0, bottom - min),
                h: bottom - y.clamp(0.0, bottom - min),
                ..sel
            },
            Handle::TopRight => Selection {
                y: y.clamp(0.0, bottom - min),
                w: x.clamp(left + min, extent.x) - left,
                h: bottom - y.clamp(0.0, bottom - min),
                ..sel
            },
            Handle::Right => Selection {
                w: x.clamp(left + min, extent.x) - left,
                ..sel
            },
            Handle::BottomRight => Selection {
                w: x.clamp(left + min, extent.x) - left,
                h: y.clamp(top + min, extent.y) - top,
                ..sel
            },
            Handle::Bottom => Selection {
                h: y.clamp(top + min, extent.y) - top,
                ..sel
            },
            Handle::BottomLeft => Selection {
                x: x.clamp(0.0, right - min),
                w: right - x.clamp(0.0, right - min),
                h: y.clamp(top + min, extent.y) - top,
                ..sel
            },
            Handle::Left => Selection {
                x: x.clamp(0.0, right - min),
                w: right - x.clamp(0.0, right - min),
                ..sel
            },
        };
        self.sel = Some(next);
    }

    fn begin_draw(&mut self, p: PointF) {
        let Some(tool) = self.tool else { return };
        if tool == Tool::Text {
            let existing = self.annotations.iter().position(|annotation| {
                annotation.tool == Tool::Text && text_contains(annotation, p)
            });
            if let Some(index) = existing {
                self.push_undo();
                let annotation = self.annotations.remove(index);
                self.text_edit = Some(TextEdit {
                    pos: annotation.start,
                    text: annotation.text,
                    font_size: annotation.font_size,
                    marked: None,
                });
            } else {
                self.text_edit = Some(TextEdit {
                    pos: p,
                    text: String::new(),
                    font_size: self.text_size(),
                    marked: None,
                });
            }
            return;
        }
        self.phase = Phase::Drawing;
        let mut annotation =
            Annotation::shape(tool, p, p, annotation_rgba(self.pen_color()), self.stroke);
        if tool == Tool::Doodle {
            annotation.points.push(p);
        }
        if tool == Tool::Mosaic {
            annotation.width = 8.0;
        }
        self.draft = Some(annotation);
    }

    fn finalize_draft(&mut self) {
        if let Some(annotation) = self.draft.take() {
            let long_enough = match annotation.tool {
                Tool::Doodle => annotation.points.len() > 1,
                Tool::Text => !annotation.text.is_empty(),
                _ => {
                    (annotation.end.x - annotation.start.x).abs() > 1.0
                        || (annotation.end.y - annotation.start.y).abs() > 1.0
                }
            };
            if long_enough {
                self.add_annotation(annotation);
            }
        }
        self.phase = if self.sel.is_some() {
            Phase::Selected
        } else {
            Phase::Idle
        };
    }

    fn commit_text(&mut self) {
        if let Some(edit) = self.text_edit.take() {
            let text = edit.text.trim().to_owned();
            if !text.is_empty() {
                self.add_annotation(Annotation::text(
                    edit.pos,
                    text,
                    annotation_rgba(self.pen_color()),
                    edit.font_size,
                ));
            }
        }
        self.phase = if self.sel.is_some() {
            Phase::Selected
        } else {
            Phase::Idle
        };
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let screen = PointF::new(f32::from(event.position.x), f32::from(event.position.y));
        if self.chrome.contains(screen) {
            return;
        }
        if (self.ocr_text.is_some() || self.ocr_status.is_some())
            && !self.chrome.ocr.contains(screen)
        {
            self.ocr_text = None;
            self.ocr_status = None;
            cx.notify();
            return;
        }
        if self.menu_open || self.palette_open {
            self.menu_open = false;
            self.palette_open = false;
            cx.notify();
            return;
        }
        let p = self.to_image(screen);
        self.mouse = p;
        if event.button == MouseButton::Middle {
            self.pan_drag = Some((screen, self.pan));
            return;
        }
        if event.button == MouseButton::Right {
            if self.draft.is_some() {
                self.draft = None;
                self.phase = Phase::Selected;
            } else if self.text_edit.is_some() {
                self.text_edit = None;
                self.phase = Phase::Selected;
            } else {
                self.action(Action::Cancel, window, cx);
            }
            return;
        }
        if event.button != MouseButton::Left {
            return;
        }
        if self.text_edit.is_some() {
            self.commit_text();
        }
        if event.click_count >= 2 && self.selection().is_some() {
            if self.options.host.accept {
                self.action(Action::Accept, window, cx);
            }
            return;
        }
        if let Some(selection) = self.sel {
            if let Some(handle) = self.hit_handle(p) {
                self.handle = Some(handle);
                self.drag_sel = selection.normalized();
                self.phase = Phase::Resizing;
                cx.notify();
                return;
            }
            if self.tool.is_none() && selection.normalized().contains(p) {
                self.drag_origin = p;
                self.drag_sel = selection.normalized();
                self.phase = Phase::Moving;
                cx.notify();
                return;
            }
            if self.tool.is_some() && selection.normalized().contains(p) {
                self.begin_draw(p);
                cx.notify();
                return;
            }
        }
        self.sel = Some(Selection {
            x: p.x,
            y: p.y,
            w: 0.0,
            h: 0.0,
        });
        self.drag_origin = p;
        self.phase = Phase::Selecting;
        self.tool = None;
        self.draft = None;
        self.text_edit = None;
        self.ocr_text = None;
        self.ocr_status = None;
        cx.notify();
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let raw = PointF::new(f32::from(event.position.x), f32::from(event.position.y));
        if let Some((origin, start)) = self.pan_drag {
            if event.pressed_button == Some(MouseButton::Middle) {
                self.pan = PointF::new(start.x + raw.x - origin.x, start.y + raw.y - origin.y);
                self.clamp_pan();
                cx.notify();
                return;
            }
            self.pan_drag = None;
        }
        let screen = PointF::new(raw.x.clamp(0.0, self.win_w), raw.y.clamp(0.0, self.win_h));
        let p = self.to_image(screen);
        self.mouse = p;
        if event.pressed_button.is_none()
            && matches!(
                self.phase,
                Phase::Selecting | Phase::Drawing | Phase::Moving | Phase::Resizing
            )
        {
            self.finish_drag();
            cx.notify();
            return;
        }
        match self.phase {
            Phase::Selecting => {
                self.sel = Some(Selection {
                    x: self.drag_origin.x,
                    y: self.drag_origin.y,
                    w: p.x - self.drag_origin.x,
                    h: p.y - self.drag_origin.y,
                });
            }
            Phase::Moving => {
                let dx = p.x - self.drag_origin.x;
                let dy = p.y - self.drag_origin.y;
                let extent = self.image_extent();
                let mut sel = self.drag_sel;
                sel.x = (sel.x + dx).clamp(0.0, (extent.x - sel.w).max(0.0));
                sel.y = (sel.y + dy).clamp(0.0, (extent.y - sel.h).max(0.0));
                self.sel = Some(sel);
            }
            Phase::Resizing => self.resize(p),
            Phase::Drawing => {
                if let Some(draft) = &mut self.draft {
                    let constrained = if event.modifiers.shift {
                        let dx = p.x - draft.start.x;
                        let dy = p.y - draft.start.y;
                        let side = dx.abs().max(dy.abs());
                        PointF::new(
                            draft.start.x + side.copysign(dx),
                            draft.start.y + side.copysign(dy),
                        )
                    } else {
                        p
                    };
                    if matches!(draft.tool, Tool::Rect | Tool::Ellipse) {
                        draft.end = constrained;
                    } else {
                        draft.end = p;
                    }
                    if draft.tool == Tool::Doodle {
                        draft.points.push(p);
                    }
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if event.button == MouseButton::Middle {
            self.pan_drag = None;
            return;
        }
        if event.button == MouseButton::Left {
            self.finish_drag();
            cx.notify();
        }
    }

    fn finish_drag(&mut self) {
        match self.phase {
            Phase::Selecting => {
                if let Some(sel) = self.sel {
                    let sel = sel.normalized();
                    if sel.w < 4.0 || sel.h < 4.0 {
                        self.sel = None;
                        self.phase = Phase::Idle;
                    } else {
                        self.sel = Some(sel);
                        self.phase = Phase::Selected;
                    }
                }
            }
            Phase::Drawing => self.finalize_draft(),
            Phase::Moving | Phase::Resizing => self.phase = Phase::Selected,
            _ => {}
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        if self.text_edit.is_some() {
            if let Some(edit) = &mut self.text_edit
                && let Some(marked) = edit.marked.clone()
            {
                if key == "escape" {
                    edit.text.replace_range(marked, "");
                    edit.marked = None;
                }
                cx.notify();
                return;
            }
            match key {
                "escape" => {
                    self.text_edit = None;
                    self.phase = Phase::Selected;
                }
                "enter" => self.commit_text(),
                "backspace" => {
                    if let Some(edit) = &mut self.text_edit {
                        edit.text.pop();
                    }
                }
                _ => {
                    if modifiers.control || modifiers.alt || modifiers.platform {
                        cx.notify();
                        return;
                    }
                    // Printable text arrives through EntityInputHandler so IME
                    // (fcitx5/ibus) composition works.
                }
            }
            cx.notify();
            return;
        }
        let Some(action) = shortcuts::resolve(key, modifiers, self.options.host.accept) else {
            return;
        };
        match action {
            shortcuts::KeyAction::Escape => {
                if self.menu_open || self.palette_open {
                    self.menu_open = false;
                    self.palette_open = false;
                } else if self.ocr_text.is_some() || self.ocr_status.is_some() {
                    self.ocr_text = None;
                    self.ocr_status = None;
                } else if self.draft.is_some() {
                    self.draft = None;
                    self.phase = Phase::Selected;
                } else {
                    self.action(Action::Cancel, window, cx);
                }
            }
            shortcuts::KeyAction::Accept => self.action(Action::Accept, window, cx),
            shortcuts::KeyAction::Copy => self.action(Action::Copy, window, cx),
            shortcuts::KeyAction::Save => self.action(Action::Save, window, cx),
            shortcuts::KeyAction::Undo => self.undo(),
            shortcuts::KeyAction::Redo => self.redo(),
            shortcuts::KeyAction::Delete => {
                if !self.annotations.is_empty() {
                    self.push_undo();
                    self.annotations.pop();
                }
            }
            shortcuts::KeyAction::Tool(tool) => self.toggle_tool(tool),
            shortcuts::KeyAction::ZoomIn => {
                let center = PointF::new(self.win_w / 2.0, self.win_h / 2.0);
                self.zoom_by(1.25, center);
            }
            shortcuts::KeyAction::ZoomOut => {
                let center = PointF::new(self.win_w / 2.0, self.win_h / 2.0);
                self.zoom_by(0.8, center);
            }
            shortcuts::KeyAction::Nudge(dx, dy) => {
                if let Some(sel) = self.sel {
                    let step = if modifiers.shift { 10.0 } else { 1.0 };
                    let extent = self.image_extent();
                    let mut next = sel.normalized();
                    next.x = (next.x + dx * step).clamp(0.0, (extent.x - next.w).max(0.0));
                    next.y = (next.y + dy * step).clamp(0.0, (extent.y - next.h).max(0.0));
                    self.sel = Some(next);
                }
            }
        }
        cx.notify();
    }
}

impl Render for Overlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.update_scale(window);
        self.configure_x11(window);
        let screen_sel = self.screen_selection();
        self.chrome =
            screen_sel.map_or_else(Chrome::default, |selection| self.layout_chrome(selection));
        if !self.menu_open {
            self.chrome.menu = RectF::default();
        }
        if !self.palette_open {
            self.chrome.palette = RectF::default();
        }
        if self.ocr_text.is_none() && self.ocr_status.is_none() {
            self.chrome.ocr = RectF::default();
        }
        let layers = self.render_layers(cx, screen_sel);
        let canvas_element = self.canvas_element(screen_sel);
        self.root_element(canvas_element, layers, cx)
    }
}

impl Overlay {
    fn screen_selection(&self) -> Option<Selection> {
        let selection = self.sel?.normalized();
        Some(Selection {
            x: selection.x * self.zoom + self.pan.x,
            y: selection.y * self.zoom + self.pan.y,
            w: selection.w * self.zoom,
            h: selection.h * self.zoom,
        })
    }

    fn render_layers(
        &mut self,
        cx: &mut Context<Self>,
        screen_sel: Option<Selection>,
    ) -> Vec<AnyElement> {
        let win_w = self.win_w;
        let win_h = self.win_h;
        let zoom = self.zoom;
        let sel = self.sel.map(Selection::normalized);

        let mut layers: Vec<AnyElement> = Vec::new();
        for annotation in &self.annotations {
            if annotation.tool == Tool::Text && !annotation.text.is_empty() {
                let position = self.to_screen(annotation.start);
                layers.push(
                    div()
                        .absolute()
                        .left(px(position.x))
                        .top(px(position.y))
                        .font_family(self.ui_font.clone())
                        .text_size(px(annotation.font_size * zoom))
                        .text_color(hsla_from(annotation.color))
                        .px(px(2.0 * zoom))
                        .py(px(1.0 * zoom))
                        .bg(hsla(0.16, 1.0, 0.9, 0.63))
                        .child(annotation.text.clone())
                        .into_any_element(),
                );
            }
        }
        if self.text_edit.is_some() {
            layers.push(TextInputElement { view: cx.entity() }.into_any_element());
        }
        if let Some(edit) = &self.text_edit {
            let position = self.to_screen(edit.pos);
            let width =
                (usize_as_f32(edit.text.chars().count()) + 1.0) * edit.font_size * 0.62 + 8.0;
            layers.push(
                div()
                    .absolute()
                    .left(px(position.x - 2.0))
                    .top(px(position.y - 2.0))
                    .min_w(px(width))
                    .border(px(1.0))
                    .border_color(theme::WHITE)
                    .px(px(2.0))
                    .font_family(self.ui_font.clone())
                    .text_size(px(edit.font_size * zoom))
                    .text_color(self.pen_color())
                    .child(format!("{}|", edit.text))
                    .into_any_element(),
            );
        }

        if screen_sel.is_some() && self.phase != Phase::Selecting {
            layers.push(self.build_toolbar(cx));
            layers.push(self.build_action_bar(cx));
            if self.menu_open {
                layers.push(self.build_shape_menu(cx));
            }
            if self.palette_open {
                layers.push(self.build_palette(cx));
            }
        }
        if sel.is_some() && (self.ocr_text.is_some() || self.ocr_status.is_some()) {
            layers.push(self.build_ocr_panel(cx));
        }
        if sel.is_none() && self.phase == Phase::Idle {
            layers.push(self.build_hint());
        }
        if let Some(toast) = self.toast.clone() {
            layers.push(self.build_toast(toast));
        }
        if matches!(self.phase, Phase::Selecting | Phase::Resizing)
            && let Some(loupe) = loupe::build(
                (
                    self.display.as_bytes(0).unwrap_or_default(),
                    self.image_w,
                    self.image_h,
                ),
                PointF::new(self.mouse.x * self.scale_x, self.mouse.y * self.scale_y),
                self.to_screen(self.mouse),
                win_w,
                win_h,
                &self.icons,
                &self.ui_font,
            )
        {
            layers.push(loupe);
        }
        layers
    }

    fn canvas_element(&self, screen_sel: Option<Selection>) -> impl IntoElement {
        let base = self.display.clone();
        let blurred = self.blurred.clone();
        let annotations = self.annotations.clone();
        let draft = self.draft.clone();
        let zoom = self.zoom;
        let pan = self.pan;
        let win_w = self.win_w;
        let win_h = self.win_h;
        let phase = self.phase;
        let cursor = self.cursor_style();
        canvas(
            move |_, _, _| (),
            move |bounds, (), window, _| {
                window.set_window_cursor_style(cursor);
                let image_bounds = Bounds::new(
                    point(px(pan.x), px(pan.y)),
                    size(px(win_w * zoom), px(win_h * zoom)),
                );
                let _ =
                    window.paint_image(bounds, image_bounds, Corners::default(), base, 0, false);

                let paint = |window: &mut Window, annotation: &Annotation| {
                    if annotation.tool == Tool::Mosaic
                        && let Some(blur) = &blurred
                    {
                        let area = transform_annotation(annotation, zoom, pan);
                        let x0 = area.start.x.min(area.end.x);
                        let y0 = area.start.y.min(area.end.y);
                        let w = (area.end.x - area.start.x).abs();
                        let h = (area.end.y - area.start.y).abs();
                        if w > 0.5 && h > 0.5 {
                            let _ = window.paint_image(
                                Bounds::new(point(px(x0), px(y0)), size(px(w), px(h))),
                                image_bounds,
                                Corners::default(),
                                blur.clone(),
                                0,
                                false,
                            );
                        }
                        return;
                    }
                    paint_annotation(window, &transform_annotation(annotation, zoom, pan));
                };
                for annotation in &annotations {
                    paint(window, annotation);
                }
                if let Some(draft) = &draft {
                    paint(window, draft);
                }

                if let Some(sel) = screen_sel {
                    paint_quad(window, 0.0, 0.0, win_w, sel.y, theme::DIM);
                    paint_quad(
                        window,
                        0.0,
                        sel.bottom(),
                        win_w,
                        win_h - sel.bottom(),
                        theme::DIM,
                    );
                    paint_quad(window, 0.0, sel.y, sel.x, sel.h, theme::DIM);
                    paint_quad(
                        window,
                        sel.right(),
                        sel.y,
                        win_w - sel.right(),
                        sel.h,
                        theme::DIM,
                    );

                    let border = if phase == Phase::Moving {
                        theme::MOVE_BORDER
                    } else {
                        theme::ACCENT
                    };
                    let width = if phase == Phase::Moving { 1.0 } else { 2.0 };
                    paint_dashed_rect(
                        window,
                        RectF::new(sel.x, sel.y, sel.w, sel.h),
                        border,
                        width,
                        4.0,
                        3.0,
                    );
                    for (x, y) in [
                        (sel.x, sel.y),
                        (sel.x + sel.w / 2.0, sel.y),
                        (sel.right(), sel.y),
                        (sel.right(), sel.y + sel.h / 2.0),
                        (sel.right(), sel.bottom()),
                        (sel.x + sel.w / 2.0, sel.bottom()),
                        (sel.x, sel.bottom()),
                        (sel.x, sel.y + sel.h / 2.0),
                    ] {
                        paint_round_quad(window, x - 4.0, y - 4.0, 8.0, 8.0, 4.0, theme::ACCENT);
                    }
                } else {
                    // Before the first drag the whole screen looks like the
                    // outside of a selection; the drag reveals the sharp area.
                    paint_quad(window, 0.0, 0.0, win_w, win_h, theme::DIM);
                }
            },
        )
        .size_full()
    }

    fn root_element(
        &self,
        canvas_element: impl IntoElement,
        layers: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .size_full()
            .relative()
            .bg(gpui::black())
            .child(canvas_element)
            .children(layers)
            .track_focus(&self.focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.on_mouse_down(event, window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.on_mouse_down(event, window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.on_mouse_down(event, window, cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                this.on_mouse_move(event, window, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    this.on_mouse_up(event, window, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    this.on_mouse_up(event, window, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    this.on_mouse_up(event, window, cx);
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.on_key(event, window, cx);
            }))
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _, cx| {
                this.on_scroll(event, cx);
            }))
    }
}

fn usize_as_f32(value: usize) -> f32 {
    u32::try_from(value).map_or(f32::MAX, |value| f64::from(value) as f32)
}

fn text_contains(annotation: &Annotation, p: PointF) -> bool {
    let width = usize_as_f32(annotation.text.chars().count()) * annotation.font_size * 0.6;
    let height = annotation.font_size * 1.3;
    p.x >= annotation.start.x
        && p.x <= annotation.start.x + width
        && p.y >= annotation.start.y
        && p.y <= annotation.start.y + height
}

fn paint_quad(window: &mut Window, x: f32, y: f32, w: f32, h: f32, color: Hsla) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    window.paint_quad(quad(
        Bounds::new(point(px(x), px(y)), size(px(w), px(h))),
        px(0.0),
        color,
        px(0.0),
        gpui::transparent_black(),
        BorderStyle::default(),
    ));
}

fn paint_round_quad(window: &mut Window, x: f32, y: f32, w: f32, h: f32, radius: f32, color: Hsla) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    window.paint_quad(quad(
        Bounds::new(point(px(x), px(y)), size(px(w), px(h))),
        px(radius),
        color,
        px(0.0),
        gpui::transparent_black(),
        BorderStyle::default(),
    ));
}

fn stroke_path(window: &mut Window, points: &[Point<Pixels>], width: Pixels, color: Hsla) {
    if points.len() < 2 {
        return;
    }
    let mut builder = PathBuilder::stroke(width);
    builder.move_to(points[0]);
    for point in &points[1..] {
        builder.line_to(*point);
    }
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

fn paint_dashed_rect(
    window: &mut Window,
    rect: RectF,
    color: Hsla,
    width: f32,
    dash: f32,
    gap: f32,
) {
    let RectF { x, y, w, h } = rect;
    let mut builder = PathBuilder::stroke(px(width));
    for (x0, y0, x1, y1) in [
        (x, y, x + w, y),
        (x + w, y, x + w, y + h),
        (x + w, y + h, x, y + h),
        (x, y + h, x, y),
    ] {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let length = dx.hypot(dy);
        if length <= 0.0 {
            continue;
        }
        let ux = dx / length;
        let uy = dy / length;
        let mut offset = 0.0;
        while offset < length {
            let end = (offset + dash).min(length);
            builder.move_to(point(px(x0 + ux * offset), px(y0 + uy * offset)));
            builder.line_to(point(px(x0 + ux * end), px(y0 + uy * end)));
            offset += dash + gap;
        }
    }
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

fn transform_annotation(annotation: &Annotation, zoom: f32, pan: PointF) -> Annotation {
    let mut result = annotation.clone();
    let map = |p: PointF| PointF::new(p.x * zoom + pan.x, p.y * zoom + pan.y);
    result.start = map(annotation.start);
    result.end = map(annotation.end);
    result.points = annotation.points.iter().map(|p| map(*p)).collect();
    result.width *= zoom;
    result.font_size *= zoom;
    result
}

fn paint_annotation(window: &mut Window, annotation: &Annotation) {
    let color = hsla_from(annotation.color);
    let width = px(annotation.width.max(1.0));
    let start = point(px(annotation.start.x), px(annotation.start.y));
    let end = point(px(annotation.end.x), px(annotation.end.y));
    match annotation.tool {
        Tool::Rect => {
            stroke_path(
                window,
                &[
                    start,
                    point(end.x, start.y),
                    end,
                    point(start.x, end.y),
                    start,
                ],
                width,
                color,
            );
        }
        Tool::Ellipse => {
            let cx = f32::midpoint(annotation.start.x, annotation.end.x);
            let cy = f32::midpoint(annotation.start.y, annotation.end.y);
            let rx = ((annotation.end.x - annotation.start.x) / 2.0)
                .abs()
                .max(1.0);
            let ry = ((annotation.end.y - annotation.start.y) / 2.0)
                .abs()
                .max(1.0);
            let mut points = Vec::with_capacity(97);
            for i in 0..=96 {
                let angle = std::f32::consts::TAU * (f64::from(i) as f32) / 96.0;
                points.push(point(px(cx + rx * angle.cos()), px(cy + ry * angle.sin())));
            }
            stroke_path(window, &points, width, color);
        }
        Tool::Line => stroke_path(window, &[start, end], width, color),
        Tool::Arrow => {
            stroke_path(window, &[start, end], width, color);
            let angle = (annotation.end.y - annotation.start.y)
                .atan2(annotation.end.x - annotation.start.x);
            let len = (annotation.width.max(4.0) * 3.5).max(10.0);
            for delta in [angle + 0.55, angle - 0.55] {
                let tip = point(
                    px(annotation.end.x - len * delta.cos()),
                    px(annotation.end.y - len * delta.sin()),
                );
                stroke_path(window, &[end, tip], width, color);
            }
        }
        Tool::Doodle => {
            let points: Vec<_> = annotation
                .points
                .iter()
                .map(|p| point(px(p.x), px(p.y)))
                .collect();
            stroke_path(window, &points, width, color);
        }
        Tool::Mosaic => {
            let x = annotation.start.x.min(annotation.end.x);
            let y = annotation.start.y.min(annotation.end.y);
            let w = (annotation.end.x - annotation.start.x).abs();
            let h = (annotation.end.y - annotation.start.y).abs();
            paint_quad(window, x, y, w, h, hsla(0.0, 0.0, 0.0, 0.35));
            let block = 8.0;
            let mut by = y;
            while by < y + h {
                let mut bx = x;
                while bx < x + w {
                    stroke_path(
                        window,
                        &[
                            point(px(bx), px(by)),
                            point(px((bx + block).min(x + w)), px(by)),
                            point(px((bx + block).min(x + w)), px((by + block).min(y + h))),
                            point(px(bx), px((by + block).min(y + h))),
                            point(px(bx), px(by)),
                        ],
                        px(1.0),
                        hsla(0.0, 0.0, 1.0, 0.06),
                    );
                    bx += block;
                }
                by += block;
            }
        }
        Tool::Text => {}
    }
}

#[derive(Clone, Copy)]
struct X11Ewmh {
    state: u32,
    fullscreen: u32,
    above: u32,
    skip_taskbar: u32,
    skip_pager: u32,
    size_hints: Option<(u32, u32)>,
}

impl X11Ewmh {
    fn query(connection: &x11rb::rust_connection::RustConnection) -> Option<Self> {
        let atom = |name: &[u8]| {
            connection
                .intern_atom(false, name)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .map(|reply| reply.atom)
        };
        Some(Self {
            state: atom(b"_NET_WM_STATE")?,
            fullscreen: atom(b"_NET_WM_STATE_FULLSCREEN")?,
            above: atom(b"_NET_WM_STATE_ABOVE")?,
            skip_taskbar: atom(b"_NET_WM_STATE_SKIP_TASKBAR")?,
            skip_pager: atom(b"_NET_WM_STATE_SKIP_PAGER")?,
            size_hints: atom(b"WM_NORMAL_HINTS").zip(atom(b"WM_SIZE_HINTS")),
        })
    }
}

/// Keep the overlay fullscreen and desktop-sized. Returns false once the
/// window is gone.
fn repair_x11_fullscreen(
    connection: &x11rb::rust_connection::RustConnection,
    root: u32,
    xid: u32,
    atoms: X11Ewmh,
    root_width: u32,
    root_height: u32,
    repair_phase: &mut u8,
) -> bool {
    use x11rb::protocol::xproto;

    let Some(geometry) = connection
        .get_geometry(xid)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
    else {
        return false;
    };
    let right = i64::from(geometry.x) + i64::from(geometry.width);
    let bottom = i64::from(geometry.y) + i64::from(geometry.height);
    let covers_root = geometry.x <= 0
        && geometry.y <= 0
        && right >= i64::from(root_width)
        && bottom >= i64::from(root_height);
    if !covers_root {
        let _ = connection.configure_window(
            xid,
            &xproto::ConfigureWindowAux::new()
                .x(0)
                .y(0)
                .width(root_width)
                .height(root_height)
                .stack_mode(xproto::StackMode::ABOVE),
        );
    }
    let viewable = connection
        .get_window_attributes(xid)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .is_some_and(|attributes| attributes.map_state == xproto::MapState::VIEWABLE);
    if !viewable {
        return true;
    }
    let fullscreen = x11_state_contains(connection, xid, atoms.state, atoms.fullscreen);
    if !fullscreen {
        send_x11_state(connection, root, xid, atoms.state, 1, atoms.fullscreen);
        *repair_phase = 0;
    } else if !covers_root {
        // A WM that applied fullscreen before it finished managing the window
        // can keep the tiled geometry. Toggling the state once forces it to
        // apply the fullscreen geometry.
        match *repair_phase {
            0 => {
                send_x11_state(connection, root, xid, atoms.state, 0, atoms.fullscreen);
                *repair_phase = 1;
            }
            1 => {
                send_x11_state(connection, root, xid, atoms.state, 1, atoms.fullscreen);
                *repair_phase = 2;
            }
            _ => {}
        }
    } else {
        *repair_phase = 0;
    }
    true
}

/// The WM may not focus a window opened without an activation token, and it
/// may drop fullscreen on its own. Raise and focus it after mapping, then keep
/// fullscreen and the desktop-sized bounds pinned; polling also catches
/// clients that send EWMH messages themselves.
fn spawn_x11_fullscreen_guard(
    connection: x11rb::rust_connection::RustConnection,
    root: u32,
    xid: u32,
    atoms: X11Ewmh,
    root_width: u32,
    root_height: u32,
) {
    use x11rb::protocol::xproto;

    std::thread::spawn(move || {
        let mut root_width = root_width;
        let mut root_height = root_height;
        let mut repair_phase = 0u8;
        let mut ticks = 0u32;
        loop {
            if let Some(geometry) = connection
                .get_geometry(root)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
            {
                let width = u32::from(geometry.width);
                let height = u32::from(geometry.height);
                if (width, height) != (root_width, root_height) {
                    root_width = width;
                    root_height = height;
                    if let Some((property, property_type)) = atoms.size_hints {
                        set_x11_size_hints(
                            &connection,
                            xid,
                            property,
                            property_type,
                            root_width,
                            root_height,
                        );
                    }
                }
            }
            if !repair_x11_fullscreen(
                &connection,
                root,
                xid,
                atoms,
                root_width,
                root_height,
                &mut repair_phase,
            ) {
                break;
            }
            if ticks < 20 {
                let _ = connection.configure_window(
                    xid,
                    &xproto::ConfigureWindowAux::new().stack_mode(xproto::StackMode::ABOVE),
                );
                let _ = connection.set_input_focus(
                    xproto::InputFocus::PARENT,
                    xid,
                    x11rb::CURRENT_TIME,
                );
            }
            let _ = connection.flush();
            ticks = ticks.saturating_add(1);
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    });
}

/// Pin the window to the root geometry so a WM that drops fullscreen cannot
/// shrink it to a tiled window. `PMinSize | PMaxSize` are the X11 size-hint
/// flags for the two sizes that follow.
fn set_x11_size_hints(
    connection: &x11rb::rust_connection::RustConnection,
    xid: u32,
    property: u32,
    property_type: u32,
    width: u32,
    height: u32,
) {
    use x11rb::protocol::xproto;

    const P_MIN_SIZE: u32 = 0x10;
    const P_MAX_SIZE: u32 = 0x20;
    let _ = connection.change_property32(
        xproto::PropMode::REPLACE,
        xid,
        property,
        property_type,
        &[
            P_MIN_SIZE | P_MAX_SIZE,
            0,
            0,
            0,
            0,
            width,
            height,
            width,
            height,
        ],
    );
}

/// Ask the WM to add or remove an EWMH state pair on the overlay window.
fn send_x11_state(
    connection: &x11rb::rust_connection::RustConnection,
    root: u32,
    xid: u32,
    state: u32,
    action: u32,
    atom: u32,
) {
    use x11rb::protocol::xproto;

    let message = xproto::ClientMessageEvent::new(32, xid, state, [action, atom, 0, 1, 0]);
    let _ = connection.send_event(
        false,
        root,
        xproto::EventMask::SUBSTRUCTURE_REDIRECT | xproto::EventMask::SUBSTRUCTURE_NOTIFY,
        message,
    );
}

fn x11_state_contains(
    connection: &x11rb::rust_connection::RustConnection,
    xid: u32,
    state: u32,
    wanted: u32,
) -> bool {
    use x11rb::protocol::xproto;

    let Some(reply) = connection
        .get_property(false, xid, state, xproto::AtomEnum::ATOM, 0, 32)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
    else {
        return false;
    };
    reply
        .value32()
        .is_some_and(|mut values| values.any(|atom| atom == wanted))
}

/// Tell the WM that the overlay spans every Xinerama monitor, so EWMH
/// fullscreen covers the whole virtual desktop instead of one output.
fn request_fullscreen_monitors(
    connection: &x11rb::rust_connection::RustConnection,
    root: u32,
    xid: u32,
) {
    use x11rb::protocol::xinerama::ConnectionExt as _;
    use x11rb::protocol::xproto;

    let Ok(cookie) = connection.intern_atom(false, b"_NET_WM_FULLSCREEN_MONITORS") else {
        return;
    };
    let Ok(reply) = cookie.reply() else {
        return;
    };
    let monitors = reply.atom;
    let Ok(cookie) = connection.xinerama_query_screens() else {
        return;
    };
    let Ok(reply) = cookie.reply() else {
        return;
    };
    if reply.screen_info.len() < 2 {
        return;
    }
    let screens = &reply.screen_info;
    let edge = |pick: fn(&x11rb::protocol::xinerama::ScreenInfo) -> i32, max: bool| {
        let mut best: Option<(usize, i32)> = None;
        for (index, screen) in screens.iter().enumerate() {
            let value = pick(screen);
            if best.is_none_or(|(_, current)| {
                if max {
                    value > current
                } else {
                    value < current
                }
            }) {
                best = Some((index, value));
            }
        }
        best.map(|(index, _)| index as u32)
    };
    let top = edge(|screen| i32::from(screen.y_org), false);
    let bottom = edge(
        |screen| i32::from(screen.y_org) + i32::from(screen.height),
        true,
    );
    let left = edge(|screen| i32::from(screen.x_org), false);
    let right = edge(
        |screen| i32::from(screen.x_org) + i32::from(screen.width),
        true,
    );
    let (Some(top), Some(bottom), Some(left), Some(right)) = (top, bottom, left, right) else {
        return;
    };
    let message = xproto::ClientMessageEvent::new(32, xid, monitors, [top, bottom, left, right, 1]);
    let _ = connection.send_event(
        false,
        root,
        xproto::EventMask::SUBSTRUCTURE_REDIRECT | xproto::EventMask::SUBSTRUCTURE_NOTIFY,
        message,
    );
}

impl EntityInputHandler for Overlay {
    fn text_for_range(
        &mut self,
        range_utf16: std::ops::Range<usize>,
        adjusted_range: &mut Option<std::ops::Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let edit = self.text_edit.as_ref()?;
        let range = utf16_range_to_byte(&edit.text, range_utf16);
        adjusted_range.replace(byte_range_to_utf16(&edit.text, range.clone()));
        Some(edit.text[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let edit = self.text_edit.as_ref()?;
        let end = edit.text.encode_utf16().count();
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<std::ops::Range<usize>> {
        let edit = self.text_edit.as_ref()?;
        let marked = edit.marked.clone()?;
        Some(byte_range_to_utf16(&edit.text, marked))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(edit) = self.text_edit.as_mut() {
            edit.marked = None;
        }
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<std::ops::Range<usize>>,
        new_text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(edit) = self.text_edit.as_mut() else {
            return;
        };
        replace_utf16(
            &mut edit.text,
            &mut edit.marked,
            range_utf16,
            new_text,
            false,
        );
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<std::ops::Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<std::ops::Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(edit) = self.text_edit.as_mut() else {
            return;
        };
        replace_utf16(
            &mut edit.text,
            &mut edit.marked,
            range_utf16,
            new_text,
            true,
        );
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: std::ops::Range<usize>,
        _bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let edit = self.text_edit.as_ref()?;
        let end = utf16_range_to_byte(&edit.text, range_utf16).end;
        let line_start = edit.text[..end].rfind('\n').map_or(0, |index| index + 1);
        let column = edit.text[line_start..end].chars().count();
        let position = self.to_screen(edit.pos);
        let zoom = self.zoom;
        let advance = (usize_as_f32(column) + 1.0) * edit.font_size * zoom * 0.62;
        Some(Bounds::new(
            point(px(position.x + advance), px(position.y)),
            size(px(1.0), px(edit.font_size * zoom)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }

    fn accepts_text_input(&self, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        self.text_edit.is_some()
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        self.text_edit
            .as_ref()
            .map(|edit| edit.text.encode_utf16().count())
    }
}

fn replace_utf16(
    text: &mut String,
    marked: &mut Option<std::ops::Range<usize>>,
    range_utf16: Option<std::ops::Range<usize>>,
    new_text: &str,
    mark: bool,
) {
    let range = match range_utf16 {
        Some(range) => utf16_range_to_byte(text, range),
        None => marked.take().unwrap_or(text.len()..text.len()),
    };
    let start = range.start;
    text.replace_range(range, new_text);
    *marked = mark.then_some(start..start + new_text.len());
}

fn utf16_range_to_byte(text: &str, range: std::ops::Range<usize>) -> std::ops::Range<usize> {
    let mut units = 0;
    let mut start = text.len();
    let mut end = text.len();
    for (index, ch) in text.char_indices() {
        if units == range.start {
            start = index;
        }
        if units == range.end {
            end = index;
        }
        units += ch.len_utf16();
    }
    if range.start >= units {
        start = text.len();
    }
    if range.end >= units {
        end = text.len();
    }
    start..end.max(start)
}

fn byte_range_to_utf16(text: &str, range: std::ops::Range<usize>) -> std::ops::Range<usize> {
    let start = text[..range.start.min(text.len())].encode_utf16().count();
    let end = text[..range.end.min(text.len())].encode_utf16().count();
    start..end
}

struct TextInputElement {
    view: Entity<Overlay>,
}

impl IntoElement for TextInputElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for TextInputElement {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (window.request_layout(Style::default(), [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _state: &mut Self::RequestLayoutState,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
    }

    fn paint(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _state: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.view.read(cx).focus.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        self.busy.store(false, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod ime_tests {
    use super::{byte_range_to_utf16, replace_utf16, utf16_range_to_byte};

    #[test]
    fn preedit_replaces_previous_marked_text() {
        let mut text = String::new();
        let mut marked = None;
        replace_utf16(&mut text, &mut marked, None, "t", true);
        replace_utf16(&mut text, &mut marked, None, "ti", true);
        replace_utf16(&mut text, &mut marked, None, "tiế", true);
        assert_eq!(text, "tiế");
        assert_eq!(&text[marked.clone().unwrap()], "tiế");

        replace_utf16(&mut text, &mut marked, None, "tiếng", false);
        assert_eq!(text, "tiếng");
        assert_eq!(marked, None);

        replace_utf16(&mut text, &mut marked, None, " ", false);
        replace_utf16(&mut text, &mut marked, None, "việt", true);
        assert_eq!(text, "tiếng việt");
        assert_eq!(&text[marked.clone().unwrap()], "việt");

        replace_utf16(&mut text, &mut marked, None, "việt", false);
        assert_eq!(text, "tiếng việt");
        assert_eq!(marked, None);
    }

    #[test]
    fn utf16_offsets_handle_surrogate_pairs() {
        let text = "a😀ế";
        assert_eq!(&text[utf16_range_to_byte(text, 1..3)], "😀");
        assert_eq!(byte_range_to_utf16(text, 1..5), 1..3);
        assert_eq!(byte_range_to_utf16(text, 5..8), 3..4);
    }
}
