//! CPU rasterization of a cropped, annotated selection.

use eframe::egui::{Color32, ColorImage};
use image::{Rgba, RgbaImage, imageops};
use imageproc::drawing::{draw_filled_rect_mut, draw_line_segment_mut};
use imageproc::rect::Rect;
use swash::scale::{Render, ScaleContext, Source, image::Content};
use swash::{FontRef, NormalizedCoord};

use super::{Annotation, PointF, Selection, Tool};

/// Crop the selected region and rasterize annotations at native image pixels.
#[must_use]
pub fn render_crop(
    base: &RgbaImage,
    sel: Selection,
    scale_x: f32,
    scale_y: f32,
    annotations: &[Annotation],
    font: Option<&[u8]>,
) -> RgbaImage {
    let sel = sel.normalized();
    let x = (sel.x * scale_x)
        .round()
        .clamp(0.0, f64::from(base.width()) as f32) as u32;
    let y = (sel.y * scale_y)
        .round()
        .clamp(0.0, f64::from(base.height()) as f32) as u32;
    let w = (sel.w * scale_x)
        .round()
        .clamp(1.0, f64::from(base.width() - x) as f32) as u32;
    let h = (sel.h * scale_y)
        .round()
        .clamp(1.0, f64::from(base.height() - y) as f32) as u32;
    let mut out = imageops::crop_imm(base, x, y, w, h).to_image();

    for annotation in annotations {
        draw_annotation(&mut out, annotation, sel, scale_x, scale_y, font);
    }
    out
}

/// Crop and rasterize from premultiplied RGBA bytes, such as egui's
/// `ColorImage::as_raw()`. Only the selected region is copied.
#[must_use]
pub fn render_crop_premultiplied(
    base: &ColorImage,
    sel: Selection,
    scale_x: f32,
    scale_y: f32,
    annotations: &[Annotation],
    font: Option<&[u8]>,
) -> RgbaImage {
    let base_w = base.width() as u32;
    let base_h = base.height() as u32;
    let sel = sel.normalized();
    let x = (sel.x * scale_x)
        .round()
        .clamp(0.0, f64::from(base_w) as f32) as u32;
    let y = (sel.y * scale_y)
        .round()
        .clamp(0.0, f64::from(base_h) as f32) as u32;
    let w = (sel.w * scale_x)
        .round()
        .clamp(1.0, f64::from(base_w - x) as f32) as u32;
    let h = (sel.h * scale_y)
        .round()
        .clamp(1.0, f64::from(base_h - y) as f32) as u32;
    let raw = base.as_raw();
    let mut out = RgbaImage::new(w, h);
    for row in 0..h {
        for column in 0..w {
            let index = ((y + row) * base_w + x + column) as usize * 4;
            let pixel = Color32::from_rgba_premultiplied(
                raw[index],
                raw[index + 1],
                raw[index + 2],
                raw[index + 3],
            );
            out.put_pixel(column, row, Rgba(pixel.to_srgba_unmultiplied()));
        }
    }
    for annotation in annotations {
        draw_annotation(&mut out, annotation, sel, scale_x, scale_y, font);
    }
    out
}

fn px_point(p: PointF, sel: Selection, sx: f32, sy: f32) -> (f32, f32) {
    ((p.x - sel.x) * sx, (p.y - sel.y) * sy)
}

fn line(img: &mut RgbaImage, a: (f32, f32), b: (f32, f32), color: Rgba<u8>, width: f32) {
    let width = width.max(1.0);
    let radius = (width / 2.0).ceil() as i32;
    for ox in -radius..=radius {
        for oy in -radius..=radius {
            if f32::hypot(f64::from(ox) as f32, f64::from(oy) as f32) <= width / 2.0 + 0.5 {
                draw_line_segment_mut(
                    img,
                    (a.0 + f64::from(ox) as f32, a.1 + f64::from(oy) as f32),
                    (b.0 + f64::from(ox) as f32, b.1 + f64::from(oy) as f32),
                    color,
                );
            }
        }
    }
}

