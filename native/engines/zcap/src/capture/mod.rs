//! Monitor discovery and screenshot capture.
//!
//! X11 uses `XRandR` through `x11rb`. Wayland never touches X: outputs come from
//! `wl_output` and pixels from the desktop portal
//! (`org.freedesktop.portal.Screenshot`), so no compositor-specific interface
//! or `XWayland` is used.

use anyhow::{Context, Result, bail};
use image::{RgbaImage, imageops};
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum,
    protocol::{wl_output, wl_registry},
};

use crate::log;

mod x11;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MonitorInfo {
    pub id: u32,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub primary: bool,
}

#[derive(Debug, Clone)]
pub struct Capture {
    pub image: RgbaImage,
    pub monitor: MonitorInfo,
}

#[must_use]
pub fn is_wayland() -> bool {
    // Match the window backend's choice: without a Wayland socket the process (and
    // its overlay child) runs through X11/XWayland.
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty())
}

struct OutputState {
    name: Option<String>,
    x: i32,
    y: i32,
    mode: Option<(i32, i32)>,
    transform: wl_output::Transform,
    scale: i32,
}

#[derive(Default)]
struct Outputs {
    list: Vec<OutputState>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for Outputs {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _data: &(),
        _connection: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        else {
            return;
        };
        if interface != "wl_output" {
            return;
        }
        let index = state.list.len() as u32;
        let _ = registry.bind::<wl_output::WlOutput, u32, Self>(name, version.min(4), qh, index);
        state.list.push(OutputState {
            name: None,
            x: 0,
            y: 0,
            mode: None,
            transform: wl_output::Transform::Normal,
            scale: 1,
        });
    }
}

impl Dispatch<wl_output::WlOutput, u32> for Outputs {
    fn event(
        state: &mut Self,
        _output: &wl_output::WlOutput,
        event: wl_output::Event,
        index: &u32,
        _connection: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let Some(output) = state.list.get_mut(*index as usize) else {
            return;
        };
        match event {
            wl_output::Event::Geometry {
                x, y, transform, ..
            } => {
                output.x = x;
                output.y = y;
                if let WEnum::Value(transform) = transform {
                    output.transform = transform;
                }
            }
            wl_output::Event::Mode {
                flags,
                width,
                height,
                ..
            } => {
                if let WEnum::Value(flags) = flags
                    && flags.contains(wl_output::Mode::Current)
                {
                    output.mode = Some((width, height));
                }
            }
            wl_output::Event::Scale { factor } => output.scale = factor.max(1),
            wl_output::Event::Name { name } => output.name = Some(name),
            _ => {}
        }
    }
}

/// Outputs straight from the Wayland compositor: `wl_output` gives the global
/// logical position, the current mode, the transform and the integer scale.
fn wayland_monitors() -> Result<Vec<MonitorInfo>> {
    let connection = Connection::connect_to_env().context("connect to the Wayland display")?;
    let mut queue = connection.new_event_queue();
    let qh = queue.handle();
    let _registry = connection.display().get_registry(&qh, ());
    let mut state = Outputs::default();
    queue
        .roundtrip(&mut state)
        .context("enumerate Wayland outputs")?;
    queue
        .roundtrip(&mut state)
        .context("enumerate Wayland outputs")?;

    let mut monitors = Vec::with_capacity(state.list.len());
    for (index, output) in state.list.iter().enumerate() {
        let Some((mode_w, mode_h)) = output.mode else {
            continue;
        };
        let scale = output.scale.max(1);
        let (w, h) = match output.transform {
            wl_output::Transform::_90
            | wl_output::Transform::_270
            | wl_output::Transform::Flipped90
            | wl_output::Transform::Flipped270 => (mode_h, mode_w),
            _ => (mode_w, mode_h),
        };
        monitors.push(MonitorInfo {
            id: index as u32,
            name: output
                .name
                .clone()
                .unwrap_or_else(|| format!("output-{index}")),
            x: output.x,
            y: output.y,
            width: (w / scale).max(1) as u32,
            height: (h / scale).max(1) as u32,
            scale: to_f32(scale),
            primary: false,
        });
    }
    if monitors.is_empty() {
        bail!("no Wayland output found");
    }
    Ok(monitors)
}

