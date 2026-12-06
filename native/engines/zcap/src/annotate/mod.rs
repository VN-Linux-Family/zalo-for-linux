//! Annotation model and CPU rasterization used for the exported image.

mod model;
mod render;

pub use model::{Annotation, PointF, Selection, Tool};
pub use render::{mosaic, render_crop};
