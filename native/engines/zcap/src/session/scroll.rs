//! Multi-page (scroll) capture limits and page stitching.

use image::{Rgba, RgbaImage};

use crate::ui::CaptureOptions;

pub(super) const MAX_SCROLL_PAGES: usize = 200;
pub(super) const MAX_SCROLL_HEIGHT: u64 = 60_000;

pub(super) struct ScrollSession {
    pub(super) id: String,
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) w: u32,
    pub(super) h: u32,
    pub(super) scale: f32,
    pub(super) pages: Vec<RgbaImage>,
    pub(super) options: CaptureOptions,
}

pub(super) fn scroll_height(pages: &[RgbaImage], extra: u32) -> u64 {
    pages
        .iter()
        .map(|page| u64::from(page.height()))
        .sum::<u64>()
        + u64::from(extra)
}

pub(super) fn scroll_fits(pages: &[RgbaImage], page: &RgbaImage) -> bool {
    pages.len() < MAX_SCROLL_PAGES && scroll_height(pages, page.height()) <= MAX_SCROLL_HEIGHT
}

/// Join pages vertically, removing the row overlap between consecutive pages.
pub(super) fn stitch(pages: Vec<RgbaImage>) -> RgbaImage {
    let mut pages = pages.into_iter();
    let Some(mut output) = pages.next() else {
        return RgbaImage::new(1, 1);
    };
    for page in pages {
        let overlap = row_overlap(&output, &page);
        let mut combined =
            RgbaImage::new(output.width(), output.height() + page.height() - overlap);
        image::imageops::overlay(&mut combined, &output, 0, 0);
        let tail =
            image::imageops::crop_imm(&page, 0, overlap, page.width(), page.height() - overlap)
                .to_image();
        image::imageops::overlay(&mut combined, &tail, 0, i64::from(output.height()));
        output = combined;
    }
    output
}

fn row_overlap(a: &RgbaImage, b: &RgbaImage) -> u32 {
    let width = a.width().min(b.width());
    if width == 0 {
        return 0;
    }
    // Sample columns; comparing every pixel of every candidate is quadratic
    // in the page height and only adds noise for JPEG-ish desktop captures.
    let step = (width / 32).max(1);
    let max = a
        .height()
        .min(b.height())
        .saturating_sub(1)
        .min(a.height() * 3 / 4)
        .max(1);
    for overlap in (1..=max).rev() {
        let mut equal = true;
        for row in 0..overlap {
            let ay = a.height() - overlap + row;
            let by = row;
            let mut x = 0;
            while x < width {
                if !close(*a.get_pixel(x, ay), *b.get_pixel(x, by)) {
                    equal = false;
                    break;
                }
                x += step;
            }
            if !equal {
                break;
            }
        }
        if equal {
            return overlap;
        }
    }
    0
}

fn close(a: Rgba<u8>, b: Rgba<u8>) -> bool {
    a == b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stitched_pages_remove_exact_overlap() {
        let mut a = RgbaImage::new(10, 20);
        let mut b = RgbaImage::new(10, 20);
        for (x, y, p) in a.enumerate_pixels_mut() {
            *p = Rgba([x as u8, y as u8, 0, 255]);
        }
        for (x, y, p) in b.enumerate_pixels_mut() {
            *p = Rgba([x as u8, (y + 10) as u8, 0, 255]);
        }
        let out = stitch(vec![a, b]);
        assert_eq!(out.height(), 30);
        assert_eq!(*out.get_pixel(0, 20), Rgba([0, 20, 0, 255]));
    }

    #[test]
    fn scroll_limits_reject_runaway_sessions() {
        let tiny = RgbaImage::new(1, 1);
        let pages = vec![tiny; MAX_SCROLL_PAGES];
        assert!(!scroll_fits(&pages, &RgbaImage::new(1, 1)));

        let tall = vec![RgbaImage::new(1, MAX_SCROLL_HEIGHT as u32)];
        assert!(!scroll_fits(&tall, &RgbaImage::new(1, 1)));
        assert!(scroll_fits(&[], &RgbaImage::new(1, 1080)));
    }
}
