//! Reading solid shapes of a movie as stage rectangles and flat colours.

use crate::ui_layout::UiLayoutError;
use crate::ui_layout::outline;
use crate::ui_layout::values::{ColorTransform, Shape};

const OPAQUE: f32 = 255.0;

/// A rectangle in stage pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StageRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl StageRect {
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }
}

/// The stage rectangle the fill of the shape at `key` covers, without any stroke; it must not be
/// rotated or skewed.
pub fn stage_rect(movie: &str, key: &str, shape: &Shape) -> Result<StageRect, UiLayoutError> {
    let matrix = shape.placement.world.matrix;
    if !matrix.is_axis_aligned() {
        return Err(UiLayoutError::unresolved(
            movie,
            key,
            "the shape is rotated or skewed",
        ));
    }
    let [xmin, ymin, xmax, ymax] = shape.edge_bounds;
    let (x0, y0) = matrix.apply(xmin, ymin);
    let (x1, y1) = matrix.apply(xmax, ymax);
    Ok(StageRect {
        x: x0.min(x1),
        y: y0.min(y1),
        w: (x1 - x0).abs(),
        h: (y1 - y0).abs(),
    })
}

/// One box a shape paints, in stage pixels, and its colour `[r, g, b, a]` (0 to 1) as shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StageBox {
    pub rect: StageRect,
    pub colour: [f32; 4],
}

/// The boxes the outline of the shape at `key` paints at its world placement, fills and strokes,
/// each in its colour after the shape's colour transform; it must not be rotated, skewed or scaled
/// to nothing.
pub fn outline_boxes(
    movie: &str,
    key: &str,
    shape: &Shape,
) -> Result<Vec<StageBox>, UiLayoutError> {
    let placement = &shape.placement.world;
    let matrix = placement.matrix;
    if !matrix.is_axis_aligned() {
        return Err(UiLayoutError::unresolved(
            movie,
            key,
            "the shape is rotated or skewed",
        ));
    }
    if matrix.a == 0.0 || matrix.d == 0.0 {
        return Err(UiLayoutError::unresolved(
            movie,
            key,
            "the shape is scaled to nothing",
        ));
    }
    let stage_pixel = |scale: f32| 1.0 / scale.abs();
    let parts = outline::parts(shape, [stage_pixel(matrix.a), stage_pixel(matrix.d)])
        .map_err(|error| UiLayoutError::unresolved(movie, key, error.to_string()))?;
    Ok(parts
        .iter()
        .map(|part| {
            let [x0, y0, x1, y1] = matrix.bounds(part.rect);
            StageBox {
                rect: StageRect {
                    x: x0,
                    y: y0,
                    w: x1 - x0,
                    h: y1 - y0,
                },
                colour: transformed(
                    part.colour.map(|channel| f32::from(channel) / OPAQUE),
                    placement.color,
                ),
            }
        })
        .collect())
}

fn transformed(colour: [f32; 4], transform: ColorTransform) -> [f32; 4] {
    let mut shown = [0.0; 4];
    for channel in 0..4 {
        let added = transform.add[channel] / OPAQUE;
        shown[channel] = (colour[channel] * transform.mult[channel] + added).clamp(0.0, 1.0);
    }
    shown
}

/// The colour `[r, g, b, a]` (0 to 1) of a shape filled with one solid colour.
pub fn solid_fill(movie: &str, key: &str, shape: &Shape) -> Result<[f32; 4], UiLayoutError> {
    match shape.fills.as_slice() {
        [fill] if fill.kind == "solid" => fill
            .color
            .map(|rgba| rgba.map(|channel| f32::from(channel) / OPAQUE))
            .ok_or_else(|| UiLayoutError::unresolved(movie, key, "the fill has no colour")),
        _ => Err(UiLayoutError::unresolved(
            movie,
            key,
            "the shape is not one solid fill",
        )),
    }
}

/// [`solid_fill`] after the colour transform the shape is shown with.
pub fn shown_fill(movie: &str, key: &str, shape: &Shape) -> Result<[f32; 4], UiLayoutError> {
    let fill = solid_fill(movie, key, shape)?;
    Ok(shape.placement.world.color.apply(fill))
}
