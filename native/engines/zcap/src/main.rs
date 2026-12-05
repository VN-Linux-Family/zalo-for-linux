//! zcap: native Linux replacement for `ZaloCap`.
//!
//! Zalo spawns the helper with `zalo2017 <log-dir>` and speaks newline JSON on
//! stdin with framed JSON replies on stdout. The overlay is rendered by GPUI;
//! capture and clipboard are native, with no external screenshot tool.

mod annotate;
mod assets;
mod capture;
mod clipboard;
mod filetransfer;
mod font;
mod gpu;
mod log;
mod ocr;
mod os_events;
mod protocol;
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
};

#[cfg(target_os = "linux")]
use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
use gpui::{
    AppContext, Bounds, SharedString, TitlebarOptions, WindowBounds, WindowDecorations,
    WindowHandle, WindowKind, WindowOptions, point, px, size,
};
use image::RgbaImage;

use ab_glyph::FontArc;
use anyhow::Context;

use crate::{
    capture::MonitorInfo,
    clipboard::Clipboard,
    protocol::Writer,
    session::UiCommand,
    ui::{CaptureOptions, Config, Overlay},
};

/// Zalo's own name for this helper; only the binary keeps the name `zcap`.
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

    if args.iter().any(|arg| arg == "--gpu-check") {
        std::process::exit(i32::from(!gpu::vulkan_available()));
    }

    gpu::prefer_compositor_gpu(&args);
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

/// Run the helper until it is idle again. GPUI is not initialised here, so a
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
    ui_font: String,
    text_font: Option<Arc<FontArc>>,
    ocr_client: Option<ocr::OcrClient>,
    theme: ui::theme::Theme,
}

fn preload_assets(exe_dir: &Path) -> Preloaded {
    let icons = ui::icons::Icons::discover(exe_dir);
    let fonts = font::load_ui_fonts(exe_dir);
    let ui_font = font::ui_family(&fonts).unwrap_or_else(|| "sans-serif".to_owned());
    let text_font = font::load_text_font(exe_dir);
    let ocr_client = ocr::OcrClient::discover(exe_dir);
    let theme = ui::theme::Theme::dark();
    Preloaded {
        icons,
        fonts,
        ui_font,
        text_font,
        ocr_client,
        theme,
    }
}

/// Start GPUI on the first capture/overlay command. Clipboard-only helpers
/// never load wgpu, the GPU drivers, fonts or the icon set. Asset loading runs
/// on a side thread while GPUI initialises its platform.
fn run_ui(
    exe_dir: &Path,
    writer: Writer,
    clipboard: Clipboard,
    busy: Arc<AtomicBool>,
    ui_rx: async_channel::Receiver<UiCommand>,
    first: UiCommand,
) {
    os_events::spawn(writer.clone());
    let window_icon = load_window_icon(exe_dir);
    let preload_dir = exe_dir.to_path_buf();
    let preload = std::thread::Builder::new()
        .name("zcap-preload".into())
        .spawn(move || preload_assets(&preload_dir))
        .ok();
    let fallback_dir = exe_dir.to_path_buf();

    gpui_platform::application()
        .with_quit_mode(gpui::QuitMode::Explicit)
        .run(move |cx| {
            let Preloaded {
                icons,
                fonts,
                ui_font,
                text_font,
                ocr_client,
                theme,
            } = preload
                .and_then(|handle| handle.join().ok())
                .unwrap_or_else(|| preload_assets(&fallback_dir));
            let ui_font = SharedString::from(ui_font);
            if !fonts.is_empty() {
                let fonts = fonts.into_iter().map(Cow::Owned).collect();
                if let Err(error) = cx.text_system().add_fonts(fonts) {
                    log::warn(format!("register UI fonts failed: {error}"));
                }
            }

            cx.spawn(async move |cx| {
                let mut window: Option<WindowHandle<Overlay>> = None;
                let mut pending = Some(first);
                loop {
                    let command = match pending.take() {
                        Some(command) => command,
                        None => match ui_rx.recv().await {
                            Ok(command) => command,
                            Err(_) => break,
                        },
                    };
                    match command {
                        UiCommand::Prepare => {}
                        UiCommand::Quit => {
                            if let Some(handle) = window.take() {
                                let _ = handle.update(cx, |_, window, _| window.remove_window());
                            }
                            cx.update(|cx| cx.quit());
                            return;
                        }
                        UiCommand::Show {
                            base,
                            monitor,
                            options,
                        } => {
                            if let Some(handle) = window.take() {
                                let _ = handle.update(cx, |_, window, _| window.remove_window());
                            }
                            let config = |base: RgbaImage| Config {
                                base,
                                options: options.clone(),
                                standalone: false,
                                writer: writer.clone(),
                                clipboard: clipboard.clone(),
                                busy: busy.clone(),
                                icons: icons.clone(),
                                ui_font: ui_font.clone(),
                                text_font: text_font.clone(),
                                ocr: ocr_client.clone(),
                                theme,
                            };
                            match open_overlay(cx, &monitor, window_icon.as_ref(), &base, &config) {
                                Ok(handle) => {
                                    window = Some(handle);
                                    cx.update(|cx| cx.activate(true));
                                }
                                Err(error) => {
                                    log::error(format!("open overlay failed: {error:#}"));
                                    writer.send("cap:cancelScrs", serde_json::json!(null));
                                    busy.store(false, Ordering::Relaxed);
                                    cx.update(|cx| cx.quit());
                                    return;
                                }
                            }
                        }
                    }
                }
            })
            .detach();
        });
}

