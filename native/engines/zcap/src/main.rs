//! zcap: native Linux replacement for `ZaloCap`.
//!
//! Zalo spawns the helper with `zalo2017 <log-dir>` and speaks newline JSON on
//! stdin with framed JSON replies on stdout. The overlay is rendered by egui
//! (eframe/glow); capture and clipboard are native, with no external
//! screenshot tool.

mod annotate;
mod assets;
mod capture;
mod clipboard;
mod filetransfer;
mod font;
mod log;
mod ocr;
mod os_events;
mod protocol;
mod runtime;
mod save;
mod session;
mod ui;

use std::{
    borrow::Cow,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::Context;
use eframe::egui::{self, FontData, FontDefinitions, FontFamily, IconData, ViewportCommand};
use image::RgbaImage;

use crate::{
    capture::MonitorInfo,
    clipboard::Clipboard,
    protocol::Writer,
    session::UiCommand,
    ui::{CaptureOptions, Config, Overlay},
};

/// Wayland picks a window's icon and application name from its app id, by
/// looking up `<app id>.desktop`; it ignores the window icon option. Reusing
/// Zalo's own app id is therefore what makes the overlay inherit Zalo's icon.
fn app_id() -> Cow<'static, str> {
    match std::env::var("FLATPAK_ID") {
        Ok(id) if !id.is_empty() => Cow::Owned(id),
        _ => Cow::Borrowed("zalo"),
    }
}

/// Window title shown by the compositor. The app id stays Zalo's, because
/// Wayland takes the icon from `<app id>.desktop`, not from the title.
const APP_NAME: &str = "ZaloCap";

fn main() {
    if let Err(error) = run() {
        log::error(format!("{error:#}"));
        eprintln!("zcap: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!(
            "zcap — native Zalo screenshot helper\n\
             \n\
             Run: zcap zalo2017 <log-dir>   (Zalo's helper protocol on stdin/stdout)\n\
             Check: zcap --selftest"
        );
        return Ok(());
    }

    let log_dir = (args.first().is_some_and(|arg| arg == "zalo2017"))
        .then(|| args.get(1).cloned())
        .flatten()
        .map(PathBuf::from);
    log::init(log_dir);
    log::info(format!("zcap starting, args={args:?}"));

    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."));
    if let Some(position) = args.iter().position(|arg| arg == "--ocr") {
        let path = args
            .get(position + 1)
            .context("--ocr needs an image path")?;
        let client = ocr::OcrClient::discover(&exe_dir).context("zocr-host not found")?;
        let image = image::open(path).context("open OCR input")?.to_rgba8();
        println!("{}", client.recognize(&image)?);
        return Ok(());
    }

    if let Some(position) = args.iter().position(|arg| arg == "--filetransfer") {
        let key = args
            .get(position + 1)
            .context("--filetransfer needs a key")?;
        let files = filetransfer::retrieve(key)?;
        println!("{}", serde_json::to_string(&files)?);
        return Ok(());
    }

    if let Some(position) = args.iter().position(|arg| arg == "--save-portal") {
        let temp = args
            .get(position + 1)
            .context("--save-portal needs an image path")?;
        let writer = Writer::stdout();
        let selected = save::ask_save_path(&save::default_save_path());
        let result = match selected {
            Ok(Some(path)) => std::fs::copy(temp, &path)
                .map(|_| Some(path))
                .map_err(|error| error.to_string()),
            Ok(None) => Ok(None),
            Err(error) => Err(error.to_string()),
        };
        let _ = std::fs::remove_file(temp);
        match result {
            Ok(Some(path)) => {
                writer.send(
                    "cap:saveScrs",
                    serde_json::json!(path.to_string_lossy().into_owned()),
                );
            }
            Ok(None) => writer.send("cap:cancelScrs", serde_json::json!(null)),
            Err(error) => {
                log::warn(format!("save portal failed: {error}"));
                writer.send("cap:cancelScrs", serde_json::json!(null));
            }
        }
        return Ok(());
    }

    if let Some(position) = args.iter().position(|arg| arg == "--overlay") {
        let dir = args
            .get(position + 1)
            .context("--overlay needs a directory")?;
        return run_overlay(Path::new(dir));
    }

    if args.iter().any(|arg| arg == "--selftest") {
        let icons = ui::icons::Icons::discover(&exe_dir);
        let text = font::load_text_font(&exe_dir);
        return selftest(icons.path("rectangle").is_some(), text.as_deref());
    }

    run_helper(&exe_dir);
    Ok(())
}

