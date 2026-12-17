//! Read-only HUD snapshot the render layer consumes once per frame. Pure data
//! (glam/std only) — the sim never reads it back. Mirrors the `player_debug()`
//! accessor pattern in [`super::SimWorld`]: gameplay values (max HP/AP,
//! percentages) are derived sim-side; the render layer sees only final numbers.
//!
//! This is the native-engine replacement for FO4's per-widget Scaleform value
//! feed (the `HudSnapshot`). New channels
//! (stealth, markers, ...) are added here as the matching systems land.

use glam::Vec3;

use super::pipboy::PipBoyModel;
use crate::bethesda_space::{UNITS_FROM_ENGINE, UNITS_TO_ENGINE, compass_bearing_degrees};

/// One meter bar's render state: a fill fraction pre-clamped to `0..=1`
/// sim-side, so the render layer only scales a quad by it. (FO4's HUD bars are
/// unlabeled by value — the numeric HP/AP belong to the Pip-Boy, not the HUD
/// bar — and the vanilla bar does not pulse at low HP; the low-health cue is the
/// screen-edge vignette, a separate effect.)
#[derive(Clone, Copy, Debug)]
pub struct MeterFill {
    pub fraction: f32,
}

impl MeterFill {
    pub(super) fn new(current: f32, max: f32) -> Self {
        // Guard non-finite explicitly: `(NaN).clamp(..)` is NaN (NaN compares
        // false), and a NaN fraction would slip past the render-side `w <= 0`
        // emptiness check (NaN <= 0 is false) and emit garbage geometry.
        let fraction = if max > 0.0 && current.is_finite() && max.is_finite() {
            (current / max).clamp(0.0, 1.0)
        } else {
            0.0
        };
        MeterFill { fraction }
    }
}

/// Crosshair reticle state. The payload lives in the variant so impossible
/// combinations cannot be represented (a spread radius while hidden, a prompt
/// while showing the bare dot). Maps onto FO4's crosshair requested-state field.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CrosshairState {
    /// No reticle (e.g. before the player has spawned).
    Hidden,
    /// Hip-fire / ADS dot. Reserved; not emitted sim-side in this version.
    Dot,
    /// The 4-tick reticle. `requested_radius` is the spread in virtual pixels.
    Standard { requested_radius: f32 },
    /// Looking at an interactable (selected render-side via the door-aim ray).
    Activate,
    // `Command` (companion-command mode) reserved; not emitted yet.
}

/// The compass's feed: where the player input faces, in compass degrees (0 is north, increasing
/// clockwise, in `[0, 360)`, unrounded so the strip turns smoothly). It comes from the same `PlayerInput::yaw` as the Pip-Boy map arrow
/// (`PlayerVitals::heading_yaw`): the camera's heading in every input mode, walking, flying or
/// with the camera frozen. In an interior the heading is turned by the cell's `NorthMarker`
/// rotation (the facing angle minus it).
///
/// Contract for marker bearings: the render layer subtracts `heading_deg` from a marker's
/// `bearing_deg` as it stands, so both must be in the same frame. In an interior `heading_deg` is
/// turned by the cell's north rotation, so a marker bearing fed in an interior must be turned the
/// same way (its bearing from the player minus the rotation). Today no markers are fed indoors, so
/// nothing is turned yet; whoever starts feeding interior markers must apply the rotation to the
/// bearing here, not in the render layer.
#[derive(Clone, Debug, PartialEq)]
pub struct CompassFeed {
    pub heading_deg: f32,
    /// The markers that may show on the compass, in no particular order: the render layer picks
    /// the ones inside the strip. Empty in an interior and before the player has spawned.
    pub markers: Vec<CompassMarker>,
}

/// One compass marker candidate, relative to the player.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompassMarker {
    /// Compass bearing from the player (0 is north, clockwise, `[0, 360)`, unrounded); subtract the heading
    /// with `relative_bearing_degrees` for the angle off the view.
    pub bearing_deg: f32,
    /// Distance from the player position, in game units: the 3D distance for a location marker,
    /// the horizontal (ground-plane) distance for the player-set marker. Measured in the original:
    /// the player-set marker's number follows horizontal distance, so its size and number read
    /// this horizontal distance.
    pub distance_units: f32,
    pub kind: CompassMarkerKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompassMarkerKind {
    /// A map marker of the world map within the compass range; `discovered` is the Pip-Boy
    /// model's state.
    Location { marker_type: u16, discovered: bool },
    /// The marker the player set on the map. It is a candidate at any distance while set: the
    /// original still draws it at about 20950 units, beyond the location range
    /// (`fHUDCompassLocationMaxDist`, 20000), which therefore filters location markers only.
    PlayerSet,
}

