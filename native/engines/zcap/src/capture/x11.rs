//! X11 monitor discovery and capture through `x11rb`: `RandR` `GetMonitors`
//! for the layout, `XGetImage` on the root window for pixels, and `Xft.dpi`
//! from the resource manager for the logical-to-physical scale.

use anyhow::{Context, Result};
use image::RgbaImage;
use x11rb::connection::Connection;
use x11rb::image::{Image, PixelLayout};
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, Window};
use x11rb::rust_connection::RustConnection;

/// One `RandR` output, geometry in physical pixels.
pub struct Monitor {
    pub output: u32,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

fn connect() -> Result<(RustConnection, usize)> {
    x11rb::connect(None).context("connect to X11")
}

/// Every active `RandR` output and the global `Xft.dpi` scale (1.0 if unset).
pub fn monitors() -> Result<(Vec<Monitor>, f32)> {
    let (conn, screen_num) = connect()?;
    let root = conn.setup().roots[screen_num].root;
    let scale = scale_factor(&conn, root);

    let reply = conn
        .randr_get_monitors(root, true)
        .context("query XRandR monitors")?
        .reply()
        .context("query XRandR monitors")?;

    let mut monitors = Vec::with_capacity(
        reply
            .monitors
            .iter()
            .map(|monitor| monitor.outputs.len())
            .sum(),
    );
    for monitor in reply.monitors {
        for output in monitor.outputs {
            let info = conn
                .randr_get_output_info(output, x11rb::CURRENT_TIME)
                .context("query RandR output")?
                .reply()
                .context("query RandR output")?;
            monitors.push(Monitor {
                output,
                name: String::from_utf8_lossy(&info.name).into_owned(),
                x: i32::from(monitor.x),
                y: i32::from(monitor.y),
                width: u32::from(monitor.width),
                height: u32::from(monitor.height),
                primary: monitor.primary,
            });
        }
    }
    Ok((monitors, scale))
}

/// `Xft.dpi / 96` from the root window's resource manager; unset means 1.0.
fn scale_factor(conn: &RustConnection, root: Window) -> f32 {
    let Ok(cookie) = conn.get_property(
        false,
        root,
        AtomEnum::RESOURCE_MANAGER,
        AtomEnum::STRING,
        0,
        60,
    ) else {
        return 1.0;
    };
    let Ok(reply) = cookie.reply() else {
        return 1.0;
    };
    let resources = String::from_utf8_lossy(&reply.value);
    resources
        .split('\n')
        .find_map(|line| line.strip_prefix("Xft.dpi:\t"))
        .and_then(|value| value.trim().parse::<f32>().ok())
        .map_or(1.0, |dpi| dpi / 96.0)
}

/// Capture the output's rectangle from the root window at its native density.
pub fn capture(monitor: &Monitor) -> Result<RgbaImage> {
    let (conn, screen_num) = connect()?;
    let screen = &conn.setup().roots[screen_num];

    let (x, y) = (monitor.x as i16, monitor.y as i16);
    let (image, visual_id) = Image::get(
        &conn,
        screen.root,
        x,
        y,
        monitor.width as u16,
        monitor.height as u16,
    )
    .context("XGetImage failed")?;

    let visual = screen
        .allowed_depths
        .iter()
        .flat_map(|depth| &depth.visuals)
        .find(|visual| visual.visual_id == visual_id)
        .context("no visual for the root window")?;
    let layout = PixelLayout::from_visual_type(*visual)
        .context("root visual is not TrueColor or DirectColor")?;

    let mut rgba = Vec::with_capacity((monitor.width * monitor.height * 4) as usize);
    for y in 0..monitor.height as u16 {
        for x in 0..monitor.width as u16 {
            let (red, green, blue) = layout.decode(image.get_pixel(x, y));
            rgba.extend_from_slice(&[(red >> 8) as u8, (green >> 8) as u8, (blue >> 8) as u8, 255]);
        }
    }
    RgbaImage::from_raw(monitor.width, monitor.height, rgba)
        .context("RGBA buffer size does not match the monitor rectangle")
}