/// Run the helper until it is idle again. egui is not initialised here, so a
/// helper that only reads clipboard data stays small; the first capture starts
/// the event loop and preloads assets while the screenshot is being taken.
fn run_helper(exe_dir: &Path) {
    let writer = Writer::stdout();
    let clipboard = Clipboard::spawn();
    let busy = Arc::new(AtomicBool::new(false));
    let (ui_tx, ui_rx) = async_channel::unbounded();
    let ocr = Arc::new(std::sync::Mutex::new(session::OcrAvailability::default()));
    session::spawn_reader(
        writer.clone(),
        clipboard.clone(),
        ui_tx,
        busy.clone(),
        ocr.clone(),
    );
    let Ok(first) = ui_rx.recv_blocking() else {
        return;
    };
    if matches!(first, UiCommand::Quit) {
        return;
    }
    run_ui(exe_dir, writer, clipboard, busy, ui_rx, first);
}

struct Preloaded {
    icons: ui::icons::Icons,
    fonts: Vec<Vec<u8>>,
    text_font: Option<font::TextFont>,
    ocr_client: Option<ocr::OcrClient>,
    window_icon: Option<Arc<RgbaImage>>,
    theme: ui::theme::Theme,
}

fn preload_assets(exe_dir: &Path) -> Preloaded {
    let icons = ui::icons::Icons::discover(exe_dir);
    let (fonts, text_font) = font::load_overlay_fonts(exe_dir);
    let ocr_client = ocr::OcrClient::discover(exe_dir);
    // Wayland takes the window icon from the app id's .desktop file and ignores
    // the pixel icon, so only X11 needs the ICO decoded.
    let window_icon = if capture::is_wayland() {
        None
    } else {
        load_window_icon(exe_dir)
    };
    let theme = ui::theme::Theme::dark();
    Preloaded {
        icons,
        fonts,
        text_font,
        ocr_client,
        window_icon,
        theme,
    }
}

/// Start egui when the first overlay is shown. Clipboard-only helpers
/// never load the GPU drivers, fonts or the icon set. Asset loading runs on a
/// side thread while the capture is being taken.
fn run_ui(
    exe_dir: &Path,
    writer: Writer,
    clipboard: Clipboard,
    busy: Arc<AtomicBool>,
    ui_rx: async_channel::Receiver<UiCommand>,
    first: UiCommand,
) {
    os_events::spawn(writer.clone());
    let preload_dir = exe_dir.to_path_buf();
    let preload = std::thread::Builder::new()
        .name("zcap-preload".into())
        .spawn(move || preload_assets(&preload_dir))
        .ok();
    let fallback_dir = exe_dir.to_path_buf();

    let mut command = first;
    let (base, monitor, options) = loop {
        match command {
            UiCommand::Prepare => match ui_rx.recv_blocking() {
                Ok(next) => command = next,
                Err(_) => return,
            },
            UiCommand::Quit => return,
            UiCommand::Show {
                base,
                monitor,
                options,
            } => break (base, monitor, options),
        }
    };

    let preloaded = preload
        .and_then(|handle| handle.join().ok())
        .unwrap_or_else(|| preload_assets(&fallback_dir));

    let quit = Arc::new(AtomicBool::new(false));
    let fail_writer = writer.clone();
    let fail_busy = busy.clone();
    let Preloaded {
        icons,
        fonts,
        text_font,
        ocr_client,
        window_icon,
        theme,
    } = preloaded;
    let ui_font = theme_font_regular(&fonts);
    let ui_font_medium = theme_font_medium(&fonts);
    let config = Config {
        base,
        monitor,
        options,
        standalone: false,
        writer,
        clipboard,
        busy,
        icons,
        ui_font,
        ui_font_medium,
        text_font,
        ocr: ocr_client,
        theme,
    };

    if let Err(error) = run_window(window_icon.as_deref(), fonts, Some((ui_rx, quit)), config) {
        log::error(format!("open overlay failed: {error:#}"));
        fail_writer.send("cap:cancelScrs", serde_json::json!(null));
        fail_busy.store(false, Ordering::Relaxed);
    }
}

fn theme_font_regular(fonts: &[Vec<u8>]) -> FontFamily {
    if fonts.is_empty() {
        FontFamily::Proportional
    } else {
        ui::theme::regular()
    }
}

fn theme_font_medium(fonts: &[Vec<u8>]) -> FontFamily {
    if fonts.is_empty() {
        FontFamily::Proportional
    } else {
        ui::theme::medium()
    }
}

