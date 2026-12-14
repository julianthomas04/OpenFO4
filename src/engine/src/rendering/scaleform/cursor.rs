//! The mouse cursor of the `CursorMenu` movie: one arrow shape, drawn at the pointer in a menu's
//! tint. The shape's fills are black and white; the tint turns the white into the menu's colour,
//! as it does for every interface shape, which leaves a dark outline around a tinted arrow.

use egui::{Color32, Painter, Pos2, Stroke};

use super::shapes::Shade;
use crate::ui_layout::values::{Edge, Matrix, Shape};
use crate::ui_layout::{ModuleKeys, ShapeKey, StageKey, UiLayout, UiLayoutError, key_check_fields};

pub const MOVIE: &str = "CursorMenu";

/// The keys of the cursor: the movie's stage, whose centre is where the movie rests the arrow, and
/// the arrow shape in the movie's own space, whose origin is the pointer's tip.
pub struct CursorKeys {
    pub stage: StageKey,
    pub shape: ShapeKey,
}

key_check_fields!(CursorKeys { stage, shape });

pub static KEYS: CursorKeys = CursorKeys {
    stage: StageKey::of(MOVIE),
    shape: ShapeKey::new(MOVIE, "[CursorMenu]/@2"),
};

fn validate(layout: &UiLayout) -> Result<(), UiLayoutError> {
    Cursor::resolve(layout).map(drop)
}

/// Every layout key the cursor reads, resolved at boot.
pub static LAYOUT_KEYS: ModuleKeys = ModuleKeys {
    keys: &[&KEYS],
    resolve: validate,
};

/// One filled convex region of the arrow, in the shape's own pixels.
#[derive(Debug, Clone, PartialEq)]
struct Region {
    points: Vec<Pos2>,
    shade: Shade,
}

/// The arrow resolved from the layout: its filled regions in paint order and its rest position.
#[derive(Debug, Clone, PartialEq)]
pub struct Cursor {
    rest: Pos2,
    regions: Vec<Region>,
}

impl Cursor {
    pub fn resolve(layout: &UiLayout) -> Result<Self, UiLayoutError> {
        let [xmin, ymin, xmax, ymax] = layout.get(&KEYS.stage)?.rect;
        if xmax <= xmin || ymax <= ymin {
            return Err(UiLayoutError::unresolved(
                MOVIE,
                KEYS.stage.path,
                "the stage has no area to rest the arrow in",
            ));
        }
        let shape = layout.get(&KEYS.shape)?;
        if shape.placement.world.matrix != Matrix::IDENTITY {
            return Err(UiLayoutError::unresolved(
                MOVIE,
                KEYS.shape.path,
                "the arrow is not at its movie's origin",
            ));
        }
        // (b) measured: vanilla rests the tip at the window centre, (800, 450) px of 1600x900 in jobs
        // 20261214-2057-cl_xfer_click2 and 20261214-2011-cl_ptr_rehearsal, frame pr_before_2; the
        // engine capture wp14/cursor showed (806, 439). The document's Cursor_mc position
        // (645.1, 351.4) contradicts that, so it is not used for the rest.
        Ok(Self {
            rest: Pos2::new(f32::midpoint(xmin, xmax), f32::midpoint(ymin, ymax)),
            regions: regions(&KEYS.shape, &shape)?,
        })
    }

    /// Where the movie rests the arrow's tip, in stage pixels.
    pub fn rest(&self) -> Pos2 {
        self.rest
    }

    /// Paints the arrow with its tip at `tip`, in the painter's space, in `tint`.
    pub fn paint(&self, painter: &Painter, tint: Color32, tip: Pos2) {
        for region in &self.regions {
            let points = region
                .points
                .iter()
                .map(|point| *point + tip.to_vec2())
                .collect();
            painter.add(egui::Shape::convex_polygon(
                points,
                region.shade.colour(tint),
                Stroke::NONE,
            ));
        }
    }
}

