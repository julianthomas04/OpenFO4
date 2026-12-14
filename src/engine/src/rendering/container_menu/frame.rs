//! A pane's frame as `RepositionUpperBracketBars` draws it into a `lines` clip of the pane: a top
//! line broken for the header, a bottom line, and a short tick down from each end of the top line
//! and up from each end of the bottom line; no side lines. The bracket background clip it
//! measures holds only an invisible guide rectangle, which is not drawn.
//!
//! Its constants are the function's literals: the line style, the top line's and the ticks' y in
//! the pane, the tick of the bottom line and the left end. What the function computes without a
//! literal is read as Flash's `x + width` and `y + height` of the bracket background, the same
//! terms its literal `(BracketBackground_mc.y + BracketBackground_mc.height) - 4` names: the
//! bottom line lies at the background's `y + height` and the top line's right end at its
//! `x + width` (measured in the original, job 20261214-0953-cl_xfer_keys, at 1600x900: bottom
//! line 651..652 px and right end 633 px, against 652 and 633 predicted). The gap of the top line
//! runs from the header clip's `x` to `x + headerWidth`, the header's width up to its right
//! arrow's far side; of the two values the function subtracts from the gap's end, 17 and 0, the
//! original showed 0 for the unfocused player header and the focused container header (gap ends
//! 482 and 1198 px against 482 and 1197 predicted). Not drawn: the gaps the function leaves for
//! the pane-switch glyphs, which a keyboard does not show.

use egui::{Color32, Painter, Pos2, Stroke};

use super::layout::{HeaderLayout, MOVIE};
use crate::rendering::scaleform::shapes::{OutlinedShape, Shade};
use crate::ui_layout::values::Matrix;
use crate::ui_layout::{
    LiteralKey, PlacementKey, ShapeKey, UiLayout, UiLayoutError, key_check_fields,
};

const FUNCTION: &str = "ContainerMenu.RepositionUpperBracketBars";
/// How many panes the function draws a frame for, each with its own line style.
const PANES: usize = 2;
/// How many points the function moves to and draws to with a constant coordinate.
const MOVE_TO_X: usize = 4;
const MOVE_TO_Y: usize = 6;
const LINE_TO_X: usize = 4;
const LINE_TO_Y: usize = 12;
/// How many values a pane's bottom tick and gap end each name: one per use.
pub(super) const PER_PANE: usize = 2;
/// The value of the gap-end literal the original showed: 0, not 17.
const GAP_END_TRIM_INDEX: usize = 1;

/// The function's literals shared by both panes.
pub struct FrameStyleKeys {
    thickness: LiteralKey,
    colour: LiteralKey,
    alpha: LiteralKey,
    move_x: LiteralKey,
    move_y: LiteralKey,
    line_x: LiteralKey,
    line_y: LiteralKey,
}

key_check_fields!(FrameStyleKeys {
    thickness,
    colour,
    alpha,
    move_x,
    move_y,
    line_x,
    line_y
});

impl FrameStyleKeys {
    pub const fn of(movie: &'static str) -> Self {
        Self {
            thickness: LiteralKey::new(
                movie,
                "ContainerMenu.RepositionUpperBracketBars#$1.graphics.lineStyle(0)",
                PANES,
            ),
            colour: LiteralKey::new(
                movie,
                "ContainerMenu.RepositionUpperBracketBars#$1.graphics.lineStyle(1)",
                PANES,
            ),
            alpha: LiteralKey::new(
                movie,
                "ContainerMenu.RepositionUpperBracketBars#$1.graphics.lineStyle(2)",
                PANES,
            ),
            move_x: LiteralKey::new(
                movie,
                "ContainerMenu.RepositionUpperBracketBars#$1.graphics.moveTo(0)",
                MOVE_TO_X,
            ),
            move_y: LiteralKey::new(
                movie,
                "ContainerMenu.RepositionUpperBracketBars#$1.graphics.moveTo(1)",
                MOVE_TO_Y,
            ),
            line_x: LiteralKey::new(
                movie,
                "ContainerMenu.RepositionUpperBracketBars#$1.graphics.lineTo(0)",
                LINE_TO_X,
            ),
            line_y: LiteralKey::new(
                movie,
                "ContainerMenu.RepositionUpperBracketBars#$1.graphics.lineTo(1)",
                LINE_TO_Y,
            ),
        }
    }
}