fn compass_distance_units(origin: Vec3, position: Vec3, kind: CompassMarkerKind) -> f32 {
    let offset = position - origin;
    let engine_units = match kind {
        CompassMarkerKind::Location { .. } => offset.length(),
        CompassMarkerKind::PlayerSet => Vec3::new(offset.x, 0.0, offset.z).length(),
    };
    engine_units * UNITS_FROM_ENGINE
}

/// The compass candidates around `origin`, the player's exterior position in engine space.
/// Location markers beyond `location_range_units` (game units; `None` before it is known, which
/// admits none) are left out before any bearing is computed.
pub(super) fn compass_markers(
    origin: Vec3,
    location_range_units: Option<f32>,
    model: &PipBoyModel,
) -> Vec<CompassMarker> {
    let marker = |position: Vec3, kind| CompassMarker {
        bearing_deg: compass_bearing_degrees(origin, position),
        distance_units: compass_distance_units(origin, position, kind),
        kind,
    };
    let max_distance_squared = location_range_units.map(|units| (units * UNITS_TO_ENGINE).powi(2));
    let locations = model
        .catalog
        .world_map
        .iter()
        .flat_map(|map| &map.markers)
        .filter(|candidate| {
            max_distance_squared
                .is_some_and(|max| (candidate.position - origin).length_squared() <= max)
        })
        .map(|candidate| {
            marker(
                candidate.position,
                CompassMarkerKind::Location {
                    marker_type: candidate.marker_type,
                    discovered: model.is_marker_discovered(candidate),
                },
            )
        });
    let player_set = model
        .custom_marker
        .map(|position| marker(position, CompassMarkerKind::PlayerSet));
    locations.chain(player_set).collect()
}

/// Everything the native HUD needs for one frame.
#[derive(Clone, Debug)]
pub struct HudSnapshot {
    /// Whether to show the HUD at all this frame (false until the player has
    /// spawned). Gates meters and crosshair together.
    pub visible: bool,
    pub hp: MeterFill,
    pub ap: MeterFill,
    pub crosshair: CrosshairState,
    pub compass: CompassFeed,
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    reason = "fixture values are exactly representable in f32"
)]
mod tests {
    use super::*;
    use crate::bethesda_space::position_to_engine;
    use crate::sim::pipboy::test_support::{catalog_with, marker};
    use crate::sim::pipboy::{MapMarker, MarkerDiscoveryStart};

    const RANGE_UNITS: f32 = 3000.0;

    fn location(id: &str, marker_type: u16, position: Vec3, authored: bool) -> MapMarker {
        MapMarker {
            marker_type,
            position,
            ..marker(id, authored, false)
        }
    }

    fn model_with(markers: Vec<MapMarker>, start: MarkerDiscoveryStart) -> PipBoyModel {
        PipBoyModel::with_marker_discovery(catalog_with(Vec::new(), markers), start)
    }

    #[test]
    fn a_location_marker_in_range_reads_its_bearing_distance_type_and_discovery() {
        let origin = position_to_engine(1000.0, 2000.0, 100.0);
        let east = location(
            "east",
            7,
            origin + position_to_engine(1200.0, 0.0, 0.0),
            true,
        );
        let model = model_with(vec![east], MarkerDiscoveryStart::All);
        assert_eq!(
            compass_markers(origin, Some(RANGE_UNITS), &model),
            [CompassMarker {
                bearing_deg: 90.0,
                distance_units: 1200.0,
                kind: CompassMarkerKind::Location {
                    marker_type: 7,
                    discovered: true
                },
            }]
        );
    }

    #[test]
    fn location_markers_beyond_the_range_or_with_no_range_are_left_out() {
        let origin = Vec3::ZERO;
        let at = |units: f32| position_to_engine(0.0, units, 0.0);
        let model = model_with(
            vec![
                location("inside", 1, at(RANGE_UNITS - 1.0), true),
                location("edge", 2, at(RANGE_UNITS), true),
                location("outside", 3, at(RANGE_UNITS + 10.0), true),
            ],
            MarkerDiscoveryStart::All,
        );
        let types: Vec<_> = compass_markers(origin, Some(RANGE_UNITS), &model)
            .into_iter()
            .filter_map(|candidate| match candidate.kind {
                CompassMarkerKind::Location { marker_type, .. } => Some(marker_type),
                CompassMarkerKind::PlayerSet => None,
            })
            .collect();
        assert_eq!(types, [1, 2]);
        assert_eq!(compass_markers(origin, None, &model), Vec::new());
    }

    #[test]
    fn the_distance_counts_the_height_difference() {
        let model = model_with(
            vec![location(
                "tower",
                1,
                position_to_engine(300.0, 0.0, 400.0),
                true,
            )],
            MarkerDiscoveryStart::All,
        );
        let markers = compass_markers(Vec3::ZERO, Some(RANGE_UNITS), &model);
        assert!((markers[0].distance_units - 500.0).abs() < 1e-2);
    }