fn rect_outline(img: &mut RgbaImage, a: (f32, f32), b: (f32, f32), color: Rgba<u8>, width: f32) {
    let x0 = a.0.min(b.0);
    let y0 = a.1.min(b.1);
    let x1 = a.0.max(b.0);
    let y1 = a.1.max(b.1);
    line(img, (x0, y0), (x1, y0), color, width);
    line(img, (x1, y0), (x1, y1), color, width);
    line(img, (x1, y1), (x0, y1), color, width);
    line(img, (x0, y1), (x0, y0), color, width);
}

fn ellipse_outline(
    img: &mut RgbaImage,
    a: (f32, f32),
    b: (f32, f32),
    color: Rgba<u8>,
    width: f32,
    fill: bool,
) {
    let cx = f32::midpoint(a.0, b.0);
    let cy = f32::midpoint(a.1, b.1);
    let rx = ((a.0 - b.0) / 2.0).abs().max(0.5);
    let ry = ((a.1 - b.1) / 2.0).abs().max(0.5);
    if fill {
        for y in (cy - ry) as i32..=(cy + ry) as i32 {
            let dy = (f64::from(y) as f32 - cy) / ry;
            let span = rx * (1.0 - dy * dy).max(0.0).sqrt();
            let x0 = (cx - span).round() as i32;
            let x1 = (cx + span).round() as i32;
            if x1 > x0 {
                draw_filled_rect_mut(img, Rect::at(x0, y).of_size((x1 - x0) as u32, 1), color);
            }
        }
        return;
    }
    let mut previous = (cx + rx, cy);
    let steps = 96;
    for i in 1..=steps {
        let angle = std::f32::consts::TAU * f64::from(i) as f32 / f64::from(steps) as f32;
        let point = (cx + rx * angle.cos(), cy + ry * angle.sin());
        line(img, previous, point, color, width);
        previous = point;
    }
}

fn draw_annotation(
    img: &mut RgbaImage,
    annotation: &Annotation,
    sel: Selection,
    sx: f32,
    sy: f32,
    font: Option<&[u8]>,
) {
    let a = px_point(annotation.start, sel, sx, sy);
    let b = px_point(annotation.end, sel, sx, sy);
    let width = annotation.width * sx.max(sy);
    match annotation.tool {
        Tool::Rect => rect_outline(img, a, b, annotation.color, width),
        Tool::Ellipse => ellipse_outline(img, a, b, annotation.color, width, false),
        Tool::Line => line(img, a, b, annotation.color, width),
        Tool::Arrow => {
            line(img, a, b, annotation.color, width);
            let angle = (b.1 - a.1).atan2(b.0 - a.0);
            let len = (width.max(6.0) * 3.0).max(10.0);
            for delta in [angle + 0.55, angle - 0.55] {
                let tip = (b.0 - len * delta.cos(), b.1 - len * delta.sin());
                line(img, b, tip, annotation.color, width);
            }
        }
        Tool::Doodle => {
            let points: Vec<_> = annotation
                .points
                .iter()
                .map(|p| px_point(*p, sel, sx, sy))
                .collect();
            for pair in points.windows(2) {
                line(img, pair[0], pair[1], annotation.color, width);
            }
        }
        Tool::Mosaic => mosaic_region(img, a, b, annotation.width * sx.max(sy)),
        Tool::Text => {
            if let Some(font) = font
                && !annotation.text.is_empty()
            {
                let px = (annotation.font_size * sx.max(sy)).max(4.0);
                let (tw, th) = text_extent(font, px, &annotation.text);
                let pad = ((f64::from(th) as f32) * 0.12).max(2.0) as u32;
                fill_blended_rect(
                    img,
                    a.0 as i32 - pad.cast_signed(),
                    a.1 as i32 - pad.cast_signed(),
                    tw + pad * 2,
                    th + pad * 2,
                    Rgba([255, 255, 204, 161]),
                );
                draw_text(
                    img,
                    a.0 as i32,
                    a.1 as i32,
                    px,
                    annotation.color,
                    font,
                    &annotation.text,
                );
            }
        }
    }
}