/// Open the overlay window with the provided options.
fn open_overlay_window(
    cx: &gpui::AsyncApp,
    options: WindowOptions,
    base: &RgbaImage,
    config: &dyn Fn(RgbaImage) -> Config,
) -> anyhow::Result<WindowHandle<Overlay>> {
    cx.open_window(options, |window, cx| {
        let view = cx.new(|cx| Overlay::new(cx, config(base.clone())));
        let focus = view.read(cx).focus.clone();
        window.focus(&focus, cx);
        view
    })
}

/// Open the window once with the primary options, retrying as a normal
/// fullscreen window when the compositor rejects the layer-shell surface.
fn open_overlay_pair(
    cx: &gpui::AsyncApp,
    monitor: &MonitorInfo,
    icon: Option<&Arc<RgbaImage>>,
    base: &RgbaImage,
    config: &dyn Fn(RgbaImage) -> Config,
    step: &str,
    opened_at: std::time::Instant,
) -> anyhow::Result<WindowHandle<Overlay>> {
    let (primary, fallback) = overlay_options(monitor, icon);
    let primary_error = match open_overlay_window(cx, primary, base, config) {
        Ok(handle) => {
            log::info(format!(
                "overlay window opened in {:?} ({step})",
                opened_at.elapsed()
            ));
            return Ok(handle);
        }
        Err(error) => error,
    };
    log::warn(format!(
        "primary overlay window failed ({step}): {primary_error:#}; trying a normal fullscreen window"
    ));
    let handle = open_overlay_window(cx, fallback, base, config)?;
    log::info(format!(
        "overlay window opened in {:?} ({step}, fullscreen)",
        opened_at.elapsed()
    ));
    Ok(handle)
}

/// Open the overlay window. Hardware Vulkan is selected by the GPU re-exec
/// when it works; otherwise that re-exec already enabled OpenGL and the
/// software drivers before this process started.
fn open_overlay(
    cx: &gpui::AsyncApp,
    monitor: &MonitorInfo,
    icon: Option<&Arc<RgbaImage>>,
    base: &RgbaImage,
    config: &dyn Fn(RgbaImage) -> Config,
) -> anyhow::Result<WindowHandle<Overlay>> {
    open_overlay_pair(
        cx,
        monitor,
        icon,
        base,
        config,
        "default",
        std::time::Instant::now(),
    )
}