/// One pane's clips and literals.
pub struct FrameKeys {
    /// The pane clip the `lines` clip is drawn into.
    pub pane: PlacementKey,
    /// The bracket background clip whose position and size the frame follows.
    pub bracket: PlacementKey,
    /// The background's invisible guide rectangle, which gives the clip its size.
    pub guide: ShapeKey,
    pub bottom_tick: LiteralKey,
    pub gap_end_trim: LiteralKey,
}

key_check_fields!(FrameKeys {
    pane,
    bracket,
    guide,
    bottom_tick,
    gap_end_trim
});

macro_rules! frame_keys {
    ($pane:literal, $bracket:literal, $header:literal) => {
        FrameKeys {
            pane: PlacementKey::new(MOVIE, concat!("[ContainerMenu]/", $pane)),
            bracket: PlacementKey::new(MOVIE, concat!("[ContainerMenu]/", $pane, "/", $bracket)),
            guide: ShapeKey::new(
                MOVIE,
                concat!("[ContainerMenu]/", $pane, "/", $bracket, "/@1/@1"),
            ),
            bottom_tick: LiteralKey::new(
                MOVIE,
                concat!(
                    "ContainerMenu.RepositionUpperBracketBars#(",
                    $pane,
                    ".",
                    $bracket,
                    ".y+",
                    $pane,
                    ".",
                    $bracket,
                    ".height)-"
                ),
                super::frame::PER_PANE,
            ),
            gap_end_trim: LiteralKey::new(
                MOVIE,
                concat!(
                    "ContainerMenu.RepositionUpperBracketBars#(",
                    $pane,
                    ".",
                    $header,
                    ".x+",
                    $pane,
                    ".",
                    $header,
                    ".headerWidth)-"
                ),
                super::frame::PER_PANE,
            ),
        }
    };
}
pub(super) use frame_keys;

/// A pane's frame resolved in the menu clip's space.
#[derive(Debug, Clone, PartialEq)]
pub struct PaneFrame {
    left: f32,
    right: f32,
    top: f32,
    top_tick_end: f32,
    bottom: f32,
    bottom_tick_end: f32,
    gap_end_trim: f32,
    stroke_width: f32,
    shade: Shade,
}

/// The constants the function draws every frame with, in the pane's space.
struct FrameStyle {
    thickness: f32,
    rgba: [u8; 4],
    left: f32,
    top: f32,
    tick_end: f32,
}

/// Whether two literals are the same number: the document's constants compare exactly.
fn equal(a: f64, b: f64) -> bool {
    a.total_cmp(&b).is_eq()
}

