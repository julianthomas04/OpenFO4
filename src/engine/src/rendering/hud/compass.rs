//! The compass bar: the baseline and end ticks of `CompassBar_mc`, and the background of
//! `CompassBGHolder_mc` as the movie shows it (authored hidden, so it draws nothing). Both are
//! flattened from the converted `HUDMenu` movie ([`super::clip`]) at their places on the stage and
//! move with `BottomCenterGroup_mc`, which the HUD locks to the bottom centre of the safe rect.

use super::clip::{ClipRect, flatten_clip};
use super::layout::Layout;
use super::quad::{PxRect, QuadBuilder};
use crate::rendering::game_settings::SafeZone;
use crate::rendering::safe_rect::{SafeRectAnchor, plain_origin};
use crate::ui_layout::{KeyGroup, Movie, PlacementKey, TimelineKey, UiLayout, UiLayoutError};

const MOVIE: &str = "HUDMenu";
const GROUP: PlacementKey = PlacementKey::new(MOVIE, "BottomCenterGroup_mc");

/// A static clip of the compass, read as its timeline and its place on the stage.
struct Piece {
    timeline: TimelineKey,
    placement: PlacementKey,
}

impl Piece {
    const fn new(path: &'static str) -> Self {
        Self {
            timeline: TimelineKey::new(MOVIE, path),
            placement: PlacementKey::new(MOVIE, path),
        }
    }
}

const BACKGROUND: Piece = Piece::new("BottomCenterGroup_mc/CompassWidget_mc/CompassBGHolder_mc");
const BAR: Piece = Piece::new("BottomCenterGroup_mc/CompassWidget_mc/CompassBar_mc");

/// The compass keys, checked at boot.
pub static KEYS: KeyGroup = KeyGroup(&[
    &GROUP,
    &BACKGROUND.timeline,
    &BACKGROUND.placement,
    &BAR.timeline,
    &BAR.placement,
]);

/// The compass as the movie authors it, in stage pixels.
#[derive(Debug)]
pub struct CompassSpec {
    /// Where the group the compass moves with is authored; the safe-rect anchor moves it from here.
    group_origin: (f32, f32),
    /// The rectangles of the background and then of the bar, in drawing order.
    rects: Vec<ClipRect>,
}

impl CompassSpec {
    pub fn resolve(layout: &UiLayout) -> Result<Self, UiLayoutError> {
        let movie = layout.movie(MOVIE)?;
        let mut rects = piece_rects(layout, &movie, &BACKGROUND)?;
        let bar = piece_rects(layout, &movie, &BAR)?;
        if bar.is_empty() {
            return Err(UiLayoutError::unresolved(
                MOVIE,
                BAR.timeline.path,
                "the compass bar shows nothing",
            ));
        }
        rects.extend(bar);
        Ok(Self {
            group_origin: plain_origin(layout, &GROUP)?,
            rects,
        })
    }

    /// Draws the compass with `BottomCenterGroup_mc` locked to the bottom centre of the safe rect.
    pub fn emit(&self, qb: &mut QuadBuilder, layout: &Layout, safe_zone: SafeZone) {
        let (dx, dy) = SafeRectAnchor::BottomCenter.shift(
            layout.visible_stage_rect(),
            safe_zone,
            self.group_origin,
        );
        for r in &self.rects {
            let (x, y) = layout.stage_point(r.x + dx, r.y + dy);
            let rect = PxRect {
                x,
                y,
                w: layout.s(r.w),
                h: layout.s(r.h),
            };
            qb.rect(rect, [r.colour[0], r.colour[1], r.colour[2], r.alpha]);
        }
    }
}

/// The rectangles a static piece shows, at its place on the stage.
fn piece_rects(
    layout: &UiLayout,
    movie: &Movie,
    piece: &Piece,
) -> Result<Vec<ClipRect>, UiLayoutError> {
    let path = piece.timeline.path;
    let frame_count = layout.get(&piece.timeline)?.frame_count;
    if frame_count != 1 {
        return Err(UiLayoutError::unresolved(
            MOVIE,
            path,
            format!("the clip has {frame_count} frames, but the compass draws it as a still"),
        ));
    }
    let (x, y) = plain_origin(layout, &piece.placement)?;
    let mut frames =
        flatten_clip(movie, path, frame_count).map_err(|error| error.into_layout(MOVIE, path))?;
    let mut rects = frames.swap_remove(0);
    for rect in &mut rects {
        rect.x += x;
        rect.y += y;
    }
    Ok(rects)
}