/// The filled regions of `shape`, one per path, in the order of their fill styles (a later style
/// paints over an earlier one). Each path must be a closed, straight-edged, convex run with a
/// solid fill on one side and no stroke: the egui painter fills nothing else.
fn regions(key: &ShapeKey, shape: &Shape) -> Result<Vec<Region>, UiLayoutError> {
    let unresolved = |reason: &str| UiLayoutError::unresolved(key.movie, key.path, reason);
    let mut regions = Vec::new();
    for path in &shape.paths {
        if path.line != 0 {
            return Err(unresolved("the arrow has a stroke"));
        }
        let style = match (path.fill_left, path.fill_right) {
            (style, 0) | (0, style) if style != 0 => style,
            _ => {
                return Err(unresolved(
                    "a path of the arrow does not have one fill side",
                ));
            }
        };
        let colour = shape
            .fills
            .get(style - 1)
            .and_then(|fill| fill.color)
            .ok_or_else(|| unresolved("a fill of the arrow is not a solid colour"))?;
        let mut points = vec![Pos2::from(path.start)];
        for edge in &path.edges {
            match edge {
                Edge::Straight(end) => points.push(Pos2::from(*end)),
                Edge::Curve(_) => return Err(unresolved("the arrow has a curved edge")),
            }
        }
        if points.len() < 4 || points.first() != points.last() {
            return Err(unresolved("a path of the arrow is not a closed polygon"));
        }
        points.pop();
        if !is_convex(&points) {
            return Err(unresolved("a region of the arrow is not convex"));
        }
        regions.push((
            style,
            Region {
                points,
                shade: Shade::of(colour, &shape.placement.world.color),
            },
        ));
    }
    regions.sort_by_key(|(style, _)| *style);
    Ok(regions.into_iter().map(|(_, region)| region).collect())
}

