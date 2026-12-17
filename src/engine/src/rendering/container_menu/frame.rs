//! A pane's frame as `RepositionUpperBracketBars` draws it into a `lines` clip of the pane: a top
//! line broken for the header, a bottom line, and a short tick down from each end of the top line
//! and up from each end of the bottom line; no side lines.
//!
//! Read from the document, the function's literals, each the same wherever it is used: the line's
//! thickness 2, colour and alpha (`$1.graphics.lineStyle(0)`, `(1)`, `(2)`), the left end's x 0
//! in the pane (`moveTo(0)`, `lineTo(0)`), the top line's y 27.5 and the top ticks' ends at 31.5
//! (`moveTo(1)`, `lineTo(1)`), and the bottom ticks' length 4
//! (`(BracketBackground_mc.y + BracketBackground_mc.height) - 4`).
//!
//! Measured in the original, job 20261214-0953-cl_xfer_keys, at 1600x900, where the function
//! computes without a literal: the right end at the bracket background's `x + width` (633 px,
//! 633 predicted) and the bottom line at its `y + height` (651..652 px, 652 predicted), Flash's
//! bounds of that clip, which holds only an invisible guide rectangle and is not drawn itself
//! (no side lines); the top line's gap from the header clip's `x` (247 and 985 px, 246 and 984
//! predicted) to its `x + headerWidth`, the header's width up to its right arrow's far side, less
//! the second of the two values the function subtracts there, 0 and not 17 (482 and 1198 px, 482
//! and 1197 predicted, for the unfocused player header and the focused container header). Not
//! drawn: the gaps the function leaves for the pane-switch glyphs, which a keyboard does not show.
//!
//! The pane's panel, the dim the world shows through inside the frame, is the rectangle the
//! frame's outer lines bound, filled by [`panel_fill`]. (b) Measured in
//! the original at 1600x900, frames `wd4_gym_1` and `oa_open` of `20261215-0736-cl_world_dim4` and
//! `20261215-0207-cl_open_rows_a`: the container's fill runs from 967.3 to 1368.8 px, 401.5 wide.
//! The frame's lines give 967.7 to 1369.0, 401.3; the guide rectangle alone, which starts at the
//! bracket background 1 stage unit right of the pane, gives 968.9 to 1369.0, 400.1, so its left
//! edge is not the fill's. The player's fill starts at 231.5 px, the frame's 231.7.

use egui::{Color32, Painter, Pos2, Rect, Stroke};

use super::layout::{HeaderLayout, MOVIE};
use crate::rendering::scaleform::paint::{fill, panel_fill};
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
/// Which of the two values the function subtracts from the gap's end the original showed: the
/// second, 0, not 17 (see the module comment). The two are not meant to agree: the function
/// subtracts each in its own branch, which the document does not tell apart.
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
                $crate::rendering::container_menu::frame::PER_PANE,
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
                $crate::rendering::container_menu::frame::PER_PANE,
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

/// The one number the `count` values of the literal list `key` all are.
fn same(layout: &UiLayout, key: &LiteralKey, count: usize) -> Result<f64, UiLayoutError> {
    let first = layout.lit_number(key, 0)?;
    for index in 1..count {
        if !equal(layout.lit_number(key, index)?, first) {
            return Err(UiLayoutError::unresolved(
                key.movie,
                key.path,
                "the frame's uses of this value differ",
            ));
        }
    }
    Ok(first)
}