/// Register the bundled faces. The regular family keeps Segoe UI Text first;
/// the medium family puts the Semibold face first, which is the medium weight
/// the reference overlay used.
fn install_fonts(ctx: &egui::Context, fonts: Vec<Vec<u8>>) {
    if fonts.is_empty() {
        return;
    }
    // Empty definitions avoid egui's default Ubuntu/emoji faces: this overlay
    // only renders the two bundled Segoe UI faces.
    let mut definitions = FontDefinitions::empty();
    let mut names = Vec::with_capacity(fonts.len());
    for (index, bytes) in fonts.into_iter().enumerate() {
        let name = format!("zcap-ui-face-{index}");
        definitions
            .font_data
            .insert(name.clone(), Arc::new(FontData::from_owned(bytes)));
        names.push(name);
    }
    definitions.families.insert(
        FontFamily::Name(ui::theme::UI_FONT_REGULAR.into()),
        names.clone(),
    );
    definitions
        .families
        .insert(FontFamily::Proportional, names.clone());
    definitions
        .families
        .insert(FontFamily::Monospace, names.clone());
    let mut medium = names;
    if medium.len() > 1 {
        medium.rotate_left(1);
    }
    definitions
        .families
        .insert(FontFamily::Name(ui::theme::UI_FONT_MEDIUM.into()), medium);
    ctx.set_fonts(definitions);
}

/// Run the eframe event loop with the overlay. `lifecycle` is the stdin command
/// receiver plus the quit flag used by helper mode.
fn run_window(
    icon: Option<&RgbaImage>,
    fonts: Vec<Vec<u8>>,
    lifecycle: Option<(async_channel::Receiver<UiCommand>, Arc<AtomicBool>)>,
    config: Config,
) -> anyhow::Result<()> {
    let monitor = config.monitor.clone();
    let viewport = overlay_viewport(&monitor, icon);
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        centered: false,
        persist_window: false,
        ..Default::default()
    };
    let opened_at = Instant::now();
    let fonts_for_creator = fonts;
    eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| {
            install_fonts(&cc.egui_ctx, fonts_for_creator);
            log::info(format!(
                "overlay window opened in {:?}",
                opened_at.elapsed()
            ));
            let quit = lifecycle.as_ref().map_or_else(
                || Arc::new(AtomicBool::new(false)),
                |(_, quit)| quit.clone(),
            );
            if let Some((ui_rx, _)) = lifecycle {
                let ctx = cc.egui_ctx.clone();
                let quit = quit.clone();
                std::thread::Builder::new()
                    .name("zcap-ui-commands".into())
                    .spawn(move || {
                        while let Ok(command) = ui_rx.recv_blocking() {
                            if matches!(command, UiCommand::Quit) {
                                break;
                            }
                        }
                        quit.store(true, Ordering::Relaxed);
                        ctx.request_repaint();
                    })
                    .ok();
            }
            let overlay = Overlay::new(&cc.egui_ctx, config);
            Ok(Box::new(OverlayApp { overlay, quit }) as Box<dyn eframe::App>)
        }),
    )
    .map_err(|error| anyhow::anyhow!("{error}"))
}

struct OverlayApp {
    overlay: Overlay,
    quit: Arc<AtomicBool>,
}

impl eframe::App for OverlayApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 1.0]
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        // eframe advertises GL_MAX_TEXTURE_SIZE, so egui builds a 16k-wide glyph
        // atlas (64 MiB per 1024 rows). Keep it near the screenshot size instead.
        let cap = self
            .overlay
            .base_max_side()
            .max(1024)
            .next_power_of_two()
            .min(16 * 1024);
        raw_input.max_texture_side =
            Some(raw_input.max_texture_side.map_or(cap, |side| side.min(cap)));
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if self.quit.load(Ordering::Relaxed) {
            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        self.overlay.frame(ui, frame);
    }
}