#[cfg(test)]
impl CompassSpec {
    /// A one-rect bar authored at the bottom centre of a 640 x 360 stage, for the scene tests.
    pub(super) fn synthetic() -> Self {
        Self {
            group_origin: (320.0, 340.0),
            rects: vec![ClipRect {
                x: 220.0,
                y: 330.0,
                w: 200.0,
                h: 2.0,
                colour: [1.0; 3],
                alpha: 1.0,
            }],
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::rendering::hud::quad::{HudVertex, recorded_rects};
    use crate::ui_layout::test_support::{assert_close, instance, layout_with_movie, movie_json};

    const SAFE: SafeZone = SafeZone { x: 50.0, y: 36.0 };

    /// A U-shaped bar of baseline 300 x 2 with 2 x 8 end ticks, 24 above a group at the bottom
    /// centre of the 1280 x 720 stage, and a background that is hidden as the game authors it.
    fn parts() -> Value {
        let bar_outline = json!({
            "fillLeft": 1, "fillRight": 0, "line": 0, "start": [150, -8],
            "edges": [[150, -2], [-150, -2], [-150, -8], [-152, -8], [-152, 0], [152, 0], [152, -8], [150, -8]],
        });
        let background_outline = json!({
            "fillLeft": 0, "fillRight": 1, "line": 0, "start": [-150, -22],
            "edges": [[150, -22], [150, 0], [-150, 0], [-150, -22]],
        });
        let sprite = json!({"kind": "sprite", "frameCount": 1, "labels": {}});
        let placed = |char: u32, kind: &str, x: f64, y: f64| {
            let mut value = instance(char, kind, 0.0, 0.0);
            value["world"]["matrix"] = json!([1, 0, 0, 1, x, y]);
            value
        };
        let mut hidden = placed(4, "sprite", 640.0, 660.0);
        hidden["local"]["visible"] = json!(false);
        json!({
            "characters": {
                "1": sprite, "2": sprite, "3": sprite, "4": sprite,
                "5": {"kind": "shape", "bounds": [-152, -8, 152, 0],
                      "fills": [{"type": "solid", "color": [255, 255, 255, 255]}],
                      "lines": [], "paths": [bar_outline]},
                "6": {"kind": "shape", "bounds": [-150, -22, 150, 0],
                      "fills": [{"type": "bitmap", "bitmap": 9}],
                      "lines": [], "paths": [background_outline]},
            },
            "instances": {
                "BottomCenterGroup_mc": placed(1, "sprite", 640.0, 684.0),
                "BottomCenterGroup_mc/CompassWidget_mc": placed(2, "sprite", 640.0, 660.0),
                "BottomCenterGroup_mc/CompassWidget_mc/CompassBGHolder_mc": placed(3, "sprite", 640.0, 660.0),
                "BottomCenterGroup_mc/CompassWidget_mc/CompassBGHolder_mc/@1": hidden,
                "BottomCenterGroup_mc/CompassWidget_mc/CompassBGHolder_mc/@1/@1": placed(6, "shape", 640.0, 660.0),
                "BottomCenterGroup_mc/CompassWidget_mc/CompassBar_mc": placed(3, "sprite", 640.0, 660.0),
                "BottomCenterGroup_mc/CompassWidget_mc/CompassBar_mc/@1": placed(5, "shape", 640.0, 660.0),
            },
        })
    }

    fn resolve(parts: &Value) -> Result<CompassSpec, UiLayoutError> {
        CompassSpec::resolve(&layout_with_movie(MOVIE, &movie_json(MOVIE, parts)))
    }

    /// The framebuffer rectangles the compass draws, as `[left, top, right, bottom]`.
    fn drawn(spec: &CompassSpec, fb: (u32, u32)) -> Vec<[f32; 4]> {
        let mut verts: Vec<HudVertex> = Vec::new();
        let mut qb = QuadBuilder::new(&mut verts, fb.0 as f32, fb.1 as f32, 0.0, [0.0; 4]);
        spec.emit(&mut qb, &Layout::hud_stage(fb), SAFE);
        qb.finish();
        recorded_rects(&verts, (fb.0 as f32, fb.1 as f32))
            .into_iter()
            .map(|(r, _)| [r.x, r.y, r.x + r.w, r.y + r.h])
            .collect()
    }

    fn assert_rects(actual: &[[f32; 4]], expected: &[[f32; 4]]) {
        assert_eq!(actual.len(), expected.len(), "{actual:?}");
        for (a, e) in actual.iter().zip(expected) {
            for (a, e) in a.iter().zip(e) {
                assert_close(*a, *e);
            }
        }
    }

    #[test]
    fn the_bar_is_its_baseline_and_two_end_ticks_and_the_hidden_background_draws_nothing() {
        let spec = resolve(&parts()).unwrap();
        assert_rects(
            &drawn(&spec, (1280, 720)),
            &[
                [488.0, 652.0, 490.0, 658.0],
                [790.0, 652.0, 792.0, 658.0],
                [488.0, 658.0, 792.0, 660.0],
            ],
        );
    }

    #[test]
    fn on_a_16_by_9_screen_the_bar_scales_with_the_stage() {
        let spec = resolve(&parts()).unwrap();
        let baseline = drawn(&spec, (1920, 1080))[2];
        assert_rects(&[baseline], &[[732.0, 987.0, 1188.0, 990.0]]);
    }

    #[test]
    fn on_a_4_by_3_screen_the_bar_stays_centred_and_keeps_its_height_above_the_bottom() {
        let spec = resolve(&parts()).unwrap();
        let baseline = drawn(&spec, (1440, 1080))[2];
        let scale = 1440.0 / 1280.0;
        let bottom_gap = (36.0 + 24.0) * scale;
        assert_rects(
            &[baseline],
            &[[
                720.0 - 152.0 * scale,
                1080.0 - bottom_gap - 2.0 * scale,
                720.0 + 152.0 * scale,
                1080.0 - bottom_gap,
            ]],
        );
    }

    #[test]
    fn a_shown_background_is_drawn_from_the_movie_so_its_bitmap_fill_is_refused() {
        let mut shown = parts();
        shown["instances"]["BottomCenterGroup_mc/CompassWidget_mc/CompassBGHolder_mc/@1"]["local"]
            ["visible"] = json!(true);
        let error = resolve(&shown).unwrap_err();
        assert!(error.to_string().contains("CompassBGHolder_mc"), "{error}");
    }

    #[test]
    fn a_bar_that_shows_nothing_is_refused() {
        let mut empty = parts();
        empty["instances"]["BottomCenterGroup_mc/CompassWidget_mc/CompassBar_mc/@1"]["local"]["color"]
            ["mult"] = json!([1, 1, 1, 0]);
        let error = resolve(&empty).unwrap_err();
        assert!(error.to_string().contains("shows nothing"), "{error}");
    }

    #[test]
    fn an_animated_bar_is_refused() {
        let mut animated = parts();
        animated["characters"]["3"]["frameCount"] = json!(2);
        let error = resolve(&animated).unwrap_err();
        assert!(error.to_string().contains("2 frames"), "{error}");
    }

    #[test]
    fn a_scaled_bar_is_refused() {
        let mut scaled = parts();
        scaled["instances"]["BottomCenterGroup_mc/CompassWidget_mc/CompassBar_mc"]["world"]["matrix"] =
            json!([2, 0, 0, 1, 640, 660]);
        let error = resolve(&scaled).unwrap_err();
        assert!(error.to_string().contains("CompassBar_mc"), "{error}");
    }

    #[test]
    fn the_keys_of_a_movie_without_the_compass_are_all_listed() {
        let mut missing = parts();
        missing["instances"] = json!({});
        let layout = layout_with_movie(MOVIE, &movie_json(MOVIE, &missing));
        let error = layout.validate(&[&KEYS]).unwrap_err().to_string();
        for path in [
            "BottomCenterGroup_mc",
            "CompassBGHolder_mc",
            "CompassBar_mc",
        ] {
            assert!(error.contains(path), "{path}: {error}");
        }
    }

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents"]
    fn the_installed_bar_is_centred_on_the_screen_above_the_safe_zone() {
        let layout = crate::rendering::hud::real_install::installed_layout();
        let spec = CompassSpec::resolve(&layout).unwrap();
        for fb in [(1920_u32, 1080_u32), (1440, 1080), (2560, 1080)] {
            let rects = drawn(&spec, fb);
            println!("fb {fb:?} rects [left, top, right, bottom] {rects:?}");
            let left = rects.iter().map(|r| r[0]).fold(f32::MAX, f32::min);
            let right = rects.iter().map(|r| r[2]).fold(f32::MIN, f32::max);
            let bottom = rects.iter().map(|r| r[3]).fold(f32::MIN, f32::max);
            assert_close(f32::midpoint(left, right), fb.0 as f32 / 2.0);
            assert!(bottom < fb.1 as f32, "{fb:?}");
        }
    }

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents"]
    fn the_installed_bar_covers_the_extent_its_shape_declares() {
        use crate::rendering::hud::shape::stage_rect;
        let layout = crate::rendering::hud::real_install::installed_layout();
        let movie = layout.movie(MOVIE).unwrap();
        let drawn = piece_rects(&layout, &movie, &BAR).unwrap();
        let declared: Vec<_> = movie
            .paths_under(BAR.timeline.path)
            .into_iter()
            .filter_map(|path| {
                let shape = movie.shape(&path).ok()?;
                Some(stage_rect(MOVIE, &path, &shape).unwrap())
            })
            .collect();
        assert_ne!(declared.len(), 0);
        let extent = |rects: &mut dyn Iterator<Item = [f32; 4]>| {
            rects.fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |e, r| {
                [
                    e[0].min(r[0]),
                    e[1].min(r[1]),
                    e[2].max(r[2]),
                    e[3].max(r[3]),
                ]
            })
        };
        let drawn = extent(&mut drawn.iter().map(|r| [r.x, r.y, r.x + r.w, r.y + r.h]));
        let declared = extent(&mut declared.iter().map(|r| [r.x, r.y, r.right(), r.bottom()]));
        println!("drawn {drawn:?} declared {declared:?}");
        for (drawn, declared) in drawn.into_iter().zip(declared) {
            assert_close(drawn, declared);
        }
    }
}