impl FrameStyle {
    fn resolve(layout: &UiLayout, keys: &FrameStyleKeys) -> Result<Self, UiLayoutError> {
        let same = |key: &LiteralKey, count: usize| same(layout, key, count);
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
            bottom_tick_end: bottom - same(layout, &keys.bottom_tick, PER_PANE)? as f32,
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

    /// The rectangle the frame's outer lines bound.
    fn panel(&self) -> Rect {
        Rect::from_min_max(
            Pos2::new(self.left, self.top),
            Pos2::new(self.right, self.bottom),
        )
    }

    /// The panel's fill, which goes under everything the pane draws.
    fn paint_panel(&self, painter: &Painter, tint: Color32) {
        fill(painter, self.panel(), panel_fill(tint));
    }

    /// Paints the pane's frame around its header: the panel under everything, the header's
    /// `title`, then the lines broken around it. Returns the width the title took.
    pub fn paint_chrome(
        &self,
        painter: &Painter,
        header: &HeaderLayout,
        title: &str,
        tint: Color32,
    ) -> f32 {
        self.paint_panel(painter, tint);
        let painted = header.text.paint(painter, title, tint);
        let text_width = painted.run.1 - painted.run.0;
        self.paint(painter, header, text_width, tint);
        text_width
    }

    fn paint(&self, painter: &Painter, header: &HeaderLayout, text_width: f32, tint: Color32) {
        let stroke = Stroke::new(self.stroke_width, self.shade.colour(tint));
        for segment in self.segments(header, text_width) {
            painter.line_segment(segment, stroke);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::rendering::scaleform::fonts::{PipBoyFonts, Weight};
    use crate::rendering::scaleform::scaleform_text::{FieldSpec, TextAutoSize};
    use crate::ui_layout::scaleform_text::FieldGeometry;
    use crate::ui_layout::test_support::{FIXTURE_METRICS, instance, synthesized_layout};

    static STYLE: FrameStyleKeys = FrameStyleKeys::of(MOVIE);
    static PANE: FrameKeys = frame_keys!("TestPane_mc", "TestBracket_mc", "TestHeader");

    fn values(values: &[f64]) -> Value {
        json!({ "values": values })
    }

    /// The frame of a pane at (100, 50) whose bracket background, a square guide, is at (110, 80),
    /// with invented literals of the function's shape after `change`: top line at 20, top ticks
    /// down to 26, bottom ticks 5 long.
    fn frame(change: impl FnOnce(&mut Value)) -> Result<PaneFrame, UiLayoutError> {
        let mut literals = json!({
            (STYLE.thickness.path): values(&[3.0, 3.0]),
            (STYLE.colour.path): values(&[65_280.0, 65_280.0]),
            (STYLE.alpha.path): values(&[0.5, 0.5]),
            (STYLE.move_x.path): values(&[1.0; MOVE_TO_X]),
            (STYLE.move_y.path): values(&[26.0, 20.0, 20.0, 26.0, 20.0, 20.0]),
            (STYLE.line_x.path): values(&[1.0; LINE_TO_X]),
            (STYLE.line_y.path): values(&[
                20.0, 20.0, 20.0, 20.0, 20.0, 26.0, 20.0, 20.0, 20.0, 20.0, 20.0, 26.0,
            ]),
            (PANE.bottom_tick.path): values(&[5.0, 5.0]),
            (PANE.gap_end_trim.path): values(&[9.0, 2.0]),
        });
        change(&mut literals);
        let overlay = json!({
            "literals": literals,
            "instances": {
                (PANE.pane.path): instance(1, "sprite", 100.0, 50.0),
                (PANE.bracket.path): instance(1, "sprite", 110.0, 80.0),
                (PANE.guide.path): instance(2, "shape", 110.0, 80.0),
            },
        });
        let layout = synthesized_layout(&[&STYLE, &PANE], &[(MOVIE, overlay)]);
        PaneFrame::resolve(&layout, &STYLE, &PANE)
    }

    #[test]
    fn the_frame_takes_its_style_and_its_pane_ends_from_the_functions_literals() {
        let frame = frame(|_| {}).unwrap();

        assert_eq!(frame.stroke_width, 3.0);
        assert_eq!(
            frame.shade,
            Shade::of(
                [0, 255, 0, 128],
                &crate::ui_layout::values::ColorTransform {
                    mult: [1.0; 4],
                    add: [0.0; 4],
                }
            )
        );
        assert_eq!(
            (frame.left, frame.top, frame.top_tick_end),
            (101.0, 70.0, 76.0)
        );
        assert_eq!(frame.bottom - frame.bottom_tick_end, 5.0);
        assert_eq!(frame.gap_end_trim, 2.0, "the second of the gap-end values");
        assert!(frame.right > 110.0 && frame.bottom > 80.0, "{frame:?}");
        assert_eq!(
            frame.right - 110.0,
            frame.bottom - 80.0,
            "the square guide's width and height past the bracket's position"
        );
    }

    #[test]
    fn the_panel_is_the_frames_rectangle_filled_with_a_share_of_the_tint_at_the_measured_alpha() {
        let frame = frame(|_| {}).unwrap();
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("panel"),
            ));
            frame.paint_panel(&painter, Color32::from_rgb(20, 250, 100));
        });
        output.textures_delta.clear();