/// Whether the closed `points` turn the same way at every corner.
fn is_convex(points: &[Pos2]) -> bool {
    let turns = (0..points.len()).map(|index| {
        let before = points[index];
        let corner = points[(index + 1) % points.len()];
        let after = points[(index + 2) % points.len()];
        let (incoming, outgoing) = (corner - before, after - corner);
        incoming.x * outgoing.y - incoming.y * outgoing.x
    });
    let (mut left, mut right) = (false, false);
    for turn in turns {
        left |= turn > 0.0;
        right |= turn < 0.0;
    }
    !(left && right)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::ui_layout::test_support::{instance, layout_with_movie, movie_json};

    /// Two triangles of invented numbers: an outer one in the first fill, a smaller one in the
    /// second, listed in the opposite order so the sort by style is what orders them.
    fn arrow_paths() -> Value {
        json!([
            {"fillLeft": 0, "fillRight": 2, "line": 0, "start": [2, 2],
             "edges": [[2, 6], [6, 2], [2, 2]]},
            {"fillLeft": 1, "fillRight": 0, "line": 0, "start": [0, 0],
             "edges": [[0, 10], [10, 0], [0, 0]]},
        ])
    }

    fn layout_of(paths: &Value, stage: &Value) -> UiLayout {
        let movie = movie_json(
            MOVIE,
            &json!({
                "stage": stage.clone(),
                "characters": {"1": {
                    "kind": "shape", "bounds": [0, 0, 10, 10],
                    "fills": [{"type": "solid", "color": [0, 0, 0, 255]},
                              {"type": "solid", "color": [255, 255, 255, 255]}],
                    "lines": [], "paths": paths,
                }},
                "instances": {
                    "[CursorMenu]/@2": instance(1, "shape", 0.0, 0.0),
                },
            }),
        );
        layout_with_movie(MOVIE, &movie)
    }

    fn reason(layout: &UiLayout) -> String {
        Cursor::resolve(layout).unwrap_err().to_string()
    }

    #[test]
    fn the_arrow_rests_at_the_stage_centre_and_paints_its_fills_in_style_order() {
        let cursor =
            Cursor::resolve(&layout_of(&arrow_paths(), &json!([0, 0, 1280, 720]))).unwrap();

        assert_eq!(cursor.rest(), Pos2::new(640.0, 360.0));
        let fills: Vec<Shade> = cursor.regions.iter().map(|region| region.shade).collect();
        let black = Shade::of(
            [0, 0, 0, 255],
            &crate::ui_layout::values::ColorTransform::IDENTITY,
        );
        assert_eq!(fills, [black, Shade::WHITE]);
        assert_eq!(cursor.regions[1].points.len(), 3);
    }

    #[test]
    fn the_rest_follows_the_stage_size_it_is_read_from() {
        let cursor =
            Cursor::resolve(&layout_of(&arrow_paths(), &json!([0, 0, 1600, 900]))).unwrap();

        assert_eq!(cursor.rest(), Pos2::new(800.0, 450.0));
    }

    #[test]
    fn a_stage_with_no_area_is_refused_with_its_reason() {
        for stage in [
            json!([0, 0, 0, 720]),
            json!([0, 0, 1280, 0]),
            json!([640, 0, 0, 720]),
        ] {
            assert!(reason(&layout_of(&arrow_paths(), &stage)).contains("no area"));
        }
    }

    #[test]
    fn the_arrow_paints_at_its_tip_with_the_white_fill_in_the_tint() {
        let cursor =
            Cursor::resolve(&layout_of(&arrow_paths(), &json!([0, 0, 1280, 720]))).unwrap();
        let tint = Color32::from_rgb(25, 255, 51);
        let ctx = egui::Context::default();

        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {
            let painter = ctx.layer_painter(egui::LayerId::background());
            cursor.paint(&painter, tint, Pos2::new(100.0, 200.0));
        });

        output.textures_delta.clear();
        let painted: Vec<(Vec<Pos2>, Color32)> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Path(path) => Some((path.points.clone(), path.fill)),
                _ => None,
            })
            .collect();
        assert_eq!(painted.len(), 2);
        assert_eq!(painted[0].1, Color32::BLACK);
        assert_eq!(painted[1].1, tint);
        assert_eq!(
            painted[1].0,
            [
                Pos2::new(102.0, 202.0),
                Pos2::new(102.0, 206.0),
                Pos2::new(106.0, 202.0)
            ]
        );
    }

    #[test]
    fn an_arrow_the_painter_could_not_fill_is_refused_with_its_reason() {
        let with = |paths: Value| reason(&layout_of(&paths, &json!([0, 0, 1280, 720])));
        let edge = |edges: Value| json!([{"fillLeft": 1, "fillRight": 0, "line": 0, "start": [0, 0], "edges": edges}]);

        assert!(with(edge(json!([[0, 4, 4, 4], [0, 0]]))).contains("curved"));
        assert!(with(edge(json!([[0, 10], [10, 0]]))).contains("not a closed polygon"));
        assert!(with(edge(json!([[10, 10], [10, 0], [5, 4], [0, 0]]))).contains("not convex"));
        assert!(
            with(
                json!([{"fillLeft": 1, "fillRight": 1, "line": 0, "start": [0, 0],
                         "edges": [[0, 10], [10, 0], [0, 0]]}])
            )
            .contains("one fill side")
        );
        assert!(
            with(
                json!([{"fillLeft": 1, "fillRight": 0, "line": 1, "start": [0, 0],
                         "edges": [[0, 10], [10, 0], [0, 0]]}])
            )
            .contains("stroke")
        );
    }

    #[test]
    fn a_layout_without_the_cursor_movie_is_refused() {
        let layout = layout_with_movie("Other", &movie_json("Other", &json!({})));

        assert!(layout.validate(&[&LAYOUT_KEYS]).is_err());
    }
}