fn run_overlay(dir: &Path) -> anyhow::Result<()> {
    if let Ok(parent) = std::env::var("ZCAP_PARENT_PID") {
        std::thread::spawn(move || {
            let path = format!("/proc/{parent}");
            while std::path::Path::new(&path).exists() {
                std::thread::sleep(Duration::from_millis(500));
            }
            std::process::exit(0);
        });
    }

    let meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("meta.json")).context("read overlay meta")?)
            .context("parse overlay meta")?;
    let monitor: MonitorInfo =
        serde_json::from_value(meta.get("monitor").cloned().context("overlay monitor")?)?;
    let options: CaptureOptions =
        serde_json::from_value(meta.get("options").cloned().context("overlay options")?)?;
    let base = image::open(dir.join("base.png"))
        .context("open overlay image")?
        .to_rgba8();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."));
    let preloaded = preload_assets(&exe_dir);
    let writer = Writer::stdout();
    let clipboard = Clipboard::spawn();
    let busy = Arc::new(AtomicBool::new(false));
    let fail_writer = writer.clone();
    let fail_busy = busy.clone();
    let config = Config {
        base,
        monitor: monitor.clone(),
        options,
        standalone: true,
        writer,
        clipboard,
        busy,
        icons: preloaded.icons,
        ui_font: theme_font_regular(&preloaded.fonts),
        ui_font_medium: theme_font_medium(&preloaded.fonts),
        text_font: preloaded.text_font,
        ocr: preloaded.ocr_client,
        theme: preloaded.theme,
    };
    let result = run_window(
        preloaded.window_icon.as_deref(),
        preloaded.fonts,
        None,
        config,
    );
    if result.is_err() {
        fail_writer.send("cap:cancelScrs", serde_json::json!(null));
        fail_busy.store(false, Ordering::Relaxed);
    }
    result
}

fn load_window_icon(exe_dir: &Path) -> Option<Arc<RgbaImage>> {
    let path = assets::window_icon(exe_dir)?;
    match image::open(&path) {
        Ok(icon) => Some(Arc::new(icon.to_rgba8())),
        Err(error) => {
            log::warn(format!(
                "load window icon {} failed: {error}",
                path.display()
            ));
            None
        }
    }
}

fn overlay_viewport(monitor: &MonitorInfo, icon: Option<&RgbaImage>) -> egui::ViewportBuilder {
    let viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_app_id(app_id().into_owned())
        .with_position(egui::pos2(
            f64::from(monitor.x) as f32,
            f64::from(monitor.y) as f32,
        ))
        .with_inner_size([
            f64::from(monitor.width) as f32,
            f64::from(monitor.height) as f32,
        ])
        // X11 spans the whole virtual desktop, which is larger than any one
        // monitor; clamping would shrink it to the current output.
        .with_clamp_size_to_monitor_size(false)
        .with_decorations(false)
        .with_resizable(false)
        .with_minimize_button(false)
        .with_maximize_button(false)
        .with_active(true)
        .with_visible(true)
        // On X11 the overlay requests fullscreen through EWMH itself, because
        // winit's toggle disturbs the XIM focus. Wayland opens a managed
        // fullscreen `xdg_toplevel` directly.
        .with_fullscreen(capture::is_wayland());
    match icon {
        Some(icon) => viewport.with_icon(IconData {
            rgba: icon.as_raw().clone(),
            width: icon.width(),
            height: icon.height(),
        }),
        None => viewport.with_icon(IconData::default()),
    }
}

fn selftest(has_icons: bool, text_font: Option<&[u8]>) -> anyhow::Result<()> {
    anyhow::ensure!(has_icons, "UI icons missing beside the binary");
    anyhow::ensure!(text_font.is_some(), "no text font for annotations");

    let line = protocol::frame_line(9, "cap:acceptScrs", &serde_json::json!("w=10#h=20"));
    anyhow::ensure!(
        line.contains(protocol::RESP_PREFIX),
        "response prefix missing"
    );
    anyhow::ensure!(
        line.contains(protocol::RESP_SUFFIX),
        "response suffix missing"
    );

    let base = RgbaImage::from_pixel(64, 64, image::Rgba([5, 10, 15, 255]));
    let annotations = vec![annotate::Annotation::shape(
        annotate::Tool::Rect,
        annotate::PointF::new(4.0, 4.0),
        annotate::PointF::new(40.0, 40.0),
        image::Rgba([255, 0, 0, 255]),
        3.0,
    )];
    let cropped = annotate::render_crop(
        &base,
        annotate::Selection {
            x: 2.0,
            y: 2.0,
            w: 50.0,
            h: 50.0,
        },
        1.0,
        1.0,
        &annotations,
        text_font,
    );
    anyhow::ensure!(cropped.dimensions() == (50, 50), "annotation crop failed");

    let options = CaptureOptions::default();
    anyhow::ensure!(!options.locale.is_empty(), "locale parse failed");
    println!("zcap selftest OK");
    Ok(())
}
