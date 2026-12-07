//! egui frontend module of the `zcall` executable.
//!
//! `main` re-executes the same binary with `--ui` for a call. The module owns
//! the call window and the incoming-call notice; it never loads a `WebView`.

#![forbid(unsafe_code)]

mod app;
mod assets;
mod audio;
mod command;
mod events;
mod i18n;
mod layout;
mod paint;
mod session;
mod state;
mod theme;

use std::path::PathBuf;

use eframe::egui;

pub fn run_from_args(args: &[String]) -> Result<(), String> {
    let mut socket: Option<PathBuf> = None;
    let mut assets: Option<PathBuf> = None;
    let mut locale = "vi".to_owned();
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--socket" if index + 1 < args.len() => {
                socket = Some(PathBuf::from(&args[index + 1]));
                index += 2;
            }
            "--assets" if index + 1 < args.len() => {
                assets = Some(PathBuf::from(&args[index + 1]));
                index += 2;
            }
            "--locale" if index + 1 < args.len() => {
                args[index + 1].clone_into(&mut locale);
                index += 2;
            }
            _ => index += 1,
        }
    }
    let socket = socket.ok_or_else(|| "UI mode requires --socket".to_string())?;
    let assets = assets::Assets::locate(assets.as_deref())
        .ok_or_else(|| "call UI assets were not found next to the executable".to_string())?;
    let locale = i18n::Locale::parse(&locale);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([344.0, 232.0])
            .with_decorations(true)
            .with_resizable(true)
            .with_always_on_top()
            .with_title("Zalo Call"),
        renderer: eframe::Renderer::Glow,
        multisampling: 0,
        depth_buffer: 0,
        stencil_buffer: 0,
        centered: false,
        persist_window: false,
        system_font_fallback: false,
        dithering: false,
        glow_options: eframe::egui_glow::GlowConfiguration {
            vsync: true,
            hardware_acceleration: eframe::egui_glow::HardwareAcceleration::Required,
            ..Default::default()
        },
        ..Default::default()
    };
    eframe::run_native(
        "Zalo Call",
        options,
        Box::new(move |cc| {
            app::App::new(cc, assets, socket, locale)
                .map(|app| Box::new(app) as Box<dyn eframe::App>)
                .map_err(|error| {
                    Box::new(std::io::Error::other(error))
                        as Box<dyn std::error::Error + Send + Sync>
                })
        }),
    )
    .map_err(|error| error.to_string())
}
