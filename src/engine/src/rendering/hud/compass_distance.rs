//! The number above the player-set marker: its distance in counts of
//! [`UNITS_PER_COUNT`] game units, drawn in the `Distance_tf` text field of the movie's marker
//! widget (`PlayerSetCompassMarker`, frame `LevelWithPlayer`) with the field's registration point
//! on the marker's foot, so the number stands on the marker at the field's place in the widget.
//!
//! Measured in the vanilla capture jobs `20261214-0928-hud_compass_c3_marker` and
//! `20261214-1228-hud_compass_d_marker` (1920x1080): the digits sit at the field's place,
//! centred on the marker, in the HUD colour with the HUD text shadow, at every spot from 1450 to
//! 9950 units and not at 11950 and 20950. At the strip's ends the number is cut at the same
//! columns as the marker's icon, not hidden as a whole. The number does not follow the marker's
//! size: the two are never seen together (with the original's settings the marker shrinks only
//! beyond the fade start, where the number is gone), so whether the original scales it is unknown, and here it does not.

use super::compass_strip::Strip;
use super::field_text::{ScreenMap, TextItem};
use super::layout::Layout;
use super::quad::PxRect;
use super::text_face::TextFace;
use crate::rendering::ui_colour::UiTint;
use crate::sim::{CompassFeed, CompassMarkerKind};
use crate::ui_layout::{KeyGroup, TextKey, UiLayout, UiLayoutError};

const MOVIE: &str = "HUDMenu";
/// The number's field in the marker widget's `LevelWithPlayer` frame; the `AbovePlayer` frame has
/// the same place, and `BelowPlayer` (a marker below the player's height) another that the
/// compass does not draw.
const TEXT: TextKey = TextKey::new(
    MOVIE,
    "[HUDMenu_fla.PlayerSetCompassMarker_143]:LevelWithPlayer/Distance_tf",
);

/// The distance number's key, checked at boot.
pub static KEYS: KeyGroup = KeyGroup(&[&TEXT]);

/// How many game units one count of the number stands for.
///
/// Measured in the vanilla capture job `20261214-1228-hud_compass_d_marker`: the eight numbers
/// read back at distances from 1500 to 10000 units (14, 24, 39, 49, 59, 69, 79, 99) fit one
/// constant only between 98.85 and 101.15 units per count (whole counts, floor), and no other
/// candidate (64, 69.99, 70, 91.44, 103, 21.34) fits under any rounding. The unit is therefore
/// 100 within +-1.2. The number is floored here; round and ceil are not excluded (they move the
/// marker's inferred position by under 100 units).
///
/// The distance fed is `CompassMarker::distance_units`, the 3D distance. Whether the original
/// counts the 3D or the horizontal distance is not measured: the two spots of the series differ by
/// under 1 % beyond 4000 units, and the marker's own height was not read back.
pub const UNITS_PER_COUNT: f32 = 100.0;

/// The count the number shows for a marker `distance_units` away, or `None` while there is no
/// number: from the distance `fade_start` on (`None` before it is known) and for a distance that
/// is negative or not a number.
pub fn count_of(distance_units: f32, fade_start: Option<f32>) -> Option<u32> {
    let start = fade_start?;
    (distance_units >= 0.0 && distance_units < start)
        .then(|| (distance_units / UNITS_PER_COUNT).floor() as u32)
}

/// The number's field as the movie authors it, relative to the marker's registration point.
#[derive(Debug, Clone, PartialEq)]
pub struct DistanceText {
    face: TextFace,
}

impl DistanceText {
    pub fn resolve(layout: &UiLayout) -> Result<Self, UiLayoutError> {
        Ok(Self {
            face: TextFace::resolve(layout, &TEXT, None)?,
        })
    }

    /// The font family the number is drawn in.
    pub fn family(&self) -> &str {
        &self.face.family
    }