    #[test]
    fn the_player_set_marker_counts_the_horizontal_distance_while_a_location_marker_counts_3d() {
        let origin = position_to_engine(0.0, 0.0, 3500.0);
        let ground = position_to_engine(6000.0, 3000.0, 0.0);
        let mut model = model_with(
            vec![location("tower", 1, ground, true)],
            MarkerDiscoveryStart::All,
        );
        model.custom_marker = Some(ground);
        let markers = compass_markers(origin, Some(RANGE_UNITS * 10.0), &model);
        let distance_3d = (6000.0_f32.powi(2) + 3000.0_f32.powi(2) + 3500.0_f32.powi(2)).sqrt();
        let distance_horizontal = (6000.0_f32.powi(2) + 3000.0_f32.powi(2)).sqrt();
        assert_eq!(
            markers[0].kind,
            CompassMarkerKind::Location {
                marker_type: 1,
                discovered: true
            }
        );
        assert!(
            (markers[0].distance_units - distance_3d).abs() < 0.05,
            "{markers:?}"
        );
        assert_eq!(markers[1].kind, CompassMarkerKind::PlayerSet);
        assert!(
            (markers[1].distance_units - distance_horizontal).abs() < 0.05,
            "{markers:?}"
        );
    }

    #[test]
    fn discovery_comes_from_the_model() {
        let model = model_with(
            vec![
                location("seen", 1, Vec3::ZERO, true),
                location("unseen", 2, Vec3::ZERO, false),
            ],
            MarkerDiscoveryStart::Authored,
        );
        let discovered: Vec<_> = compass_markers(Vec3::ZERO, Some(RANGE_UNITS), &model)
            .into_iter()
            .map(|candidate| candidate.kind)
            .collect();
        assert_eq!(
            discovered,
            [
                CompassMarkerKind::Location {
                    marker_type: 1,
                    discovered: true
                },
                CompassMarkerKind::Location {
                    marker_type: 2,
                    discovered: false
                },
            ]
        );
    }

    #[test]
    fn the_player_set_marker_is_a_candidate_at_any_distance_while_set() {
        let mut model = model_with(Vec::new(), MarkerDiscoveryStart::All);
        assert_eq!(
            compass_markers(Vec3::ZERO, Some(RANGE_UNITS), &model),
            Vec::new()
        );
        model.custom_marker = Some(position_to_engine(-50_000.0, 0.0, 0.0));
        let markers = compass_markers(Vec3::ZERO, None, &model);
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0].kind, CompassMarkerKind::PlayerSet);
        assert_eq!(markers[0].bearing_deg, 270.0);
        assert!((markers[0].distance_units - 50_000.0).abs() < 1.0);
    }

    /// The distance of the farthest player-set marker seen in the original, beyond its location
    /// range of 20000 (vanilla capture job `20261214-1228-hud_compass_d_marker`).
    const PLAYER_SET_SEEN_UNITS: f32 = 20_950.0;

    #[test]
    fn the_location_range_leaves_out_a_location_marker_but_not_the_player_set_one_at_the_same_distance()
     {
        let at = position_to_engine(0.0, PLAYER_SET_SEEN_UNITS, 0.0);
        let mut model = model_with(
            vec![location("far", 1, at, true)],
            MarkerDiscoveryStart::All,
        );
        model.custom_marker = Some(at);
        let kinds: Vec<_> =
            compass_markers(Vec3::ZERO, Some(PLAYER_SET_SEEN_UNITS - 950.0), &model)
                .into_iter()
                .map(|candidate| candidate.kind)
                .collect();
        assert_eq!(kinds, [CompassMarkerKind::PlayerSet]);
    }

    #[test]
    fn fraction_is_current_over_max() {
        assert_eq!(MeterFill::new(50.0, 200.0).fraction, 0.25);
    }

    #[test]
    fn fraction_is_clamped_to_the_unit_interval() {
        assert_eq!(MeterFill::new(500.0, 100.0).fraction, 1.0);
        assert_eq!(MeterFill::new(-5.0, 100.0).fraction, 0.0);
    }

    #[test]
    fn a_non_positive_or_non_finite_input_gives_an_empty_bar_never_nan() {
        for (current, max) in [
            (10.0, 0.0),
            (10.0, -1.0),
            (f32::NAN, 100.0),
            (10.0, f32::NAN),
            (f32::INFINITY, 100.0),
            (10.0, f32::INFINITY),
        ] {
            let fraction = MeterFill::new(current, max).fraction;
            assert_eq!(fraction, 0.0, "current {current} max {max}");
        }
    }
}
