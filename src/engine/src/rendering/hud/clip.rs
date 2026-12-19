//! Flattens a sprite's timeline from the layout into one list of solid rectangles per frame.
//!
//! The clip's direct children are placed per frame from their instance life and track. Their own
//! children are shown as the sprite starts: nested timelines play from their first frame, which is
//! the only frame these clips use. Each shape is drawn as the boxes of its outline
//! ([`outline::parts`]); a shape that is never shown is not read. Coordinates are relative to the
//! clip's origin.

use crate::ui_layout::outline::{self, OutlineError};
use crate::ui_layout::values::{ColorTransform, LocalPlacement, Matrix, Placement};
use crate::ui_layout::{Movie, UiLayoutError};

const OPAQUE: f32 = 255.0;

const RIGHT_ANGLE_TOLERANCE: f32 = 1e-3;

/// A solid rectangle of one frame: its colour is the colour of the shape's fill or stroke times the
/// colour transforms of the chain, its alpha likewise.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClipRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub colour: [f32; 3],
    pub alpha: f32,
}

#[derive(Debug, thiserror::Error)]
pub enum ClipError {
    #[error(transparent)]
    Layout(#[from] UiLayoutError),
    #[error("the clip '{0}' has labelled frames, which the flattening does not handle")]
    Labelled(String),
    #[error("'{0}' is rotated by something other than a right angle, so it is no rectangle")]
    NotARectangle(String),
    #[error("'{path}' cannot be drawn as rectangles: {source}")]
    Outline { path: String, source: OutlineError },
}

impl ClipError {
    /// The error as a layout failure of the clip at `key` in `movie`.
    pub fn into_layout(self, movie: &str, key: &str) -> UiLayoutError {
        match self {
            Self::Layout(error) => error,
            other => UiLayoutError::unresolved(movie, key, other.to_string()),
        }
    }
}

#[derive(Clone, Copy)]
struct Chain {
    matrix: Matrix,
    color: ColorTransform,
}

impl Chain {
    /// The chain at the clip's own origin: no offset, and the colour transform the movie applies
    /// to the clip and everything above it.
    fn at_clip(color: ColorTransform) -> Self {
        Self {
            matrix: Matrix {
                a: 1.0,
                b: 0.0,
                c: 0.0,
                d: 1.0,
                tx: 0.0,
                ty: 0.0,
            },
            color,
        }
    }

    fn then(self, local: &LocalPlacement) -> Self {
        Self {
            matrix: compose(self.matrix, local.matrix),
            color: local.color.then(&self.color),
        }
    }
}

/// `parent` applied after `child`.
fn compose(parent: Matrix, child: Matrix) -> Matrix {
    Matrix {
        a: parent.a * child.a + parent.c * child.b,
        b: parent.b * child.a + parent.d * child.b,
        c: parent.a * child.c + parent.c * child.d,
        d: parent.b * child.c + parent.d * child.d,
        tx: parent.a * child.tx + parent.c * child.ty + parent.tx,
        ty: parent.b * child.tx + parent.d * child.ty + parent.ty,
    }
}

/// The placement of `placement` at `frame` of its parent's timeline, or `None` while it is not on
/// the display list.
fn local_at(placement: &Placement, frame: u32) -> Option<&LocalPlacement> {
    let [first, last] = placement.frames;
    if frame < first || frame > last {
        return None;
    }
    let keyed = placement
        .track()
        .iter()
        .rev()
        .find(|key| key.frame <= frame)
        .map(|key| &key.placement);
    Some(keyed.unwrap_or(&placement.local))
}

/// A path of the clip's subtree split into its view (`""` or `":3"`) and the child segments.
struct ClipPath {
    view: String,
    segments: Vec<String>,
}

impl ClipPath {
    fn parse(root: &str, path: &str) -> Option<Self> {
        let rest = path.strip_prefix(root)?;
        let (view, below) = match rest.find('/') {
            Some(slash) => rest.split_at(slash),
            None => (rest, ""),
        };
        let segments: Vec<String> = below
            .split('/')
            .filter(|part| !part.is_empty())
            .map(str::to_owned)
            .collect();
        let nested_view = segments.iter().skip(1).any(|segment| segment.contains(':'));
        (!segments.is_empty() && !nested_view).then(|| Self {
            view: view.to_owned(),
            segments,
        })
    }