impl FrameStyle {
    fn resolve(layout: &UiLayout, keys: &FrameStyleKeys) -> Result<Self, UiLayoutError> {
        let same = |key: &LiteralKey, count: usize| -> Result<f64, UiLayoutError> {
            let first = layout.lit_number(key, 0)?;
            for index in 1..count {
                if !equal(layout.lit_number(key, index)?, first) {
                    return Err(UiLayoutError::unresolved(
                        key.movie,
                        key.path,
                        "the panes' frames differ in this value",
                    ));
                }
            }
            Ok(first)
        };
        let ys = |key: &LiteralKey, count: usize| -> Result<Vec<f64>, UiLayoutError> {
            (0..count)
                .map(|index| layout.lit_number(key, index))
                .collect()
        };
        let colour = same(&keys.colour, PANES)? as u32;
        let alpha = same(&keys.alpha, PANES)?;
        let [_, r, g, b] = colour.to_be_bytes();
        let top = layout.lit_number(&keys.line_y, 0)?;
        let tick_end = layout.lit_number(&keys.move_y, 0)?;
        let known = |value: &f64| equal(*value, top) || equal(*value, tick_end);
        if !ys(&keys.move_y, MOVE_TO_Y)?.iter().all(known)
            || !ys(&keys.line_y, LINE_TO_Y)?.iter().all(known)
        {
            return Err(UiLayoutError::unresolved(
                MOVIE,
                FUNCTION,
                "the frame draws at a y other than its top line's and its ticks' ends",
            ));
        }
        let left = same(&keys.move_x, MOVE_TO_X)?;
        if !equal(same(&keys.line_x, LINE_TO_X)?, left) {
            return Err(UiLayoutError::unresolved(
                MOVIE,
                FUNCTION,
                "the frame's ticks lie at two x",
            ));
        }
        Ok(Self {
            thickness: same(&keys.thickness, PANES)? as f32,
            rgba: [r, g, b, (alpha * 255.0).round().clamp(0.0, 255.0) as u8],
            left: left as f32,
            top: top as f32,
            tick_end: tick_end as f32,
        })
    }
}

impl PaneFrame {
    pub fn resolve(
        layout: &UiLayout,
        style: &FrameStyleKeys,
        keys: &FrameKeys,
    ) -> Result<Self, UiLayoutError> {
        let style = FrameStyle::resolve(layout, style)?;
        let pane = layout.get(&keys.pane)?.world;
        let moved = Matrix {
            tx: pane.matrix.tx,
            ty: pane.matrix.ty,
            ..Matrix::IDENTITY
        };
        if pane.matrix != moved {
            return Err(UiLayoutError::unresolved(
                keys.pane.movie,
                keys.pane.path,
                "the pane the frame is drawn into is scaled or rotated",
            ));
        }
        let origin = Pos2::new(pane.matrix.tx, pane.matrix.ty);
        let bracket = layout.get(&keys.bracket)?.world.matrix;
        let size = OutlinedShape::resolve(layout, &keys.guide)?.bounds().size();
        let bottom = bracket.ty + size.y;
        Ok(Self {
            left: origin.x + style.left,
            right: bracket.tx + size.x,
            top: origin.y + style.top,
            top_tick_end: origin.y + style.tick_end,
            bottom,
            bottom_tick_end: bottom - layout.lit_number(&keys.bottom_tick, 0)? as f32,
            gap_end_trim: layout.lit_number(&keys.gap_end_trim, GAP_END_TRIM_INDEX)? as f32,
            stroke_width: style.thickness,
            shade: Shade::of(style.rgba, &pane.color),
        })
    }

    /// The segments of the frame once the header shows a text `text_width` wide.
    pub fn segments(&self, header: &HeaderLayout, text_width: f32) -> [[Pos2; 2]; 7] {
        let point = Pos2::new;
        let gap_start = header.header_x;
        let gap_end = header.header_x + header.width(text_width) - self.gap_end_trim;
        [
            [
                point(self.left, self.top_tick_end),
                point(self.left, self.top),
            ],
            [point(self.left, self.top), point(gap_start, self.top)],
            [point(gap_end, self.top), point(self.right, self.top)],
            [
                point(self.right, self.top),
                point(self.right, self.top_tick_end),
            ],
            [
                point(self.left, self.bottom_tick_end),
                point(self.left, self.bottom),
            ],
            [
                point(self.left, self.bottom),
                point(self.right, self.bottom),
            ],
            [
                point(self.right, self.bottom),
                point(self.right, self.bottom_tick_end),
            ],
        ]
    }

    pub fn paint(&self, painter: &Painter, header: &HeaderLayout, text_width: f32, tint: Color32) {
        let stroke = Stroke::new(self.stroke_width, self.shade.colour(tint));
        for segment in self.segments(header, text_width) {
            painter.line_segment(segment, stroke);
        }
    }
}