        let rects: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect) => Some((rect.rect, rect.fill)),
                _ => None,
            })
            .collect();

        assert_eq!(
            rects,
            [(
                Rect::from_min_max(Pos2::new(101.0, 70.0), Pos2::new(frame.right, frame.bottom)),
                Color32::from_rgba_unmultiplied(4, 54, 22, 154)
            )]
        );
    }

    fn header_in_default_fonts() -> (egui::Context, HeaderLayout) {
        let defaults = egui::FontDefinitions::default();
        let bytes = defaults.font_data["Ubuntu-Light"].font.to_vec();
        let ctx = egui::Context::default();
        ctx.set_fonts(PipBoyFonts::new(bytes.clone(), bytes).definitions());
        let field = crate::ui_layout::test_support::text_field([0.0, 0.0, 200.0, 30.0], 20.0);
        let text = FieldSpec {
            geometry: FieldGeometry::of(&field, FIXTURE_METRICS),
            weight: Weight::Regular,
            shade: Shade::WHITE,
            auto_size: TextAutoSize::Shrink,
            field_auto_size: None,
        };
        (ctx, HeaderLayout::fixture(text))
    }

    #[test]
    fn a_pane_paints_its_panel_before_its_header_text_and_its_lines_after_both() {
        let frame = frame(|_| {}).unwrap();
        let (ctx, header) = header_in_default_fonts();
        let mut width = 0.0;
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("pane"),
            ));
            width = frame.paint_chrome(&painter, &header, "Bin", Color32::WHITE);
        });
        output.textures_delta.clear();

        let kinds: Vec<_> = output
            .shapes
            .iter()
            .map(|clipped| match &clipped.shape {
                egui::Shape::Rect(_) => "panel",
                egui::Shape::Text(_) => "text",
                egui::Shape::LineSegment { .. } => "line",
                other => panic!("an unexpected shape {other:?}"),
            })
            .collect();

        assert_eq!(kinds[..2], ["panel", "text"], "{kinds:?}");
        assert_eq!(kinds[2..], ["line"; 7]);
        assert!(width > 0.0, "the title took no room");
    }

    fn refused(change: impl FnOnce(&mut Value), naming: &str) {
        let error = frame(change).unwrap_err().to_string();
        assert!(error.contains(naming), "{naming} in {error}");
    }

    #[test]
    fn a_value_that_differs_between_its_uses_is_refused() {
        refused(
            |literals| literals[STYLE.colour.path] = values(&[65_280.0, 255.0]),
            "lineStyle(1)",
        );
        refused(
            |literals| literals[PANE.bottom_tick.path] = values(&[5.0, 6.0]),
            "height)-",
        );
    }

    #[test]
    fn a_point_off_the_top_line_and_the_ticks_is_refused() {
        refused(
            |literals| literals[STYLE.move_y.path]["values"][0] = json!(40.0),
            "a y other than",
        );
        refused(
            |literals| literals[STYLE.line_x.path] = values(&[4.0; LINE_TO_X]),
            "two x",
        );
    }

    #[test]
    fn a_scaled_pane_is_refused() {
        let mut scaled = instance(1, "sprite", 100.0, 50.0);
        scaled["world"]["matrix"][0] = json!(2.0);
        let overlay = json!({ "instances": { (PANE.pane.path): scaled } });
        let layout = synthesized_layout(&[&STYLE, &PANE], &[(MOVIE, overlay)]);

        let error = PaneFrame::resolve(&layout, &STYLE, &PANE).unwrap_err();

        assert!(error.to_string().contains("scaled"), "{error}");
    }
}