    fn ancestor(&self, root: &str, depth: usize) -> String {
        format!("{root}{}/{}", self.view, self.segments[..depth].join("/"))
    }
}

fn is_not_a_shape(error: &UiLayoutError) -> bool {
    matches!(error, UiLayoutError::WrongKind { .. })
}

/// The rectangles of every frame `1..=frame_count` of the sprite at `root`, as frame lists indexed
/// from 0.
pub fn flatten_clip(
    movie: &Movie,
    root: &str,
    frame_count: u32,
) -> Result<Vec<Vec<ClipRect>>, ClipError> {
    if !movie.instance_timeline(root)?.labels.is_empty() {
        return Err(ClipError::Labelled(root.to_owned()));
    }
    let Some(at_clip) = clip_chain(movie, root)? else {
        return Ok(vec![Vec::new(); frame_count as usize]);
    };
    let mut shapes = Vec::new();
    for path in movie.paths_under(root) {
        let Some(parsed) = ClipPath::parse(root, &path) else {
            continue;
        };
        match movie.shape(&path) {
            Ok(shape) => shapes.push((path, parsed, shape)),
            Err(error) if is_not_a_shape(&error) => {}
            Err(error) => return Err(error.into()),
        }
    }

    let mut frames = vec![Vec::new(); frame_count as usize];
    for (path, parsed, shape) in &shapes {
        for (rects, frame) in frames.iter_mut().zip(1..) {
            let Some(chain) = chain_at(movie, root, at_clip, parsed, frame)? else {
                continue;
            };
            let parts =
                outline::parts(shape, outline::stage_pixel(&chain.matrix)).map_err(|source| {
                    ClipError::Outline {
                        path: path.clone(),
                        source,
                    }
                })?;
            for part in parts {
                let [red, green, blue, alpha] = chain
                    .color
                    .apply(part.colour.map(|channel| f32::from(channel) / OPAQUE));
                if alpha <= 0.0 {
                    continue;
                }
                let colour = [red, green, blue];
                if let Some(rect) = rectangle(path, part.rect, chain.matrix, colour, alpha)? {
                    rects.push(rect);
                }
            }
        }
    }
    Ok(frames)
}

/// The chain at the origin of the clip at `root`, or `None` when the clip or one of its ancestors
/// up to the movie root is hidden or not on the first frame of its parent, the frame every
/// timeline above the clip shows. The colour transform is the one the movie composes for the clip.
fn clip_chain(movie: &Movie, root: &str) -> Result<Option<Chain>, ClipError> {
    let ancestors = root
        .match_indices('/')
        .map(|(slash, _)| &root[..slash])
        .chain(std::iter::once(root));
    for key in ancestors {
        let placement = movie.placement(key)?;
        if !local_at(&placement, 1).is_some_and(|local| local.visible) {
            return Ok(None);
        }
    }
    let color = movie.placement(root)?.world.color;
    Ok(Some(Chain::at_clip(color)))
}

/// The composed transform of the shape's ancestors below the clip at `frame`, or `None` when one
/// is not shown.
fn chain_at(
    movie: &Movie,
    root: &str,
    at_clip: Chain,
    path: &ClipPath,
    frame: u32,
) -> Result<Option<Chain>, ClipError> {
    let mut chain = at_clip;
    for depth in 1..=path.segments.len() {
        let key = path.ancestor(root, depth);
        let placement = movie.placement(&key)?;
        let local = if depth == 1 {
            local_at(&placement, frame)
        } else {
            Some(&placement.local)
        };
        let Some(local) = local.filter(|local| local.visible) else {
            return Ok(None);
        };
        chain = chain.then(local);
    }
    Ok(Some(chain))
}

fn rectangle(
    path: &str,
    bounds: [f32; 4],
    matrix: Matrix,
    colour: [f32; 3],
    alpha: f32,
) -> Result<Option<ClipRect>, ClipError> {
    let scale = [matrix.a, matrix.b, matrix.c, matrix.d]
        .iter()
        .fold(0.0_f32, |largest, value| largest.max(value.abs()))
        .max(f32::MIN_POSITIVE);
    let tolerance = RIGHT_ANGLE_TOLERANCE * scale;
    let upright = matrix.b.abs() <= tolerance && matrix.c.abs() <= tolerance;
    let quarter_turn = matrix.a.abs() <= tolerance && matrix.d.abs() <= tolerance;
    if !upright && !quarter_turn {
        return Err(ClipError::NotARectangle(path.to_owned()));
    }
    let [xmin, ymin, xmax, ymax] = bounds;
    let corners = [
        matrix.apply(xmin, ymin),
        matrix.apply(xmax, ymax),
        matrix.apply(xmin, ymax),
        matrix.apply(xmax, ymin),
    ];
    let (mut left, mut top) = (f32::MAX, f32::MAX);
    let (mut right, mut bottom) = (f32::MIN, f32::MIN);
    for (x, y) in corners {
        left = left.min(x);
        right = right.max(x);
        top = top.min(y);
        bottom = bottom.max(y);
    }
    let (w, h) = (right - left, bottom - top);
    Ok((w > 0.0 && h > 0.0).then_some(ClipRect {
        x: left,
        y: top,
        w,
        h,
        colour,
        alpha,
    }))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::ui_layout::test_support::{
        assert_close, identity_color, instance, layout_with_movie, movie_json,
    };

    fn outlined_character(bounds: [f64; 4], start: [f64; 2], edges: &[[f64; 2]]) -> Value {
        json!({
            "kind": "shape", "bounds": bounds,
            "fills": [{"type": "solid", "color": [255, 255, 255, 255]}], "lines": [],
            "paths": [{"fillLeft": 0, "fillRight": 1, "line": 0, "start": start, "edges": edges}],
        })
    }

    fn shape_character([x0, y0, x1, y1]: [f64; 4]) -> Value {
        outlined_character(
            [x0, y0, x1, y1],
            [x0, y0],
            &[[x1, y0], [x1, y1], [x0, y1], [x0, y0]],
        )
    }

    fn sprite_character(frame_count: u32) -> Value {
        json!({"kind": "sprite", "frameCount": frame_count, "labels": {}})
    }

    fn at(mut value: Value, frames: [u32; 2], matrix: [f64; 6]) -> Value {
        value["frames"] = json!(frames);
        value["local"]["matrix"] = json!(matrix);
        value
    }

    fn fixture() -> crate::ui_layout::UiLayout {
        let mut grow = at(
            instance(2, "sprite", 0.0, 0.0),
            [2, 3],
            [1.0, 0.0, 0.0, 1.0, 10.0, 0.0],
        );
        grow["track"] = json!([
            {"frame": 2, "matrix": [1, 0, 0, 1, 10, 0], "color": identity_color(), "visible": true},
            {"frame": 3, "matrix": [2, 0, 0, 1, 20, 0], "color": identity_color(), "visible": true},
        ]);
        let mut turned = at(
            instance(2, "sprite", 0.0, 0.0),
            [3, 3],
            [0.0, 1.0, -1.0, 0.0, 0.0, 0.0],
        );
        turned["name"] = json!("turned");
        let parts = json!({
            "characters": {
                "1": sprite_character(3),
                "2": sprite_character(1),
                "3": shape_character([0.0, 0.0, 4.0, 2.0]),
            },
            "instances": {
                "Clip": instance(1, "sprite", 640.0, 360.0),
                "Clip:2/@1": grow,
                "Clip:2/@1/@1": instance(3, "shape", 0.0, 0.0),
                "Clip:3/@3": turned,
                "Clip:3/@3/@1": instance(3, "shape", 0.0, 0.0),
            },
        });
        layout_with_movie("Fixture", &movie_json("Fixture", &parts))
    }

    #[test]
    fn each_frame_lists_the_children_alive_then_placed_by_their_track() {
        let layout = fixture();
        let frames = flatten_clip(&layout.movie("Fixture").unwrap(), "Clip", 3).unwrap();
        assert_eq!(frames[0], []);
        let second = frames[1][0];
        assert_close(second.x, 10.0);
        assert_close(second.w, 4.0);
        let third = &frames[2];
        assert_close(third[0].x, 20.0);
        assert_close(third[0].w, 8.0);
        assert_close(third[0].h, 2.0);
    }

    #[test]
    fn a_quarter_turn_swaps_width_and_height() {
        let layout = fixture();
        let frames = flatten_clip(&layout.movie("Fixture").unwrap(), "Clip", 3).unwrap();
        let turned = frames[2][1];
        assert_close(turned.w, 2.0);
        assert_close(turned.h, 4.0);
    }

    #[test]
    fn a_piece_with_zero_alpha_is_dropped() {
        let mut layout_parts = json!({
            "characters": {
                "1": sprite_character(1),
                "3": shape_character([0.0, 0.0, 4.0, 2.0]),
            },
            "instances": {
                "Clip": instance(1, "sprite", 0.0, 0.0),
                "Clip/@1": instance(3, "shape", 0.0, 0.0),
            },
        });
        layout_parts["instances"]["Clip/@1"]["local"]["color"]["mult"] = json!([1, 1, 1, 0]);
        let layout = layout_with_movie("Fixture", &movie_json("Fixture", &layout_parts));
        let frames = flatten_clip(&layout.movie("Fixture").unwrap(), "Clip", 1).unwrap();
        assert_eq!(frames[0], []);
    }

    fn single_shape_clip(character: &Value) -> crate::ui_layout::UiLayout {
        let parts = json!({
            "characters": {"1": sprite_character(1), "3": character},
            "instances": {
                "Clip": instance(1, "sprite", 0.0, 0.0),
                "Clip/@1": instance(3, "shape", 0.0, 0.0),
            },
        });
        layout_with_movie("Fixture", &movie_json("Fixture", &parts))
    }

    #[test]
    fn a_shape_is_drawn_as_the_boxes_of_its_outline_not_as_its_bounds() {
        let hook = [
            [2.0, 0.0],
            [2.0, 6.0],
            [10.0, 6.0],
            [10.0, 8.0],
            [0.0, 8.0],
            [0.0, 0.0],
        ];
        let layout = single_shape_clip(&outlined_character(
            [0.0, 0.0, 10.0, 8.0],
            [0.0, 0.0],
            &hook,
        ));
        let frames = flatten_clip(&layout.movie("Fixture").unwrap(), "Clip", 1).unwrap();
        let boxes: Vec<[f32; 4]> = frames[0].iter().map(|r| [r.x, r.y, r.w, r.h]).collect();
        assert_eq!(boxes, [[0.0, 0.0, 2.0, 6.0], [0.0, 6.0, 10.0, 2.0]]);
    }

    #[test]
    fn a_hidden_piece_is_not_read_so_a_fill_it_could_not_draw_is_no_error() {
        let mut bitmap = shape_character([0.0, 0.0, 4.0, 2.0]);
        bitmap["fills"] = json!([{"type": "bitmap", "bitmap": 7}]);
        let mut layout_parts = json!({
            "characters": {"1": sprite_character(1), "2": sprite_character(1), "3": bitmap},
            "instances": {
                "Clip": instance(1, "sprite", 0.0, 0.0),
                "Clip/@1": instance(2, "sprite", 0.0, 0.0),
                "Clip/@1/@1": instance(3, "shape", 0.0, 0.0),
            },
        });
        let movie = |parts: &Value| layout_with_movie("Fixture", &movie_json("Fixture", parts));
        let shown = movie(&layout_parts);
        let error = flatten_clip(&shown.movie("Fixture").unwrap(), "Clip", 1).unwrap_err();
        assert!(matches!(error, ClipError::Outline { .. }), "{error}");
        layout_parts["instances"]["Clip/@1"]["local"]["visible"] = json!(false);
        let hidden = movie(&layout_parts);
        let frames = flatten_clip(&hidden.movie("Fixture").unwrap(), "Clip", 1).unwrap();
        assert_eq!(frames[0], []);
    }

    fn colour_of(mult: [f64; 4], add: [f64; 4]) -> Value {
        json!({"mult": mult, "add": add})
    }

    fn coloured_fill(mut character: Value, rgba: [u8; 4]) -> Value {
        character["fills"][0]["color"] = json!(rgba);
        character
    }

    #[test]
    fn a_fill_takes_the_colour_transform_of_every_level_of_its_chain() {
        let parts = json!({
            "characters": {
                "1": sprite_character(1),
                "2": sprite_character(1),
                "3": coloured_fill(shape_character([0.0, 0.0, 4.0, 2.0]), [200, 100, 50, 255]),
            },
            "instances": {
                "Clip": instance(1, "sprite", 0.0, 0.0),
                "Clip/@1": instance(2, "sprite", 0.0, 0.0),
                "Clip/@1/@1": instance(3, "shape", 0.0, 0.0),
            },
        });
        let mut parts = parts;
        parts["instances"]["Clip/@1"]["local"]["color"] = colour_of([0.5, 1.0, 0.5, 0.5], [0.0; 4]);
        parts["instances"]["Clip/@1/@1"]["local"]["color"] =
            colour_of([1.0, 0.5, 1.0, 1.0], [0.0, 0.0, 51.0, 0.0]);
        let layout = layout_with_movie("Fixture", &movie_json("Fixture", &parts));
        let frames = flatten_clip(&layout.movie("Fixture").unwrap(), "Clip", 1).unwrap();
        let rect = frames[0][0];
        assert_close(rect.colour[0], 200.0 / OPAQUE * 0.5);
        assert_close(rect.colour[1], 100.0 / OPAQUE * 0.5);
        assert_close(rect.colour[2], (50.0 + 51.0) / OPAQUE * 0.5);
        assert_close(rect.alpha, 0.5);
    }

    fn nested_clip() -> Value {
        json!({
            "characters": {
                "1": sprite_character(1),
                "2": sprite_character(1),
                "3": coloured_fill(shape_character([0.0, 0.0, 4.0, 2.0]), [100, 100, 100, 255]),
            },
            "instances": {
                "Group": instance(1, "sprite", 0.0, 0.0),
                "Group/Clip": instance(2, "sprite", 0.0, 0.0),
                "Group/Clip/@1": instance(3, "shape", 0.0, 0.0),
            },
        })
    }

    fn flatten_nested(parts: &Value) -> Vec<ClipRect> {
        let layout = layout_with_movie("Fixture", &movie_json("Fixture", parts));
        let mut frames = flatten_clip(&layout.movie("Fixture").unwrap(), "Group/Clip", 1).unwrap();
        frames.swap_remove(0)
    }

    #[test]
    fn the_colour_transform_the_movie_composes_for_the_clip_root_counts() {
        let mut parts = nested_clip();
        parts["instances"]["Group/Clip"]["world"]["color"] =
            colour_of([0.5, 1.0, 1.0, 0.5], [0.0, 102.0, 0.0, 0.0]);
        let rect = flatten_nested(&parts)[0];
        assert_close(rect.colour[0], 100.0 / OPAQUE * 0.5);
        assert_close(rect.colour[1], 100.0 / OPAQUE + 102.0 / OPAQUE);
        assert_close(rect.alpha, 0.5);
    }

    #[test]
    fn a_hidden_clip_root_or_ancestor_draws_nothing() {
        for hidden in ["Group", "Group/Clip"] {
            let mut parts = nested_clip();
            parts["instances"][hidden]["local"]["visible"] = json!(false);
            assert_eq!(flatten_nested(&parts), [], "{hidden}");
        }
        assert_eq!(flatten_nested(&nested_clip()).len(), 1);
    }

    #[test]
    fn a_clip_root_or_ancestor_not_on_its_parents_first_frame_draws_nothing() {
        for absent in ["Group", "Group/Clip"] {
            let mut parts = nested_clip();
            parts["instances"][absent]["frames"] = json!([2, 3]);
            assert_eq!(flatten_nested(&parts), [], "{absent}");
        }
    }

    #[test]
    fn an_ancestor_keyed_hidden_on_its_parents_first_frame_draws_nothing() {
        let mut parts = nested_clip();
        parts["instances"]["Group"]["frames"] = json!([1, 3]);
        parts["instances"]["Group"]["track"] = json!([
            {"frame": 1, "matrix": [1, 0, 0, 1, 0, 0], "color": identity_color(), "visible": false},
            {"frame": 2, "matrix": [1, 0, 0, 1, 0, 0], "color": identity_color(), "visible": true},
        ]);
        assert_eq!(flatten_nested(&parts), []);
    }

    #[test]
    fn a_stroke_is_drawn_in_its_line_colour_under_the_colour_transform() {
        let hairline = json!({
            "kind": "shape", "bounds": [0.0, 0.0, 10.0, 0.0],
            "fills": [], "lines": [{"width": 0, "color": [0, 255, 0, 255], "join": "miter", "miterLimit": 3, "startCap": "none", "endCap": "none"}],
            "paths": [{"fillLeft": 0, "fillRight": 0, "line": 1, "start": [0, 0],
                       "edges": [[10, 0]]}],
        });
        let mut parts = json!({
            "characters": {"1": sprite_character(1), "3": hairline},
            "instances": {
                "Clip": instance(1, "sprite", 0.0, 0.0),
                "Clip/@1": instance(3, "shape", 0.0, 0.0),
            },
        });
        parts["instances"]["Clip/@1"]["local"]["color"] =
            colour_of([1.0, 0.5, 1.0, 0.25], [0.0; 4]);
        let layout = layout_with_movie("Fixture", &movie_json("Fixture", &parts));
        let frames = flatten_clip(&layout.movie("Fixture").unwrap(), "Clip", 1).unwrap();
        assert_eq!(frames[0].len(), 1);
        let line = frames[0][0];
        assert_close(line.w, 10.0);
        assert_close(line.h, 1.0);
        assert_close(line.colour[1], 0.5);
        assert_close(line.alpha, 0.25);
    }

    #[test]
    fn a_shape_shown_in_some_frames_and_hidden_in_others_follows_its_track() {
        let key = |frame: u32, visible: bool, alpha: f64| {
            json!({"frame": frame, "matrix": [1, 0, 0, 1, 0, 0],
                   "color": colour_of([1.0, 1.0, 1.0, alpha], [0.0; 4]), "visible": visible})
        };
        let mut piece = at(
            instance(3, "shape", 0.0, 0.0),
            [1, 4],
            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        );
        piece["track"] = json!([key(1, true, 1.0), key(2, false, 1.0), key(3, true, 0.5)]);
        let parts = json!({
            "characters": {
                "1": sprite_character(4),
                "3": shape_character([0.0, 0.0, 4.0, 2.0]),
            },
            "instances": {"Clip": instance(1, "sprite", 0.0, 0.0), "Clip/@1": piece},
        });
        let layout = layout_with_movie("Fixture", &movie_json("Fixture", &parts));
        let frames = flatten_clip(&layout.movie("Fixture").unwrap(), "Clip", 4).unwrap();
        let alphas: Vec<Vec<f32>> = frames
            .iter()
            .map(|rects| rects.iter().map(|rect| rect.alpha).collect())
            .collect();
        assert_eq!(alphas, [vec![1.0], vec![], vec![0.5], vec![0.5]]);
    }

    #[test]
    fn a_skewed_piece_is_an_error_not_a_guess() {
        let parts = json!({
            "characters": {
                "1": sprite_character(1),
                "3": shape_character([0.0, 0.0, 4.0, 2.0]),
            },
            "instances": {
                "Clip": instance(1, "sprite", 0.0, 0.0),
                "Clip/@1": at(instance(3, "shape", 0.0, 0.0), [1, 1], [1.0, 0.5, 0.5, 1.0, 0.0, 0.0]),
            },
        });
        let layout = layout_with_movie("Fixture", &movie_json("Fixture", &parts));
        let error = flatten_clip(&layout.movie("Fixture").unwrap(), "Clip", 1).unwrap_err();
        assert!(matches!(error, ClipError::NotARectangle(_)));
    }
}
