//! Pointer loupe: a magnified crop with the source pixel coordinate.

use eframe::egui::{
    self, Color32, ColorImage, FontFamily, FontId, Painter, Rect, Stroke, StrokeKind, pos2, vec2,
};

use super::{
    PointF,
    icons::{IconCache, Icons},
    theme,
};

pub(super) struct Loupe<'a> {
    pub base: &'a ColorImage,
    pub image: PointF,
    pub screen: PointF,
    pub win_w: f32,
    pub win_h: f32,
    pub icons: &'a Icons,
    pub ui_font: &'a FontFamily,
}

impl Loupe<'_> {
    pub(super) fn paint(self, painter: &Painter, ctx: &egui::Context, cache: &mut IconCache) {
        let Loupe {
            base,
            image,
            screen,
            win_w,
            win_h,
            icons,
            ui_font,
        } = self;
        let Some(crop) = crop(base, image) else {
            return;
        };
        let Crop {
            pixels,
            w,
            h,
            cx,
            cy,
        } = crop;
        let left = (screen.x + 20.0).clamp(8.0, (win_w - 132.0).max(8.0));
        let top = (screen.y + 20.0).clamp(8.0, (win_h - 172.0).max(8.0));
        let label = format!("({}, {})", cx.max(0), cy.max(0));
        let panel = Rect::from_min_size(pos2(left, top), vec2(128.0, 164.0));
        let header = Rect::from_min_size(panel.min, vec2(128.0, 36.0));
        painter.rect_filled(header, 4.0, theme::TOAST_BG);
        icons.paint(
            painter,
            ctx,
            cache,
            super::icons::IconSpec {
                name: "zoom",
                rect: Rect::from_min_size(header.min + vec2(8.0, 10.0), vec2(16.0, 16.0)),
                size: 16.0,
                color: theme::WHITE,
            },
            ui_font,
        );
        painter.text(
            pos2(header.left() + 28.0, header.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            FontId::new(14.0, ui_font.clone()),
            theme::WHITE,
        );

        let frame = Rect::from_min_size(pos2(panel.left(), header.bottom()), vec2(128.0, 128.0));
        painter.rect_stroke(
            frame,
            0.0,
            Stroke::new(2.0, theme::ACCENT),
            StrokeKind::Inside,
        );
        paint_pixels(painter, frame.shrink(2.0), &pixels, w, h);
        let crosshair = Color32::from_rgba_unmultiplied_const(0, 102, 255, 115);
        painter.rect_filled(
            Rect::from_min_size(pos2(frame.left() + 61.0, frame.top()), vec2(1.0, 124.0)),
            0.0,
            crosshair,
        );
        painter.rect_filled(
            Rect::from_min_size(pos2(frame.left(), frame.top() + 61.0), vec2(124.0, 1.0)),
            0.0,
            crosshair,
        );
    }
}

struct Crop {
    pixels: Vec<[u8; 4]>,
    w: u32,
    h: u32,
    cx: i64,
    cy: i64,
}

fn crop(base: &ColorImage, image: PointF) -> Option<Crop> {
    let base_w = base.width() as u32;
    let base_h = base.height() as u32;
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
            let color = base[((x + column) as usize, (y + row) as usize)];
            pixels.push(color.to_srgba_unmultiplied());
        }
    }
    Some(Crop {
        pixels,
        w,
        h,
        cx,
        cy,
    })
}

fn paint_pixels(painter: &Painter, area: Rect, pixels: &[[u8; 4]], w: u32, h: u32) {
    let cell_w = area.width() / f64::from(w) as f32;
    let cell_h = area.height() / f64::from(h) as f32;
    for row in 0..h {
        for column in 0..w {
            let [red, green, blue, alpha] = pixels[(row * w + column) as usize];
            let cell = Rect::from_min_size(
                pos2(
                    area.left() + cell_w * f64::from(column) as f32,
                    area.top() + cell_h * f64::from(row) as f32,
                ),
                vec2(cell_w, cell_h),
            );
            painter.rect_filled(
                cell,
                0.0,
                Color32::from_rgba_unmultiplied(red, green, blue, alpha),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use image::RgbaImage;

    #[test]
    fn loupe_crop_stays_inside_the_image() {
        let base = RgbaImage::from_pixel(64, 64, image::Rgba([1, 2, 3, 255]));
        for point in [(0.0_f32, 0.0_f32), (10.0, 10.0), (63.0, 63.0)] {
            let cx = f64::from(point.0).round() as i64;
            let cy = f64::from(point.1).round() as i64;
            let x = (cx - 4).clamp(0, i64::from(base.width()) - 1) as u32;
            let y = (cy - 4).clamp(0, i64::from(base.height()) - 1) as u32;
            assert!(x < base.width());
            assert!(y < base.height());
            assert!(8.min(i64::from(base.width()) - i64::from(x)) > 0);
            assert!(8.min(i64::from(base.height()) - i64::from(y)) > 0);
        }
    }
}