fn text_extent(bytes: &[u8], px: f32, text: &str) -> (u32, u32) {
    let Some(font) = FontRef::from_index(bytes, 0) else {
        return (0, 0);
    };
    let coords: &[NormalizedCoord] = &[];
    let metrics = font.metrics(coords).scale(px);
    let glyphs = font.glyph_metrics(coords).scale(px);
    let charmap = font.charmap();
    let width: f32 = text
        .chars()
        .map(|ch| glyphs.advance_width(charmap.map(ch)))
        .sum();
    let height = (metrics.ascent - metrics.descent + metrics.leading).max(0.0);
    (width.ceil() as u32 + 1, height.ceil() as u32)
}

fn draw_text(
    img: &mut RgbaImage,
    x: i32,
    y: i32,
    px: f32,
    color: Rgba<u8>,
    bytes: &[u8],
    text: &str,
) {
    let Some(font) = FontRef::from_index(bytes, 0) else {
        return;
    };
    let coords: &[NormalizedCoord] = &[];
    let metrics = font.metrics(coords).scale(px);
    let glyphs = font.glyph_metrics(coords).scale(px);
    let charmap = font.charmap();
    let mut ctx = ScaleContext::new();
    let mut scaler = ctx.builder(font).size(px).hint(true).build();
    let render = Render::new(&[Source::Outline]);
    let baseline = f64::from(y) + f64::from(metrics.ascent);
    let mut pen = f64::from(x);
    for ch in text.chars() {
        let gid = charmap.map(ch);
        if let Some(mask) = render.render(&mut scaler, gid)
            && mask.content == Content::Mask
        {
            blit_mask(
                img,
                &mask.data,
                mask.placement.width,
                mask.placement.height,
                (pen + f64::from(mask.placement.left)) as i32,
                (baseline - f64::from(mask.placement.top)) as i32,
                color,
            );
        }
        pen += f64::from(glyphs.advance_width(gid));
    }
}

fn blit_mask(
    img: &mut RgbaImage,
    data: &[u8],
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    color: Rgba<u8>,
) {
    let color_alpha = u32::from(color[3]);
    for gy in 0..height {
        let py = y + gy.cast_signed();
        if py < 0 || py >= img.height().cast_signed() {
            continue;
        }
        for gx in 0..width {
            let px = x + gx.cast_signed();
            if px < 0 || px >= img.width().cast_signed() {
                continue;
            }
            let coverage = u32::from(data[(gy * width + gx) as usize]);
            let alpha = coverage * color_alpha / 255;
            if alpha == 0 {
                continue;
            }
            let pixel = img.get_pixel_mut(px as u32, py as u32);
            for channel in 0..3 {
                let src = u32::from(color[channel]);
                let dst = u32::from(pixel[channel]);
                pixel[channel] = ((src * alpha + dst * (255 - alpha)) / 255) as u8;
            }
        }
    }
}

fn fill_blended_rect(img: &mut RgbaImage, x: i32, y: i32, w: u32, h: u32, color: Rgba<u8>) {
    let x0 = x.max(0) as u32;
    let y0 = y.max(0) as u32;
    let x1 = (x + w.cast_signed()).min(img.width().cast_signed()).max(0) as u32;
    let y1 = (y + h.cast_signed()).min(img.height().cast_signed()).max(0) as u32;
    let alpha = u32::from(color[3]);
    for py in y0..y1 {
        for px in x0..x1 {
            let pixel = img.get_pixel_mut(px, py);
            for channel in 0..3 {
                let src = u32::from(color[channel]);
                let dst = u32::from(pixel[channel]);
                pixel[channel] = ((src * alpha + dst * (255 - alpha)) / 255) as u8;
            }
            pixel[3] = 255;
        }
    }
}

/// Pixelate premultiplied RGBA bytes; the result is premultiplied too, so it can
/// be uploaded with `ColorImage::from_rgba_premultiplied`.
#[must_use]
pub fn mosaic_premultiplied(base: &[u8], width: u32, height: u32, block: u32) -> Vec<u8> {
    let mut out = base.to_vec();
    mosaic_region_bytes(
        &mut out,
        width,
        height,
        (0.0, 0.0),
        (f64::from(width) as f32, f64::from(height) as f32),
        f64::from(block) as f32,
    );
    out
}

fn mosaic_region(img: &mut RgbaImage, start: (f32, f32), end: (f32, f32), block: f32) {
    let width = img.width();
    let height = img.height();
    mosaic_region_bytes(img.as_mut(), width, height, start, end, block);
}

