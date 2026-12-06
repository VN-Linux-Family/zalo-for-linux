//! Pointer loupe: a magnified crop with the source pixel coordinate.

use gpui::ColorExt;
use gpui::prelude::*;

use gpui::{
    AnyElement, BorderStyle, Bounds, Hsla, IntoElement, Pixels, SharedString, Styled, canvas, div,
    point, px, quad, size,
};

use super::{PointF, hsla_from, icons::Icons, theme};

pub(super) fn build(
    base: (&[u8], u32, u32),
    image: PointF,
    screen: PointF,
    win_w: f32,
    win_h: f32,
    icons: &Icons,
    ui_font: &SharedString,
) -> Option<AnyElement> {
    let (base, base_w, base_h) = base;
    if base_w == 0 || base_h == 0 {
        return None;
    }
    let cx = image.x.round() as i64;
    let cy = image.y.round() as i64;
    let radius = 4;
    let x = (cx - radius).clamp(0, i64::from(base_w) - 1) as u32;
    let y = (cy - radius).clamp(0, i64::from(base_h) - 1) as u32;
    let w = (radius * 2).min(i64::from(base_w) - i64::from(x)) as u32;
    let h = (radius * 2).min(i64::from(base_h) - i64::from(y)) as u32;
    if w == 0 || h == 0 {
        return None;
    }
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for row in 0..h {
        for column in 0..w {
            let index = ((y + row) * base_w + x + column) as usize * 4;
            pixels.push([
                base[index + 2],
                base[index + 1],
                base[index],
                base[index + 3],
            ]);
        }
    }
    let left = (screen.x + 20.0).clamp(8.0, (win_w - 132.0).max(8.0));
    let top = (screen.y + 20.0).clamp(8.0, (win_h - 172.0).max(8.0));
    let label = format!("({}, {})", cx.max(0), cy.max(0));

    Some(
        div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(128.0))
            .h(px(164.0))
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(36.0))
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_start()
                    .gap(px(4.0))
                    .px(px(8.0))
                    .rounded(px(4.0))
                    .bg(theme::TOAST_BG)
                    .font_family(ui_font.clone())
                    .text_size(px(14.0))
                    .text_color(theme::WHITE)
                    .child(icons.element("zoom", 16.0, theme::WHITE))
                    .child(label),
            )
            .child(
                div()
                    .relative()
                    .w(px(128.0))
                    .h(px(128.0))
                    .border(px(2.0))
                    .border_color(theme::ACCENT)
                    .child(
                        canvas(
                            move |_, _, _| (),
                            move |bounds, (), window, _| {
                                paint_pixels(window, bounds, &pixels, w, h);
                            },
                        )
                        .w(px(124.0))
                        .h(px(124.0)),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(61.0))
                            .top(px(0.0))
                            .w(px(1.0))
                            .h(px(124.0))
                            .bg(theme::ACCENT.opacity(0.45)),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(0.0))
                            .top(px(61.0))
                            .w(px(124.0))
                            .h(px(1.0))
                            .bg(theme::ACCENT.opacity(0.45)),
                    ),
            )
            .into_any_element(),
    )
}

fn paint_pixels(
    window: &mut gpui::Window,
    bounds: Bounds<Pixels>,
    pixels: &[[u8; 4]],
    width: u32,
    height: u32,
) {
    let w = f64::from(width) as f32;
    let h = f64::from(height) as f32;
    let cell_w = f32::from(bounds.size.width) / w;
    let cell_h = f32::from(bounds.size.height) / h;
    for row in 0..height {
        for column in 0..width {
            let color = pixels[(row * width + column) as usize];
            let x = f32::from(bounds.origin.x) + cell_w * f64::from(column) as f32;
            let y = f32::from(bounds.origin.y) + cell_h * f64::from(row) as f32;
            paint_quad(window, x, y, cell_w, cell_h, hsla_from(image::Rgba(color)));
        }
    }
}

fn paint_quad(window: &mut gpui::Window, x: f32, y: f32, w: f32, h: f32, color: Hsla) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbaImage;

    #[test]
    fn loupe_builds_for_any_pointer_position() {
        let base = RgbaImage::from_pixel(64, 64, image::Rgba([1, 2, 3, 255]));
        let icons = Icons::default();
        let font = SharedString::from("sans-serif");
        for point in [(0.0, 0.0), (10.0, 10.0), (63.0, 63.0)] {
            let pointer = PointF::new(point.0, point.1);
            assert!(
                build(
                    (base.as_raw(), base.width(), base.height()),
                    pointer,
                    pointer,
                    800.0,
                    600.0,
                    &icons,
                    &font
                )
                .is_some()
            );
        }
    }
}