fn portal_screenshot() -> Result<RgbaImage> {
    use ashpd::desktop::screenshot::Screenshot;

    let response = crate::runtime::block_on(async {
        Screenshot::request()
            .interactive(false)
            .send()
            .await
            .map_err(|error| anyhow::anyhow!(error))?
            .response()
            .map_err(|error| anyhow::anyhow!(error))
    })?;
    let uri = response.uri().as_str();
    let encoded = uri
        .strip_prefix("file://")
        .context("portal returned a non-file URI")?;
    let path = std::path::PathBuf::from(percent_decode(encoded));
    let image = image::open(&path)
        .context("read portal screenshot")?
        .to_rgba8();
    let _ = std::fs::remove_file(path);
    Ok(image)
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = u8::from_str_radix(&value[i + 1..i + 3], 16)
        {
            out.push(hex);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Integer-to-`f32` pixel math through `f64`, which rounds once to the same value
/// as the direct cast but is explicit about the precision loss.
fn to_f32(value: impl Into<f64>) -> f32 {
    value.into() as f32
}

fn crop_monitor(full: &RgbaImage, info: &MonitorInfo, origin_x: i32, origin_y: i32) -> RgbaImage {
    let scale = info.scale.max(0.25);
    let x = (to_f32((info.x - origin_x).max(0)) * scale).round() as u32;
    let y = (to_f32((info.y - origin_y).max(0)) * scale).round() as u32;
    let w = (to_f32(info.width) * scale).round().max(1.0) as u32;
    let h = (to_f32(info.height) * scale).round().max(1.0) as u32;
    if x.saturating_add(w) <= full.width() && y.saturating_add(h) <= full.height() {
        imageops::crop_imm(full, x, y, w, h).to_image()
    } else {
        full.clone()
    }
}

/// The portal only returns the whole desktop, so a region is cut here at the
/// requested logical-to-native scale.
fn crop_portal_region(
    full: &RgbaImage,
    origin: (i32, i32),
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    scale: f32,
) -> Result<RgbaImage> {
    let (origin_x, origin_y) = origin;
    let scale = scale.max(0.25);
    let left = (to_f32((x - origin_x).max(0)) * scale).round() as u32;
    let top = (to_f32((y - origin_y).max(0)) * scale).round() as u32;
    let w =
        ((to_f32(width) * scale).round().max(1.0) as u32).min(full.width().saturating_sub(left));
    let h =
        ((to_f32(height) * scale).round().max(1.0) as u32).min(full.height().saturating_sub(top));
    if w == 0 || h == 0 {
        bail!("capture region outside the desktop");
    }
    Ok(imageops::crop_imm(full, left, top, w, h).to_image())
}

fn monitor_info(monitor: &x11::Monitor, scale: f32) -> MonitorInfo {
    MonitorInfo {
        id: monitor.output,
        name: monitor.name.clone(),
        x: (to_f32(monitor.x) / scale) as i32,
        y: (to_f32(monitor.y) / scale) as i32,
        width: (to_f32(monitor.width) / scale) as u32,
        height: (to_f32(monitor.height) / scale) as u32,
        scale: scale.max(0.25),
        primary: monitor.primary,
    }
}

/// The monitor used for a single-shot capture: primary, or the first output.
/// Wayland has no primary output, so its first `wl_output` is used.
pub fn active_monitor_info() -> Result<MonitorInfo> {
    if is_wayland() {
        return wayland_monitors()?
            .into_iter()
            .next()
            .context("no Wayland output found");
    }
    let (monitors, scale) = x11::monitors().context("enumerate monitors")?;
    let monitor = monitors
        .iter()
        .find(|m| m.primary)
        .or_else(|| monitors.first())
        .context("no monitor found")?;
    Ok(monitor_info(monitor, scale))
}

/// Capture the whole X11 desktop so one overlay spans every monitor; on
/// Wayland a fullscreen surface belongs to one output, so use the first one.
pub fn capture_active() -> Result<Capture> {
    if is_wayland() {
        let monitors = wayland_monitors().context("enumerate Wayland outputs")?;
        let origin_x = monitors.iter().map(|m| m.x).min().unwrap_or(0);
        let origin_y = monitors.iter().map(|m| m.y).min().unwrap_or(0);
        let info = monitors
            .into_iter()
            .next()
            .context("no Wayland output found")?;
        log::info(format!(
            "capture output id={} name={} {}x{} at {},{} scale={}",
            info.id, info.name, info.width, info.height, info.x, info.y, info.scale
        ));
        let full = portal_screenshot().context("capture monitor")?;
        let image = crop_monitor(&full, &info, origin_x, origin_y);
        return Ok(Capture {
            image,
            monitor: info,
        });
    }
    let (monitors, scale) = x11::monitors().context("enumerate monitors")?;
    if monitors.is_empty() {
        bail!("no monitor found");
    }
    {
        let mut infos = Vec::with_capacity(monitors.len());
        for monitor in &monitors {
            infos.push(monitor_info(monitor, scale));
        }
        let min_x = infos.iter().map(|m| m.x).min().unwrap_or(0);
        let min_y = infos.iter().map(|m| m.y).min().unwrap_or(0);
        let max_x = infos
            .iter()
            .map(|m| m.x + m.width.cast_signed())
            .max()
            .unwrap_or(1);
        let max_y = infos
            .iter()
            .map(|m| m.y + m.height.cast_signed())
            .max()
            .unwrap_or(1);
        let scale = infos.iter().map(|m| m.scale).fold(1.0_f32, f32::max);
        let info = MonitorInfo {
            id: 0,
            name: "desktop".into(),
            x: min_x,
            y: min_y,
            width: (max_x - min_x).max(1) as u32,
            height: (max_y - min_y).max(1) as u32,
            scale,
            primary: true,
        };
        log::info(format!(
            "capture desktop {}x{} at {},{} scale={} ({} outputs)",
            info.width,
            info.height,
            info.x,
            info.y,
            info.scale,
            infos.len()
        ));
        let image = capture_region(info.x, info.y, info.width, info.height, info.scale)
            .context("capture desktop")?;
        Ok(Capture {
            image,
            monitor: info,
        })
    }
}

/// Capture a logical desktop rectangle. On X11 every intersecting monitor is
/// captured at its native pixel density and placed at the same relative offset;
/// on Wayland the portal screenshot is cropped once at the requested scale.
pub fn capture_region(x: i32, y: i32, width: u32, height: u32, scale: f32) -> Result<RgbaImage> {
    if is_wayland() {
        let monitors = wayland_monitors().context("enumerate Wayland outputs")?;
        let origin_x = monitors.iter().map(|m| m.x).min().unwrap_or(0);
        let origin_y = monitors.iter().map(|m| m.y).min().unwrap_or(0);
        let full = portal_screenshot().context("capture region")?;
        return crop_portal_region(&full, (origin_x, origin_y), x, y, width, height, scale);
    }
    let (monitors, xft_scale) = x11::monitors().context("enumerate monitors")?;
    let scale = scale.max(0.25);
    let out_w = (to_f32(width) * scale).round().max(1.0) as u32;
    let out_h = (to_f32(height) * scale).round().max(1.0) as u32;
    let mut output = RgbaImage::new(out_w, out_h);
    let mut wrote = false;

    for monitor in &monitors {
        let info = monitor_info(monitor, xft_scale);
        let mx0 = info.x;
        let my0 = info.y;
        let mx1 = info.x.saturating_add(info.width.cast_signed());
        let my1 = info.y.saturating_add(info.height.cast_signed());
        let rx0 = x;
        let ry0 = y;
        let rx1 = x.saturating_add(width.cast_signed());
        let ry1 = y.saturating_add(height.cast_signed());
        let ix0 = mx0.max(rx0);
        let iy0 = my0.max(ry0);
        let ix1 = mx1.min(rx1);
        let iy1 = my1.min(ry1);
        if ix1 <= ix0 || iy1 <= iy0 {
            continue;
        }

        log::info(format!(
            "region monitor {} {}x{} at {},{} scale={}",
            info.name, info.width, info.height, info.x, info.y, info.scale
        ));
        let image = x11::capture(monitor).context("capture monitor region")?;
        let monitor_scale = to_f32(image.width()) / to_f32(info.width.max(1));
        let sx = (to_f32(ix0 - mx0) * monitor_scale).round() as u32;
        let sy = (to_f32(iy0 - my0) * monitor_scale).round() as u32;
        let sw = (to_f32(ix1 - ix0) * monitor_scale).round().max(1.0) as u32;
        let sh = (to_f32(iy1 - iy0) * monitor_scale).round().max(1.0) as u32;
        let crop = imageops::crop_imm(
            &image,
            sx.min(image.width()),
            sy.min(image.height()),
            sw,
            sh,
        )
        .to_image();
        let dx = (to_f32(ix0 - x) * scale).round() as i64;
        let dy = (to_f32(iy0 - y) * scale).round() as i64;
        imageops::overlay(&mut output, &crop, dx, dy);
        wrote = true;
    }

    if !wrote {
        bail!("capture region outside every monitor");
    }
    Ok(output)
}

/// Native-pixel rectangle for a logical selection on a captured monitor.
#[cfg(test)]
#[must_use]
pub fn selection_pixels(
    image: &RgbaImage,
    monitor: &MonitorInfo,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
) -> (u32, u32, u32, u32) {
    let sx = to_f32(image.width()) / to_f32(monitor.width.max(1));
    let sy = to_f32(image.height()) / to_f32(monitor.height.max(1));
    let px = (x * sx).round().clamp(0.0, to_f32(image.width())) as u32;
    let py = (y * sy).round().clamp(0.0, to_f32(image.height())) as u32;
    let pw = (width * sx).round().clamp(1.0, to_f32(image.width() - px)) as u32;
    let ph = (height * sy)
        .round()
        .clamp(1.0, to_f32(image.height() - py)) as u32;
    (px, py, pw, ph)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_region_scales_and_clamps() {
        let full = RgbaImage::new(400, 300);
        assert_eq!(
            crop_portal_region(&full, (0, 0), 10, 10, 100, 50, 2.0)
                .unwrap()
                .dimensions(),
            (200, 100)
        );
        assert_eq!(
            crop_portal_region(&full, (-50, -20), -40, -10, 100, 50, 2.0)
                .unwrap()
                .dimensions(),
            (200, 100)
        );
        assert_eq!(
            crop_portal_region(&full, (0, 0), 190, 140, 100, 50, 2.0)
                .unwrap()
                .dimensions(),
            (20, 20)
        );
        assert!(crop_portal_region(&full, (0, 0), 500, 0, 100, 50, 1.0).is_err());
    }

    #[test]
    fn selection_pixels_scales_and_clamps() {
        let image = RgbaImage::new(1920, 1080);
        let monitor = MonitorInfo {
            id: 1,
            name: "test".into(),
            x: 0,
            y: 0,
            width: 960,
            height: 540,
            scale: 2.0,
            primary: true,
        };
        assert_eq!(
            selection_pixels(&image, &monitor, 10.0, 20.0, 100.0, 50.0),
            (20, 40, 200, 100)
        );
        assert_eq!(
            selection_pixels(&image, &monitor, 950.0, 530.0, 100.0, 50.0),
            (1900, 1060, 20, 20)
        );
    }
}
