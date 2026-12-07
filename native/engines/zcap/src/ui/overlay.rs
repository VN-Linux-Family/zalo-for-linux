//! Overlay state, editing and rendering.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use eframe::egui::{
    self, Color32, ColorImage, Context, CursorIcon, Event, FontFamily, FontId, Frame, ImageData,
    Key, Margin, Modifiers, Painter, PointerButton, Pos2, Rect, Shape, Stroke, StrokeKind,
    TextEdit as EguiTextEdit, TextureOptions, ViewportCommand, pos2, vec2,
};
use image::RgbaImage;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde_json::json;
use winit::window::{Fullscreen, Window};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::wrapper::ConnectionExt as _;

use super::{
    Action, CaptureOptions, Chrome, Handle, Overlay, Phase, Popover, RectF, TextEdit, WindowState,
    color32_from, icons::Icons, loupe, shortcuts, strings, theme,
};
use crate::{
    annotate::{Annotation, PointF, Selection, Tool},
    capture::MonitorInfo,
    clipboard::Clipboard,
    log,
    ocr::OcrClient,
    protocol::Writer,
    save,
    ui::annotation_rgba,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ButtonFrame {
    #[default]
    Idle,
    Pressed,
    Held,
    Released,
}

impl ButtonFrame {
    fn of(pressed: bool, down: bool, released: bool) -> Self {
        if pressed {
            Self::Pressed
        } else if released {
            Self::Released
        } else if down {
            Self::Held
        } else {
            Self::Idle
        }
    }

    fn pressed(self) -> bool {
        self == Self::Pressed
    }

    fn down(self) -> bool {
        matches!(self, Self::Pressed | Self::Held)
    }

    fn released(self) -> bool {
        self == Self::Released
    }
}

#[derive(Clone, Copy)]
struct PointerInput {
    pos: Option<Pos2>,
    primary: ButtonFrame,
    middle: ButtonFrame,
    right: ButtonFrame,
    modifiers: Modifiers,
    time: f64,
}

pub struct Config {
    pub base: RgbaImage,
    pub monitor: MonitorInfo,
    pub options: CaptureOptions,
    pub standalone: bool,
    pub writer: Writer,
    pub clipboard: Clipboard,
    pub busy: Arc<AtomicBool>,
    pub icons: Icons,
    pub ui_font: FontFamily,
    pub ui_font_medium: FontFamily,
    pub text_font: Option<crate::font::TextFont>,
    pub ocr: Option<OcrClient>,
    pub theme: theme::Theme,
}

impl Overlay {
    /// Largest side of the screenshot texture; bounds the glyph atlas size.
    pub(crate) fn base_max_side(&self) -> usize {
        self.base.width().max(self.base.height())
    }

    pub fn new(ctx: &Context, config: Config) -> Self {
        let (image_w, image_h) = config.base.dimensions();
        let base = color_image(config.base);
        let display = ctx.load_texture(
            "zcap-base",
            ImageData::Color(Arc::clone(&base)),
            TextureOptions::LINEAR,
        );
        Self {
            ctx: ctx.clone(),
            display,
            image_w,
            image_h,
            base,
            blurred: None,
            options: config.options,
            standalone: config.standalone,
            writer: config.writer,
            clipboard: config.clipboard,
            busy: config.busy,
            icons: config.icons,
            icon_cache: super::icons::IconCache::default(),
            theme: config.theme,
            hint_index: strings::random_hint_index(),
            ui_font: config.ui_font,
            ui_font_medium: config.ui_font_medium,
            text_font: config.text_font,
            ocr: config.ocr,
            ocr_text: None,
            ocr_status: None,
            ocr_rx: None,
            toast: None,
            toast_deadline: None,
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
            popover: None,
            window_state: WindowState::default(),
            press_chrome: None,
            last_press: None,
            tooltip: None,
            monitor: config.monitor,
        }
    }

    fn text_editor_id() -> egui::Id {
        egui::Id::unique("zcap-text-editor")
    }

    fn close_text_edit(&mut self) {
        self.text_edit = None;
        self.ctx
            .memory_mut(|memory| memory.surrender_focus(Self::text_editor_id()));
    }

    /// One frame of the overlay. eframe calls this on every repaint.
    pub fn frame(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.update_scale(&ctx);
        self.configure_window(&ctx, frame);
        self.poll_ocr();
        self.expire_toast(&ctx);
        self.rebuild_chrome();
        self.handle_input(&ctx);
        self.rebuild_chrome();
        let painter = ui.painter().clone();
        self.paint(ui, &ctx, &painter);
        self.desired_cursor(&ctx);
    }

    fn update_scale(&mut self, ctx: &Context) {
        let size = ctx.viewport_rect().size();
        self.win_w = size.x.max(1.0);
        self.win_h = size.y.max(1.0);
        self.scale_x = f64::from(self.image_w) as f32 / self.win_w;
        self.scale_y = f64::from(self.image_h) as f32 / self.win_h;
    }

    fn configure_window(&mut self, _ctx: &Context, frame: &mut eframe::Frame) {
        let Some(window) = frame.winit_window() else {
            return;
        };
        self.configure_x11(window);
        self.configure_wayland(window);
    }

    /// On Wayland the window is a normal fullscreen `xdg_toplevel` on the
    /// captured output. eframe may have created it on another output; switch
    /// once to the output the capture came from.
    fn configure_wayland(&mut self, window: &Window) {
        if self.window_state.wayland_ready || !crate::capture::is_wayland() {
            return;
        }
        self.window_state.wayland_ready = true;
        let target = window
            .available_monitors()
            .find(|monitor| {
                monitor.name().is_some_and(|name| name == self.monitor.name)
                    || monitor.position().x == self.monitor.x
                        && monitor.position().y == self.monitor.y
            })
            .or_else(|| window.current_monitor());
        let already =
            window
                .current_monitor()
                .zip(target.as_ref())
                .is_some_and(|(current, target)| {
                    current.name() == target.name() && current.position() == target.position()
                });
        if !already || window.fullscreen().is_none() {
            window.set_fullscreen(Some(Fullscreen::Borderless(target)));
        }
    }

    fn rebuild_chrome(&mut self) {
        let screen_sel = self.screen_selection();
        self.chrome =
            screen_sel.map_or_else(Chrome::default, |selection| self.layout_chrome(selection));
        if self.popover != Some(Popover::ShapeMenu) {
            self.chrome.menu = RectF::default();
        }
        if self.popover != Some(Popover::Palette) {
            self.chrome.palette = RectF::default();
        }
        if self.ocr_text.is_none() && self.ocr_status.is_none() {
            self.chrome.ocr = RectF::default();
        }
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

    fn cursor_style(&self, ctx: &Context, point: Pos2) -> CursorIcon {
        if self.pan_drag.is_some() {
            return CursorIcon::Grabbing;
        }
        let screen = PointF::new(point.x, point.y);
        if self.chrome.contains(screen) {
            return CursorIcon::PointingHand;
        }
        let image = self.to_image(screen);
        if self.text_edit.is_some() || self.tool == Some(Tool::Text) {
            return CursorIcon::Text;
        }
        if let Some(handle) = self.hit_handle(image) {
            return match handle {
                Handle::Top | Handle::Bottom => CursorIcon::ResizeVertical,
                Handle::Left | Handle::Right => CursorIcon::ResizeHorizontal,
                Handle::TopLeft | Handle::BottomRight => CursorIcon::ResizeNwSe,
                Handle::TopRight | Handle::BottomLeft => CursorIcon::ResizeNeSw,
            };
        }
        if let Some(selection) = self.sel
            && selection.normalized().contains(image)
        {
            return if self.tool.is_some() {
                CursorIcon::Crosshair
            } else {
                CursorIcon::Grab
            };
        }
        let _ = ctx;
        CursorIcon::Crosshair
    }

    fn desired_cursor(&self, ctx: &Context) {
        let point = ctx.input(|i| i.pointer.latest_pos());
        if let Some(point) = point {
            ctx.set_cursor_icon(self.cursor_style(ctx, point));
        }
    }

    pub(super) fn selection(&self) -> Option<Selection> {
        self.sel
            .map(Selection::normalized)
            .filter(|s| s.w > 1.0 && s.h > 1.0)
    }

    fn pen_color(&self) -> Color32 {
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
        self.close_text_edit();
        self.popover = None;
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
        let width = self.base.width() as u32;
        let height = self.base.height() as u32;
        let bytes = crate::annotate::mosaic_premultiplied(self.base.as_raw(), width, height, block);
        let pixels = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| Color32::from_rgba_premultiplied(pixel[0], pixel[1], pixel[2], pixel[3]))
            .collect();
        let image = ColorImage::new([width as usize, height as usize], pixels);
        let texture = self.ctx.load_texture(
            "zcap-blur",
            ImageData::Color(Arc::new(image)),
            TextureOptions::LINEAR,
        );
        self.blurred = Some(texture);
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
        let image = crate::annotate::render_crop_premultiplied(
            &self.base,
            sel,
            self.scale_x,
            self.scale_y,
            &self.annotations_for_export(),
            self.text_font.as_deref(),
        );
        let (w, h) = image.dimensions();
        Some((image, w, h))
    }

    pub(super) fn toast(&mut self, text: impl Into<String>, ctx: &Context) {
        self.toast = Some(text.into());
        self.toast_deadline = Some(Instant::now() + std::time::Duration::from_millis(2000));
        ctx.request_repaint_after(std::time::Duration::from_millis(2000));
    }

    fn expire_toast(&mut self, ctx: &Context) {
        let Some(deadline) = self.toast_deadline else {
            return;
        };
        if Instant::now() >= deadline {
            self.toast = None;
            self.toast_deadline = None;
        } else {
            ctx.request_repaint_after(deadline.saturating_duration_since(Instant::now()));
        }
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

    fn close(&mut self, ctx: &Context) {
        self.busy.store(false, Ordering::Relaxed);
        if !self.window_state.removed {
            self.window_state.removed = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        // The response frame is already flushed; the pipe keeps it readable
        // after this process exits.
        std::process::exit(0);
    }

    /// Clipboard owners die with the process on Wayland, so image actions give
    /// the renderer a short window to read the selection first.
    fn close_clipboard(&mut self, ctx: &Context) {
        self.busy.store(false, Ordering::Relaxed);
        if !self.window_state.removed {
            self.window_state.removed = true;
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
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

    pub(super) fn action(&mut self, action: Action, ctx: &Context) {
        match action {
            Action::ForwardText => {
                if let Some(text) = &self.ocr_text {
                    self.writer
                        .send("cap:forwardTextScrs", json!({ "text": text.clone() }));
                    self.close(ctx);
                }
            }
            Action::Cancel => {
                self.writer.send("cap:cancelScrs", json!(null));
                log::info("capture cancelled");
                self.close(ctx);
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
                        self.close_clipboard(ctx);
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
                        self.close(ctx);
                    }
                    Action::Accept => {
                        self.publish_image(image);
                        self.writer.send("cap:acceptScrs", json!(size));
                        log::info(format!("accepted {size}"));
                        self.close_clipboard(ctx);
                    }
                    Action::Copy => {
                        self.publish_image(image);
                        self.writer.send("cap:copyScrs", json!(size));
                        // Electron turns this into `clipboard-change` once it
                        // has seen cap:copyScrs (pe flag).
                        self.writer.send("zalo:changeDataClipboard", json!({}));
                        log::info(format!("copied {size}"));
                        self.close_clipboard(ctx);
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
                        self.window_state.removed = true;
                        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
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
                            self.close(ctx);
                        }
                    }
                    _ => {}
                }
            }
        }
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
                });
            } else {
                self.text_edit = Some(TextEdit {
                    pos: p,
                    text: String::new(),
                    font_size: self.text_size(),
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
        self.ctx
            .memory_mut(|memory| memory.surrender_focus(Self::text_editor_id()));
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

    fn handle_input(&mut self, ctx: &Context) {
        let pointer = PointerInput {
            pos: ctx.input(|input| input.pointer.latest_pos()),
            primary: ctx.input(|input| {
                ButtonFrame::of(
                    input.pointer.button_pressed(PointerButton::Primary),
                    input.pointer.primary_down(),
                    input.pointer.button_released(PointerButton::Primary),
                )
            }),
            middle: ctx.input(|input| {
                ButtonFrame::of(
                    input.pointer.button_pressed(PointerButton::Middle),
                    input.pointer.button_down(PointerButton::Middle),
                    input.pointer.button_released(PointerButton::Middle),
                )
            }),
            right: ctx.input(|input| {
                ButtonFrame::of(
                    input.pointer.button_pressed(PointerButton::Secondary),
                    input.pointer.button_down(PointerButton::Secondary),
                    input.pointer.button_released(PointerButton::Secondary),
                )
            }),
            modifiers: ctx.input(|input| input.modifiers),
            time: ctx.input(|input| input.time),
        };
        let events = ctx.input(|input| input.events.clone());
        let scroll = scroll_delta(&events);
        self.handle_pointer(ctx, pointer);
        self.handle_scroll(scroll, pointer.pos);
        self.handle_events(ctx, events);
    }

    fn handle_pointer(&mut self, ctx: &Context, input: PointerInput) {
        let Some(raw) = input.pos else {
            return;
        };
        let screen = PointF::new(raw.x, raw.y);
        if self.update_pan(raw, input.middle.down()) {
            return;
        }
        let clamped = PointF::new(raw.x.clamp(0.0, self.win_w), raw.y.clamp(0.0, self.win_h));
        self.mouse = self.to_image(clamped);
        if self.update_pen_drag(raw, screen, input.primary.down()) {
            return;
        }
        self.finish_drag_if_released(input.primary.down());
        self.update_drag_phase(clamped, input.modifiers.shift);
        if self.handle_press(ctx, input, raw, screen) {
            return;
        }
        self.handle_release(ctx, input, raw);
    }

    fn update_pan(&mut self, raw: Pos2, middle_down: bool) -> bool {
        let Some((origin, start)) = self.pan_drag else {
            return false;
        };
        if !middle_down {
            self.pan_drag = None;
            return false;
        }
        self.pan = PointF::new(start.x + raw.x - origin.x, start.y + raw.y - origin.y);
        self.clamp_pan();
        true
    }

    fn update_pen_drag(&mut self, raw: Pos2, screen: PointF, primary_down: bool) -> bool {
        if !primary_down
            || !matches!(self.press_chrome, Some(super::toolbar::Hit::Pen(255)))
            || !self.chrome.palette.contains(screen)
        {
            return false;
        }
        let rect = self.chrome.palette.to_rect();
        let (track_x, track_w, _) = super::toolbar::pen_geometry(rect);
        self.stroke = super::toolbar::stroke_at(raw.x, track_x, track_w);
        true
    }

    fn finish_drag_if_released(&mut self, primary_down: bool) {
        if primary_down
            || !matches!(
                self.phase,
                Phase::Selecting | Phase::Drawing | Phase::Moving | Phase::Resizing
            )
        {
            return;
        }
        self.finish_drag();
    }

    fn update_drag_phase(&mut self, clamped: PointF, shift: bool) {
        match self.phase {
            Phase::Selecting => {
                let p = self.to_image(clamped);
                self.sel = Some(Selection {
                    x: self.drag_origin.x,
                    y: self.drag_origin.y,
                    w: p.x - self.drag_origin.x,
                    h: p.y - self.drag_origin.y,
                });
            }
            Phase::Moving => {
                let p = self.to_image(clamped);
                let dx = p.x - self.drag_origin.x;
                let dy = p.y - self.drag_origin.y;
                let extent = self.image_extent();
                let mut sel = self.drag_sel;
                sel.x = (sel.x + dx).clamp(0.0, (extent.x - sel.w).max(0.0));
                sel.y = (sel.y + dy).clamp(0.0, (extent.y - sel.h).max(0.0));
                self.sel = Some(sel);
            }
            Phase::Resizing => {
                let p = self.to_image(clamped);
                self.resize(p);
            }
            Phase::Drawing => {
                let p = self.to_image(clamped);
                if let Some(draft) = &mut self.draft {
                    let constrained = if shift {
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
    }

    fn handle_press(
        &mut self,
        ctx: &Context,
        input: PointerInput,
        raw: Pos2,
        screen: PointF,
    ) -> bool {
        if input.middle.pressed() && !self.chrome.contains(screen) {
            self.pan_drag = Some((screen, self.pan));
            return true;
        }
        if input.right.pressed() {
            self.handle_right_press(ctx, screen);
            return true;
        }
        if input.primary.pressed() {
            self.handle_primary_press(ctx, input, raw, screen);
            return true;
        }
        false
    }

    fn handle_right_press(&mut self, ctx: &Context, screen: PointF) {
        if self.chrome.contains(screen) {
            return;
        }
        if self.close_ocr_outside(screen) || self.close_popover() {
            return;
        }
        if self.draft.is_some() {
            self.draft = None;
            self.phase = Phase::Selected;
        } else if self.text_edit.is_some() {
            self.text_edit = None;
            self.phase = Phase::Selected;
        } else {
            self.action(Action::Cancel, ctx);
        }
    }

    fn handle_primary_press(
        &mut self,
        ctx: &Context,
        input: PointerInput,
        raw: Pos2,
        screen: PointF,
    ) {
        if self.chrome.contains(screen) {
            let hit = self.hit_test(ctx, raw);
            self.press_chrome = hit.map(|hit| match hit {
                super::toolbar::Hit::Pen(_) => super::toolbar::Hit::Pen(255),
                other => other,
            });
            if let Some(super::toolbar::Hit::Pen(index)) = hit {
                if index == 255 {
                    let rect = self.chrome.palette.to_rect();
                    let (track_x, track_w, _) = super::toolbar::pen_geometry(rect);
                    self.stroke = super::toolbar::stroke_at(raw.x, track_x, track_w);
                } else {
                    self.stroke = [2.0, 4.0, 8.0][index as usize];
                }
            }
            return;
        }
        // The reference toolkit used 400 ms and 5 px per axis on Linux.
        let double = self.last_press.is_some_and(|(previous, position)| {
            input.time - previous <= 0.4
                && (position.x - raw.x).abs() <= 5.0
                && (position.y - raw.y).abs() <= 5.0
        });
        self.last_press = Some((input.time, raw));
        if self.close_ocr_outside(screen) || self.close_popover() {
            return;
        }
        if self
            .text_editor_rect()
            .is_some_and(|rect| rect.contains(raw))
        {
            // Let the focused TextEdit place its caret instead of committing.
            return;
        }
        let p = self.to_image(screen);
        self.mouse = p;
        if self.text_edit.is_some() {
            self.commit_text();
        }
        if double && self.selection().is_some() {
            if self.options.host.accept {
                self.action(Action::Accept, ctx);
            }
            return;
        }
        self.start_press(p);
    }

    fn start_press(&mut self, p: PointF) {
        if let Some(selection) = self.sel {
            if let Some(handle) = self.hit_handle(p) {
                self.handle = Some(handle);
                self.drag_sel = selection.normalized();
                self.phase = Phase::Resizing;
                return;
            }
            if self.tool.is_none() && selection.normalized().contains(p) {
                self.drag_origin = p;
                self.drag_sel = selection.normalized();
                self.phase = Phase::Moving;
                return;
            }
            if self.tool.is_some() && selection.normalized().contains(p) {
                self.begin_draw(p);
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
        self.close_text_edit();
        self.ocr_text = None;
        self.ocr_status = None;
    }

    fn close_ocr_outside(&mut self, screen: PointF) -> bool {
        if (self.ocr_text.is_none() && self.ocr_status.is_none())
            || self.chrome.ocr.contains(screen)
        {
            return false;
        }
        self.ocr_text = None;
        self.ocr_status = None;
        true
    }

    fn close_popover(&mut self) -> bool {
        if self.popover.is_none() {
            return false;
        }
        self.popover = None;
        true
    }

    fn handle_release(&mut self, ctx: &Context, input: PointerInput, raw: Pos2) {
        if input.middle.released() {
            self.pan_drag = None;
        }
        if !input.primary.released() {
            return;
        }
        if let Some(hit) = self.press_chrome.take() {
            if self.hit_test(ctx, raw) == Some(hit) {
                self.execute_hit(hit, ctx);
            }
        } else {
            self.finish_drag();
        }
    }

    fn handle_scroll(&mut self, scroll: f32, pointer: Option<Pos2>) {
        if scroll.abs() < 0.01 {
            return;
        }
        let Some(point) = pointer else {
            return;
        };
        self.zoom_by((scroll * 0.0015).exp(), PointF::new(point.x, point.y));
    }

    fn handle_events(&mut self, ctx: &Context, events: Vec<Event>) {
        for event in events {
            if let Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            {
                self.on_key(key, modifiers, ctx);
            }
        }
    }

    fn on_key(&mut self, key: Key, modifiers: Modifiers, ctx: &Context) {
        if self.text_edit.is_some() {
            if key == Key::Escape {
                self.close_text_edit();
                self.phase = Phase::Selected;
            }
            // Backspace, arrows, selection, clipboard, Enter and IME
            // composition belong to the focused egui TextEdit widget.
            return;
        }
        let Some(key) = key_name(key) else {
            return;
        };
        let Some(action) = shortcuts::resolve(key, modifiers, self.options.host.accept) else {
            return;
        };
        match action {
            shortcuts::KeyAction::Escape => {
                if self.popover.is_some() {
                    self.popover = None;
                } else if self.ocr_text.is_some() || self.ocr_status.is_some() {
                    self.ocr_text = None;
                    self.ocr_status = None;
                } else if self.draft.is_some() {
                    self.draft = None;
                    self.phase = Phase::Selected;
                } else {
                    self.action(Action::Cancel, ctx);
                }
            }
            shortcuts::KeyAction::Accept => self.action(Action::Accept, ctx),
            shortcuts::KeyAction::Copy => self.action(Action::Copy, ctx),
            shortcuts::KeyAction::Save => self.action(Action::Save, ctx),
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

    fn screen_selection(&self) -> Option<Selection> {
        let selection = self.sel?.normalized();
        Some(Selection {
            x: selection.x * self.zoom + self.pan.x,
            y: selection.y * self.zoom + self.pan.y,
            w: selection.w * self.zoom,
            h: selection.h * self.zoom,
        })
    }

    fn paint(&mut self, ui: &mut egui::Ui, ctx: &Context, painter: &Painter) {
        let screen_sel = self.screen_selection();
        self.paint_canvas(painter);
        self.paint_selection(painter, screen_sel);
        self.paint_text_layers(painter);
        self.paint_text_editor(ui);
        self.paint_chrome(ctx, painter, screen_sel);
        self.paint_loupe(ctx, painter);
        self.paint_hover_tooltip(ctx, painter);
    }

    fn paint_canvas(&self, painter: &Painter) {
        painter.rect_filled(
            Rect::from_min_size(Pos2::ZERO, vec2(self.win_w, self.win_h)),
            0.0,
            theme::BLACK,
        );
        let image_rect = Rect::from_min_size(
            pos2(self.pan.x, self.pan.y),
            vec2(self.win_w * self.zoom, self.win_h * self.zoom),
        );
        painter.image(
            self.display.id(),
            image_rect,
            Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        for annotation in &self.annotations {
            self.paint_annotation(painter, annotation, image_rect);
        }
        if let Some(draft) = &self.draft {
            self.paint_annotation(painter, draft, image_rect);
        }
    }

    fn paint_selection(&self, painter: &Painter, screen_sel: Option<Selection>) {
        let Some(sel) = screen_sel else {
            // Before the first drag the whole screen looks like the
            // outside of a selection; the drag reveals the sharp area.
            paint_quad(painter, 0.0, 0.0, self.win_w, self.win_h, theme::DIM);
            return;
        };
        paint_quad(painter, 0.0, 0.0, self.win_w, sel.y, theme::DIM);
        paint_quad(
            painter,
            0.0,
            sel.bottom(),
            self.win_w,
            self.win_h - sel.bottom(),
            theme::DIM,
        );
        paint_quad(painter, 0.0, sel.y, sel.x, sel.h, theme::DIM);
        paint_quad(
            painter,
            sel.right(),
            sel.y,
            self.win_w - sel.right(),
            sel.h,
            theme::DIM,
        );

        let border = if self.phase == Phase::Moving {
            theme::MOVE_BORDER
        } else {
            theme::ACCENT
        };
        let width = if self.phase == Phase::Moving {
            1.0
        } else {
            2.0
        };
        paint_dashed_rect(
            painter,
            RectF::new(sel.x, sel.y, sel.w, sel.h),
            border,
            width,
            4.0,
            3.0,
        );
        for (x, y) in selection_handles(sel) {
            painter.circle_filled(pos2(x, y), 4.0, theme::ACCENT);
        }
    }

    fn paint_chrome(&mut self, ctx: &Context, painter: &Painter, screen_sel: Option<Selection>) {
        if screen_sel.is_some() && self.phase != Phase::Selecting {
            self.paint_toolbar(ctx, painter);
            self.paint_action_bar(ctx, painter);
            if self.popover == Some(Popover::ShapeMenu) {
                self.paint_shape_menu(ctx, painter);
            }
            if self.popover == Some(Popover::Palette) {
                self.paint_palette(ctx, painter);
            }
        }
        if self.sel.is_some() && (self.ocr_text.is_some() || self.ocr_status.is_some()) {
            self.paint_ocr_panel(ctx, painter);
        }
        if self.sel.is_none() && self.phase == Phase::Idle {
            self.paint_hint(painter);
        }
        if let Some(toast) = self.toast.clone() {
            self.paint_toast(painter, &toast);
        }
    }

    fn paint_loupe(&mut self, ctx: &Context, painter: &Painter) {
        if !matches!(self.phase, Phase::Selecting | Phase::Resizing) {
            return;
        }
        loupe::Loupe {
            base: &self.base,
            image: PointF::new(self.mouse.x * self.scale_x, self.mouse.y * self.scale_y),
            screen: self.to_screen(self.mouse),
            win_w: self.win_w,
            win_h: self.win_h,
            icons: &self.icons,
            ui_font: &self.ui_font,
        }
        .paint(painter, ctx, &mut self.icon_cache);
    }

    fn paint_hover_tooltip(&mut self, ctx: &Context, painter: &Painter) {
        let pointer = self.mouse_screen_point();
        self.tooltip = if self.win_rect().contains(pointer) {
            self.hit_test(ctx, pointer)
                .and_then(|hit| self.tip_for(hit))
        } else {
            None
        };
        self.paint_tooltip(painter);
    }

    fn paint_annotation(&self, painter: &Painter, annotation: &Annotation, image_rect: Rect) {
        let annotation = transform_annotation(annotation, self.zoom, self.pan);
        match annotation.tool {
            Tool::Mosaic => self.paint_mosaic(painter, &annotation, image_rect),
            Tool::Text => {}
            _ => paint_shape_annotation(painter, &annotation),
        }
    }

    fn paint_mosaic(&self, painter: &Painter, annotation: &Annotation, image_rect: Rect) {
        if let Some(blur) = &self.blurred {
            let area = transform_annotation_rect(annotation);
            let visible = area.intersect(image_rect);
            if visible.width() <= 0.5 || visible.height() <= 0.5 {
                return;
            }
            let width = image_rect.width();
            let height = image_rect.height();
            let uv = Rect::from_min_max(
                pos2(
                    (visible.left() - image_rect.left()) / width,
                    (visible.top() - image_rect.top()) / height,
                ),
                pos2(
                    (visible.right() - image_rect.left()) / width,
                    (visible.bottom() - image_rect.top()) / height,
                ),
            );
            painter.image(blur.id(), visible, uv, Color32::WHITE);
            return;
        }
        let x = annotation.start.x.min(annotation.end.x);
        let y = annotation.start.y.min(annotation.end.y);
        let w = (annotation.end.x - annotation.start.x).abs();
        let h = (annotation.end.y - annotation.start.y).abs();
        paint_quad(
            painter,
            x,
            y,
            w,
            h,
            Color32::from_rgba_unmultiplied_const(0, 0, 0, 89),
        );
        let block = 8.0;
        let mut by = y;
        while by < y + h {
            let mut bx = x;
            while bx < x + w {
                let points = vec![
                    pos2(bx, by),
                    pos2((bx + block).min(x + w), by),
                    pos2((bx + block).min(x + w), (by + block).min(y + h)),
                    pos2(bx, (by + block).min(y + h)),
                    pos2(bx, by),
                ];
                painter.add(Shape::line(
                    points,
                    Stroke::new(
                        1.0,
                        Color32::from_rgba_unmultiplied_const(255, 255, 255, 15),
                    ),
                ));
                bx += block;
            }
            by += block;
        }
    }

    fn paint_text_layers(&mut self, painter: &Painter) {
        for annotation in &self.annotations {
            if annotation.tool == Tool::Text && !annotation.text.is_empty() {
                let position = self.to_screen(annotation.start);
                let galley = painter.layout_no_wrap(
                    annotation.text.clone(),
                    FontId::new(annotation.font_size * self.zoom, self.ui_font.clone()),
                    color32_from(annotation.color),
                );
                let pad = vec2(2.0 * self.zoom, 1.0 * self.zoom);
                let bg = Rect::from_min_size(
                    pos2(position.x - pad.x, position.y - pad.y),
                    galley.size() + pad * 2.0,
                );
                painter.rect_filled(bg, 0.0, theme::TEXT_BG);
                painter.galley(
                    pos2(position.x, position.y),
                    galley,
                    color32_from(annotation.color),
                );
            }
        }
    }

    fn text_editor_rect(&self) -> Option<Rect> {
        let edit = self.text_edit.as_ref()?;
        let position = self.to_screen(edit.pos);
        let font_size = edit.font_size * self.zoom;
        let width = ((usize_as_f32(edit.text.chars().count()) + 1.0) * edit.font_size * 0.62 + 8.0)
            .max(24.0);
        let height = (font_size * 1.5 + 4.0).max(18.0);
        Some(Rect::from_min_size(
            pos2(position.x - 2.0, position.y - 2.0),
            vec2(width, height),
        ))
    }

    fn paint_text_editor(&mut self, ui: &mut egui::Ui) {
        let Some(border) = self.text_editor_rect() else {
            return;
        };
        ui.painter().rect_stroke(
            border,
            0.0,
            Stroke::new(1.0, theme::WHITE),
            StrokeKind::Inside,
        );
        let inner = Rect::from_min_max(border.min + vec2(2.0, 1.0), border.max - vec2(2.0, 1.0));
        let color = self.pen_color();
        let family = self.ui_font.clone();
        let Some(edit) = self.text_edit.as_mut() else {
            return;
        };
        let id = Self::text_editor_id();
        if !ui.ctx().memory(|memory| memory.has_focus(id)) {
            ui.ctx().memory_mut(|memory| memory.request_focus(id));
        }
        let font_size = edit.font_size * self.zoom;
        let response = ui.put(
            inner,
            EguiTextEdit::singleline(&mut edit.text)
                .id(id)
                .frame(Frame::NONE)
                .margin(Margin::symmetric(3, 1))
                .font(FontId::new(font_size, family))
                .text_color(color)
                .desired_width((inner.width() - 6.0).max(1.0))
                .lock_focus(true),
        );
        if response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
            self.commit_text();
            ui.ctx().request_repaint();
        }
    }

    fn win_rect(&self) -> Rect {
        Rect::from_min_size(Pos2::ZERO, vec2(self.win_w, self.win_h))
    }

    fn mouse_screen_point(&self) -> Pos2 {
        let screen = self.to_screen(self.mouse);
        pos2(screen.x, screen.y)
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
}

fn selection_handles(sel: Selection) -> [(f32, f32); 8] {
    [
        (sel.x, sel.y),
        (sel.x + sel.w / 2.0, sel.y),
        (sel.right(), sel.y),
        (sel.right(), sel.y + sel.h / 2.0),
        (sel.right(), sel.bottom()),
        (sel.x + sel.w / 2.0, sel.bottom()),
        (sel.x, sel.bottom()),
        (sel.x, sel.y + sel.h / 2.0),
    ]
}

fn paint_shape_annotation(painter: &Painter, annotation: &Annotation) {
    let color = color32_from(annotation.color);
    let width = annotation.width.max(1.0);
    let start = pos2(annotation.start.x, annotation.start.y);
    let end = pos2(annotation.end.x, annotation.end.y);
    let stroke = Stroke::new(width, color);
    match annotation.tool {
        Tool::Rect => {
            let points = vec![
                start,
                pos2(end.x, start.y),
                end,
                pos2(start.x, end.y),
                start,
            ];
            painter.add(Shape::line(points, stroke));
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
                points.push(pos2(cx + rx * angle.cos(), cy + ry * angle.sin()));
            }
            painter.add(Shape::line(points, stroke));
        }
        Tool::Line => {
            painter.line_segment([start, end], stroke);
        }
        Tool::Arrow => {
            painter.line_segment([start, end], stroke);
            let angle = (annotation.end.y - annotation.start.y)
                .atan2(annotation.end.x - annotation.start.x);
            let len = (annotation.width.max(4.0) * 3.5).max(10.0);
            for delta in [angle + 0.55, angle - 0.55] {
                let tip = pos2(
                    annotation.end.x - len * delta.cos(),
                    annotation.end.y - len * delta.sin(),
                );
                painter.line_segment([end, tip], stroke);
            }
        }
        Tool::Doodle => {
            let points: Vec<_> = annotation.points.iter().map(|p| pos2(p.x, p.y)).collect();
            if points.len() >= 2 {
                painter.add(Shape::line(points, stroke));
            }
        }
        Tool::Mosaic | Tool::Text => {}
    }
}

fn color_image(image: RgbaImage) -> Arc<ColorImage> {
    let (width, height) = image.dimensions();
    let mut raw = image.into_raw();
    if raw
        .as_slice()
        .as_chunks::<4>()
        .0
        .iter()
        .any(|pixel| pixel[3] != 255)
    {
        premultiply(&mut raw);
    }
    let pixels = raw
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| Color32::from_rgba_premultiplied(pixel[0], pixel[1], pixel[2], pixel[3]))
        .collect();
    Arc::new(ColorImage::new([width as usize, height as usize], pixels))
}

fn premultiply(raw: &mut [u8]) {
    for pixel in raw.as_chunks_mut::<4>().0 {
        let alpha = u32::from(pixel[3]);
        if alpha != 255 {
            pixel[0] = (u32::from(pixel[0]) * alpha / 255) as u8;
            pixel[1] = (u32::from(pixel[1]) * alpha / 255) as u8;
            pixel[2] = (u32::from(pixel[2]) * alpha / 255) as u8;
        }
    }
}

fn usize_as_f32(value: usize) -> f32 {
    u32::try_from(value).map_or(f32::MAX, |value| f64::from(value) as f32)
}

/// Scroll distance in points, using the reference toolkit's 24 px per wheel
/// line so a notch zooms by the same factor.
fn scroll_delta(events: &[Event]) -> f32 {
    let mut total = 0.0;
    for event in events {
        if let Event::MouseWheel { unit, delta, .. } = event {
            total += match unit {
                egui::MouseWheelUnit::Line => delta.y * 24.0,
                egui::MouseWheelUnit::Point => delta.y,
                egui::MouseWheelUnit::Page => delta.y * 24.0 * 10.0,
            };
        }
    }
    total
}

fn key_name(key: Key) -> Option<&'static str> {
    Some(match key {
        Key::Escape => "escape",
        Key::Enter => "enter",
        Key::Backspace => "backspace",
        Key::Delete => "delete",
        Key::ArrowLeft => "arrowleft",
        Key::ArrowRight => "arrowright",
        Key::ArrowUp => "arrowup",
        Key::ArrowDown => "arrowdown",
        Key::Z => "z",
        Key::Y => "y",
        Key::C => "c",
        Key::S => "s",
        Key::A => "a",
        Key::B => "b",
        Key::D => "d",
        Key::R => "r",
        Key::T => "t",
        Key::Plus => "+",
        Key::Equals => "=",
        Key::Minus => "-",
        _ => return None,
    })
}

fn text_contains(annotation: &Annotation, p: PointF) -> bool {
    let width = usize_as_f32(annotation.text.chars().count()) * annotation.font_size * 0.6;
    let height = annotation.font_size * 1.3;
    p.x >= annotation.start.x
        && p.x <= annotation.start.x + width
        && p.y >= annotation.start.y
        && p.y <= annotation.start.y + height
}

fn paint_quad(painter: &Painter, x: f32, y: f32, w: f32, h: f32, color: Color32) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    painter.rect_filled(Rect::from_min_size(pos2(x, y), vec2(w, h)), 0.0, color);
}

fn paint_dashed_rect(
    painter: &Painter,
    rect: RectF,
    color: Color32,
    width: f32,
    dash: f32,
    gap: f32,
) {
    let RectF { x, y, w, h } = rect;
    let stroke = Stroke::new(width, color);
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
            painter.line_segment(
                [
                    pos2(x0 + ux * offset, y0 + uy * offset),
                    pos2(x0 + ux * end, y0 + uy * end),
                ],
                stroke,
            );
            offset += dash + gap;
        }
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

fn transform_annotation_rect(annotation: &Annotation) -> Rect {
    let x0 = annotation.start.x.min(annotation.end.x);
    let y0 = annotation.start.y.min(annotation.end.y);
    Rect::from_min_max(
        pos2(x0, y0),
        pos2(
            annotation.start.x.max(annotation.end.x),
            annotation.start.y.max(annotation.end.y),
        ),
    )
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