fn mosaic_region_bytes(
    bytes: &mut [u8],
    width: u32,
    height: u32,
    start: (f32, f32),
    end: (f32, f32),
    block: f32,
) {
    let left = start.0.min(end.0).floor().max(0.0) as u32;
    let top = start.1.min(end.1).floor().max(0.0) as u32;
    let right = start.0.max(end.0).ceil().min(f64::from(width) as f32) as u32;
    let bottom = start.1.max(end.1).ceil().min(f64::from(height) as f32) as u32;
    let block = block.round().clamp(2.0, 32.0) as u32;
    let index = |x: u32, y: u32| ((y * width + x) * 4) as usize;
    let mut y = top;
    while y < bottom {
        let mut x = left;
        let y_end = (y + block).min(bottom);
        while x < right {
            let bx = (x + block).min(right);
            let mut sum = [0u64; 4];
            let mut count = 0u64;
            for py in y..y_end {
                for px in x..bx {
                    let base = index(px, py);
                    for (channel, total) in sum.iter_mut().enumerate() {
                        *total += u64::from(bytes[base + channel]);
                    }
                    count += 1;
                }
            }
            let average = [
                (sum[0] / count) as u8,
                (sum[1] / count) as u8,
                (sum[2] / count) as u8,
                (sum[3] / count) as u8,
            ];
            for py in y..y_end {
                for px in x..bx {
                    let base = index(px, py);
                    bytes[base..base + 4].copy_from_slice(&average);
                }
            }
            x = bx;
        }
        y = y_end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_and_rectangle_are_inside_the_selection() {
        let base = RgbaImage::from_pixel(100, 100, Rgba([10, 20, 30, 255]));
        let annotations = vec![Annotation::shape(
            Tool::Rect,
            PointF::new(10.0, 10.0),
            PointF::new(40.0, 40.0),
            Rgba([255, 0, 0, 255]),
            2.0,
        )];
        let out = render_crop(
            &base,
            Selection {
                x: 5.0,
                y: 5.0,
                w: 50.0,
                h: 50.0,
            },
            1.0,
            1.0,
            &annotations,
            None,
        );
        assert_eq!(out.dimensions(), (50, 50));
        assert_eq!(*out.get_pixel(5, 5), Rgba([255, 0, 0, 255]));
        assert_eq!(*out.get_pixel(0, 0), Rgba([10, 20, 30, 255]));
    }

    #[test]
    fn arrow_head_sits_behind_the_tip() {
        let base = RgbaImage::from_pixel(120, 40, Rgba([255, 255, 255, 255]));
        let annotations = vec![Annotation::shape(
            Tool::Arrow,
            PointF::new(10.0, 20.0),
            PointF::new(100.0, 20.0),
            Rgba([255, 0, 0, 255]),
            2.0,
        )];
        let out = render_crop(
            &base,
            Selection {
                x: 0.0,
                y: 0.0,
                w: 120.0,
                h: 40.0,
            },
            1.0,
            1.0,
            &annotations,
            None,
        );
        assert_eq!(*out.get_pixel(106, 20), Rgba([255, 255, 255, 255]));
        assert_eq!(*out.get_pixel(85, 12), Rgba([255, 0, 0, 255]));
        assert_eq!(*out.get_pixel(85, 28), Rgba([255, 0, 0, 255]));
    }

    #[test]
    fn blur_changes_pixels_but_keeps_size() {
        let mut base = RgbaImage::new(60, 60);
        for (x, y, p) in base.enumerate_pixels_mut() {
            *p = Rgba([(x % 255) as u8, (y % 255) as u8, 0, 255]);
        }
        let annotations = vec![Annotation::shape(
            Tool::Mosaic,
            PointF::new(10.0, 10.0),
            PointF::new(40.0, 40.0),
            Rgba([0, 0, 0, 255]),
            2.0,
        )];
        let out = render_crop(
            &base,
            Selection {
                x: 0.0,
                y: 0.0,
                w: 60.0,
                h: 60.0,
            },
            1.0,
            1.0,
            &annotations,
            None,
        );
        assert_eq!(out.dimensions(), (60, 60));
        assert_ne!(out.get_pixel(11, 11), base.get_pixel(11, 11));
    }
}