fn run_overlay(dir: &Path) -> anyhow::Result<()> {
    if let Ok(parent) = std::env::var("ZCAP_PARENT_PID") {
        std::thread::spawn(move || {
            let path = format!("/proc/{parent}");
            while std::path::Path::new(&path).exists() {
                std::thread::sleep(std::time::Duration::from_millis(500));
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
    let icons = ui::icons::Icons::discover(&exe_dir);
    let fonts = font::load_ui_fonts(&exe_dir);
    let ui_font = font::ui_family(&fonts)
        .map_or_else(|| SharedString::from("sans-serif"), SharedString::from);
    let text_font = font::load_text_font(&exe_dir);
    let ocr = ocr::OcrClient::discover(&exe_dir);
    let theme = ui::theme::Theme::dark();
    let writer = Writer::stdout();
    let clipboard = Clipboard::spawn();
    let busy = Arc::new(AtomicBool::new(false));
    let window_icon = load_window_icon(&exe_dir);

    gpui_platform::application()
        .with_quit_mode(gpui::QuitMode::Explicit)
        .run(move |cx| {
            if !fonts.is_empty() {
                let fonts = fonts.into_iter().map(Cow::Owned).collect();
                if let Err(error) = cx.text_system().add_fonts(fonts) {
                    log::warn(format!("register UI fonts failed: {error}"));
                }
            }

            cx.spawn(async move |cx| {
                let make_config = |base: RgbaImage| Config {
                    base,
                    options: options.clone(),
                    standalone: true,
                    writer: writer.clone(),
                    clipboard: clipboard.clone(),
                    busy: busy.clone(),
                    icons: icons.clone(),
                    ui_font: ui_font.clone(),
                    text_font: text_font.clone(),
                    ocr: ocr.clone(),
                    theme,
                };
                match open_overlay(cx, &monitor, window_icon.as_ref(), &base, &make_config) {
                    Ok(_) => cx.update(|cx| cx.activate(true)),
                    Err(error) => {
                        log::error(format!("open overlay failed: {error:#}"));
                        writer.send("cap:cancelScrs", serde_json::json!(null));
                        cx.update(|cx| cx.quit());
                    }
                }
            })
            .detach();
        });

    Ok(())
}

fn load_window_icon(exe_dir: &Path) -> Option<Arc<RgbaImage>> {
    if let Some(icon) = assets::parent_window_icon() {
        return Some(Arc::new(icon));
    }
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

fn overlay_options(
    monitor: &MonitorInfo,
    icon: Option<&Arc<RgbaImage>>,
) -> (WindowOptions, WindowOptions) {
    let bounds = Bounds::new(
        point(
            px(f64::from(monitor.x) as f32),
            px(f64::from(monitor.y) as f32),
        ),
        size(
            px(f64::from(monitor.width) as f32),
            px(f64::from(monitor.height) as f32),
        ),
    );
    let make_fallback = || WindowOptions {
        window_bounds: Some(if capture::is_wayland() {
            WindowBounds::Fullscreen(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        }),
        titlebar: Some(TitlebarOptions {
            title: Some(APP_NAME.into()),
            ..Default::default()
        }),
        focus: true,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        app_id: Some(APP_NAME.into()),
        window_decorations: Some(WindowDecorations::Client),
        icon: icon.cloned(),
        ..Default::default()
    };

    #[cfg(target_os = "linux")]
    if capture::is_wayland() {
        return (
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some(APP_NAME.into()),
                    ..Default::default()
                }),
                focus: true,
                show: false,
                kind: WindowKind::LayerShell(LayerShellOptions {
                    namespace: "zcap".into(),
                    // Overlay layer + exclusive zone -1: the compositor extends
                    // the surface to every anchored edge and never moves it for
                    // panels/bars that reserve space (niri, sway, Hyprland).
                    layer: Layer::Overlay,
                    anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
                    exclusive_zone: Some(px(-1.0)),
                    keyboard_interactivity: KeyboardInteractivity::Exclusive,
                    ..Default::default()
                }),
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                app_id: Some(APP_NAME.into()),
                window_decorations: Some(WindowDecorations::Client),
                icon: icon.cloned(),
                ..Default::default()
            },
            make_fallback(),
        );
    }

    (make_fallback(), make_fallback())
}

fn selftest(has_icons: bool, text_font: Option<&ab_glyph::FontArc>) -> anyhow::Result<()> {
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
