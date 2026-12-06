//! Annotation types and selection geometry.

use image::Rgba;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Rect,
    Ellipse,
    Arrow,
    Line,
    Doodle,
    Mosaic,
    Text,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointF {
    pub x: f32,
    pub y: f32,
}

impl PointF {
    #[must_use]
    pub fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone)]
pub struct Annotation {
    pub tool: Tool,
    pub start: PointF,
    pub end: PointF,
    pub points: Vec<PointF>,
    pub color: Rgba<u8>,
    pub width: f32,
    pub text: String,
    pub font_size: f32,
}

impl Annotation {
    #[must_use]
    pub fn shape(tool: Tool, start: PointF, end: PointF, color: Rgba<u8>, width: f32) -> Self {
        Self {
            tool,
            start,
            end,
            points: Vec::new(),
            color,
            width,
            text: String::new(),
            font_size: 18.0,
        }
    }

    #[must_use]
    pub fn text(start: PointF, text: String, color: Rgba<u8>, font_size: f32) -> Self {
        Self {
            tool: Tool::Text,
            start,
            end: start,
            points: Vec::new(),
            color,
            width: 1.0,
            text,
            font_size,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Selection {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Selection {
    #[must_use]
    pub fn normalized(self) -> Self {
        let x = self.x.min(self.x + self.w);
        let y = self.y.min(self.y + self.h);
        Self {
            x,
            y,
            w: self.w.abs(),
            h: self.h.abs(),
        }
    }

    #[must_use]
    pub fn right(self) -> f32 {
        self.x + self.w
    }

    #[must_use]
    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    #[must_use]
    pub fn contains(self, p: PointF) -> bool {
        let s = self.normalized();
        p.x >= s.x && p.x <= s.x + s.w && p.y >= s.y && p.y <= s.y + s.h
    }
}