    /// Appends the number of the player-set marker of `feed` to `items`, if it has one: centred
    /// on the marker on the strip around the stage x `holder_x`, with the marker's foot at the
    /// stage height `foot_y`, cut to the framebuffer rectangle `clip`. `fade_start` is the
    /// distance from which there is no number.
    pub fn emit(
        &self,
        items: &mut Vec<TextItem>,
        layout: &Layout,
        feed: &CompassFeed,
        holder_x: f32,
        foot_y: f32,
        strip: Strip,
        fade_start: Option<f32>,
        clip: PxRect,
        tint: &UiTint,
    ) {
        let map = ScreenMap {
            origin: layout.stage_point(0.0, 0.0),
            scale: layout.scale(),
        };
        for marker in &feed.markers {
            if marker.kind != CompassMarkerKind::PlayerSet {
                continue;
            }
            let Some(count) = count_of(marker.distance_units, fade_start) else {
                continue;
            };
            let offset = strip.offset_of_bearing_unbounded(marker.bearing_deg, feed.heading_deg);
            if !offset.is_finite() {
                continue;
            }
            let geometry = self.face.geometry.translated(holder_x + offset, foot_y);
            let mut item = self.face.item(geometry, count.to_string(), map, tint);
            item.clip = Some(clip);
            items.push(item);
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::rendering::hud::compass_letters::tests::translate;
    use crate::sim::CompassMarker;
    use crate::ui_layout::test_support::{font_config_json, instance, movie_json, text_character};

    const TINT: UiTint = UiTint {
        color: [1.0; 3],
        opacity: 1.0,
    };
    const FADE_START: f32 = 10_000.0;
    const HOLDER_X: f32 = 640.0;
    const FOOT_Y: f32 = 660.0;
    /// Stage pixels per degree of the test strip.
    const SCALE: f32 = 3.0;
    /// Where the test field sits relative to the marker's foot, and its size, as in the movie:
    /// `(-11.3, -52.1)`, 31.85 wide.
    const FIELD_AT: (f64, f64) = (-11.3, -52.1);
    const FIELD_BOUNDS: [f64; 4] = [-4.65, -2.0, 27.2, 23.1];

    /// The symbol's characters and instances: the text field at its place in the widget.
    pub(in crate::rendering::hud) fn symbol_parts() -> (Value, Value) {
        let mut text = instance(201, "text", FIELD_AT.0, FIELD_AT.1);
        text["world"]["matrix"] = json!([1, 0, 0, 1, FIELD_AT.0, FIELD_AT.1]);
        let characters = json!({ "201": text_character(FIELD_BOUNDS) });
        let instances = json!({ (TEXT.path): text });
        (characters, instances)
    }

    /// The number of the synthetic widget, for the compass tests.
    pub(in crate::rendering::hud) fn synthetic() -> DistanceText {
        DistanceText::resolve(&layout()).unwrap()
    }

    fn layout() -> UiLayout {
        let (characters, instances) = symbol_parts();
        let parts = json!({"characters": characters, "instances": instances});
        UiLayout::from_documents(
            &translate(),
            &font_config_json(),
            &[(MOVIE, &movie_json(MOVIE, &parts))],
        )
        .unwrap()
    }

    fn marker(bearing_deg: f32, distance_units: f32, kind: CompassMarkerKind) -> CompassMarker {
        CompassMarker {
            bearing_deg,
            distance_units,
            kind,
        }
    }

    fn player_set(bearing_deg: f32, distance_units: f32) -> CompassMarker {
        marker(bearing_deg, distance_units, CompassMarkerKind::PlayerSet)
    }

    const CLIP: PxRect = PxRect {
        x: 0.0,
        y: 0.0,
        w: 1280.0,
        h: 720.0,
    };

    fn drawn(markers: Vec<CompassMarker>, fade_start: Option<f32>) -> Vec<TextItem> {
        let spec = synthetic();
        let feed = CompassFeed {
            heading_deg: 0.0,
            markers,
        };
        let mut items = Vec::new();
        spec.emit(
            &mut items,
            &Layout::hud_stage((1280, 720)),
            &feed,
            HOLDER_X,
            FOOT_Y,
            Strip::with_scale(SCALE),
            fade_start,
            CLIP,
            &TINT,
        );
        items
    }

    fn texts(markers: Vec<CompassMarker>) -> Vec<String> {
        drawn(markers, Some(FADE_START))
            .into_iter()
            .map(|item| item.text)
            .collect()
    }

    #[test]
    fn the_number_is_the_distance_in_whole_hundreds_of_units() {
        assert_eq!(texts(vec![player_set(0.0, 2950.0)]), ["29"]);
        assert_eq!(texts(vec![player_set(0.0, 9999.0)]), ["99"]);
        assert_eq!(texts(vec![player_set(0.0, 1500.0)]), ["15"]);
        assert_eq!(texts(vec![player_set(0.0, 99.0)]), ["0"]);
    }

    #[test]
    fn there_is_no_number_from_the_fade_start_on() {
        for distance in [FADE_START, FADE_START + 1.0, 20_950.0] {
            assert_eq!(texts(vec![player_set(0.0, distance)]), Vec::<String>::new());
        }
    }

    #[test]
    fn there_is_no_number_before_the_fade_start_is_known_or_for_a_distance_that_is_no_distance() {
        assert_eq!(drawn(vec![player_set(0.0, 2950.0)], None), []);
        for distance in [f32::NAN, -1.0] {
            assert_eq!(texts(vec![player_set(0.0, distance)]), Vec::<String>::new());
        }
    }

    #[test]
    fn a_location_marker_has_no_number() {
        let location = marker(
            0.0,
            2950.0,
            CompassMarkerKind::Location {
                marker_type: 1,
                discovered: true,
            },
        );
        assert_eq!(texts(vec![location]), Vec::<String>::new());
    }

    #[test]
    fn the_number_is_centred_on_the_marker_and_its_field_stands_on_the_marker_s_foot() {
        let items = drawn(vec![player_set(10.0, 2950.0)], Some(FADE_START));
        assert_eq!(items.len(), 1);
        let field = items[0].geometry;
        let centre = f32::midpoint(field.left, field.right);
        let field_centre_in_widget =
            FIELD_AT.0 as f32 + f32::midpoint(FIELD_BOUNDS[0] as f32, FIELD_BOUNDS[2] as f32);
        assert!(
            (centre - (HOLDER_X + 10.0 * SCALE + field_centre_in_widget)).abs() < 1e-3,
            "{centre}"
        );
        assert!((field.top - (FOOT_Y + FIELD_AT.1 as f32 + FIELD_BOUNDS[1] as f32)).abs() < 1e-3);
    }

    #[test]
    fn the_number_does_not_depend_on_the_marker_s_size() {
        let near = drawn(vec![player_set(0.0, 2950.0)], Some(FADE_START));
        let just_before = drawn(vec![player_set(0.0, FADE_START - 1.0)], Some(FADE_START));
        assert_eq!(near[0].geometry, just_before[0].geometry);
        assert_eq!(near[0].map, just_before[0].map);
    }

    #[test]
    fn the_number_is_cut_to_the_clip_it_is_given() {
        let items = drawn(vec![player_set(40.0, 2950.0)], Some(FADE_START));
        assert_eq!(items[0].clip, Some(CLIP));
    }

    #[test]
    fn the_number_has_the_hud_colour_and_shadow_of_other_text() {
        let items = drawn(vec![player_set(0.0, 2950.0)], Some(FADE_START));
        assert_eq!(items[0].colour, [255, 255, 255, 255]);
        assert!(items[0].shadow.is_some());
    }

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents"]
    fn the_installed_field_is_the_measured_one() {
        let layout = crate::rendering::hud::real_install::installed_layout();
        layout.validate(&[&KEYS]).unwrap();
        let spec = DistanceText::resolve(&layout).unwrap();
        let field = spec.face.geometry;
        println!("family {} field {field:?}", spec.family());
        assert_eq!(field.size, 16.0);
        let (left, top) = (field.left, field.top);
        // Box x -4.65..27.2, y -2..23.1 placed at (-11.3, -52.1).
        assert!((left - (-11.3 - 4.65)).abs() < 1e-3, "{left}");
        assert!((top - (-52.1 - 2.0)).abs() < 1e-3, "{top}");
    }

    #[test]
    fn a_movie_without_the_field_is_refused_naming_it() {
        let parts = json!({"characters": {}, "instances": {}});
        let layout = UiLayout::from_documents(
            &translate(),
            &font_config_json(),
            &[(MOVIE, &movie_json(MOVIE, &parts))],
        )
        .unwrap();
        let error = layout.validate(&[&KEYS]).unwrap_err().to_string();
        assert!(error.contains("Distance_tf"), "{error}");
    }
}
