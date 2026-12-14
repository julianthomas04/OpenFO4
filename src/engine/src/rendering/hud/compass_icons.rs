//! The compass marker icons: each location marker and the player-set marker of the feed drawn
//! at its place on the strip ([`Strip`]). A location icon has the bottom of its art `fCompMarkerY`
//! from the baseline, in the art loaded at the compass marker height ([`HudArt::load`]); a
//! discovered location shows its marker's first frame, an undiscovered one the second.
//!
//! Measured in the vanilla capture jobs `20261214-0057-hud_compass_strip` and
//! `20261214-0603-hud_compass_b1080`: location icons follow the strip's linear rule to 0.2 screen
//! pixels at 1080p at any angle and are cut at the strip's clip edge ([`Strip::edge`]) rather than
//! hidden at an angle (partly visible to about 53 degrees off the view, gone at 54), and their art
//! ends 3.0 stage pixels above the baseline. Here an icon is placed unbounded and the scene cuts
//! it at the edge ([`ArtBuilder::frame`](super::art::ArtBuilder::frame)).
//!
//! Brightness and size by distance ([`LocationNearLaw`]): a location icon is drawn in the HUD
//! colour times a factor that is the far factor from the fade start on and rises towards the
//! marker, and at the far size times a factor that grows towards the marker, about the bottom
//! centre of its art.
//!
//! The player-set marker follows the same strip rule and edge, but its art is the clip
//! `hud/player_set` at its authored size, scaled by the distance ([`PlayerSetSizeLaw`]), with its
//! foot (the clip's registration point) on the bottom of the compass bar rather than at the
//! location marker height, and it is never dimmed.

use super::art::{ArtFrame, Discovery, HudArt};
use super::compass_marker_laws::{CompassMarkerLaws, LocationNearLaw, PlayerSetSizeLaw};
use super::compass_range::MarkerDistances;
use super::compass_strip::Strip;
use crate::assets::pipboy_art::HUD_PLAYER_SET_CLIP_ID;
use crate::sim::{CompassFeed, CompassMarkerKind};

/// One icon to draw: its frame, the stage point of its registration point, its size as a share of
/// the frame's drawn size (about the registration point) and the factor on the display bytes of its
/// colour (its shadow stays black).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IconPlace {
    pub frame: ArtFrame,
    pub at: (f32, f32),
    pub scale: f32,
    pub brightness: f32,
}

/// The brightness factor and the size factor of a location icon `distance_units` away when the
/// law changes it from `fade_start` on. Without a known law or fade start the icon keeps the full
/// colour and its far size.
fn location_look(
    law: Option<LocationNearLaw>,
    distance_units: f32,
    fade_start: Option<f32>,
) -> (f32, f32) {
    match (law, fade_start) {
        (Some(law), Some(start)) => {
            let nearness = law.nearness(distance_units, start);
            (law.brightness(nearness), law.size(nearness))
        }
        _ => (1.0, 1.0),
    }
}

/// The size of the player-set marker `distance_units` away, as a share of its authored size, by
/// `law`; 1 while the law is not known.
fn player_set_scale(distance_units: f32, law: Option<PlayerSetSizeLaw>) -> f32 {
    law.map_or(1.0, |law| law.scale(distance_units))
}

/// Replaces `out` with the icons of `feed`, around the marker holder at the stage point `holder`:
/// a location icon with its art bottom `marker_y` stage pixels below the holder, with the
/// brightness and size the location law of `laws` gives at its distance; the player-set marker
/// with its foot at the stage height `foot_y`, scaled by its distance by the player-set law. An
/// icon beyond the strip's clip edge is placed all the same; cutting it is the drawing's part. A
/// marker whose art `art` lacks is left out; the art loaded at start covers every marker type of
/// the catalog the feed reads; so is one whose bearing or whose view heading is not a number.
pub fn place_icons(
    art: &HudArt,
    feed: &CompassFeed,
    holder: (f32, f32),
    strip: Strip,
    marker_y: f32,
    foot_y: f32,
    distances: Option<MarkerDistances>,
    laws: Option<CompassMarkerLaws>,
    out: &mut Vec<IconPlace>,
) {
    out.clear();
    out.extend(feed.markers.iter().filter_map(|marker| {
        let offset = strip.offset_of_bearing_unbounded(marker.bearing_deg, feed.heading_deg);
        if !offset.is_finite() {
            return None;
        }
        let x = holder.0 + offset;
        match marker.kind {
            CompassMarkerKind::Location {
                marker_type,
                discovered,
            } => {
                let discovery = if discovered {
                    Discovery::Discovered
                } else {
                    Discovery::Undiscovered
                };
                let frame = art.marker(marker_type, discovery)?;
                let (brightness, size) = location_look(
                    laws.map(|known| known.location),
                    marker.distance_units,
                    distances.map(|known| known.fade_start),
                );
                // The art grows about its registration point, so the registration point sits
                // `size` times as far above the line as the unscaled art bottom does: the bottom
                // stays on the line, and the registration x on the strip rule.
                Some(IconPlace {
                    frame,
                    at: (x, holder.1 + marker_y - size * art.art_bottom(frame)),
                    scale: size,
                    brightness,
                })
            }
            CompassMarkerKind::PlayerSet => Some(IconPlace {
                frame: art.frame(HUD_PLAYER_SET_CLIP_ID, 0)?,
                at: (x, foot_y),
                scale: player_set_scale(marker.distance_units, laws.map(|known| known.player_set)),
                brightness: 1.0,
            }),
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::pipboy_art::hud_marker_clip_id;
    use crate::rendering::hud::CompassMarkerSettings;
    use crate::rendering::hud::art::test_support::{
        BOUNDS, MARKER_HEIGHT, TWO_FRAME_TYPE, library,
    };
    use crate::rendering::hud::compass_strip::HALF_ANGLE_DEG;
    use crate::sim::CompassMarker;

    const HOLDER: (f32, f32) = (640.0, 660.0);
    const SCALE: f32 = 3.0;
    /// A fade start apart from every distance the other tests use.
    const FADE_START: f32 = 10_000.0;
    /// The compass's location range as the original sets it, which location markers never exceed.
    const MAX_DISTANCE: f32 = 20_000.0;
    /// Where the player-set marker starts shrinking by the settings' defaults
    /// (`fQuestMarkerFullSizeDistance`, 100 hundreds of units).
    const RAMP_START: f32 = 10_000.0;
    /// Where it stops shrinking by them (`fQuestMarkerMinSizeDistance`, 150 hundreds of units), as
    /// measured (14800 to 15600 units).
    const RAMP_END: f32 = 15_000.0;
    const DISTANCES: MarkerDistances = MarkerDistances {
        fade_start: FADE_START,
        location_range: MAX_DISTANCE,
    };
    /// Where the player-set marker stands: not where location icons end.
    const FOOT_Y: f32 = 662.0;
    const MARKER_Y: f32 = CompassMarkerSettings::original().y();
    const ORIGINAL_HEIGHT: f32 = CompassMarkerSettings::original().height();

    /// The test art with its compass clips drawn `marker_height` tall (the test bounds are 10
    /// tall, from 6 above to 4 below the registration point).
    fn art(marker_height: f32) -> HudArt {
        let dir = tempfile::tempdir().unwrap();
        HudArt::load(
            &library(dir.path(), vec![], &[]),
            [TWO_FRAME_TYPE],
            marker_height,
        )
        .unwrap()
    }

    fn location(bearing_deg: f32, discovered: bool) -> CompassMarker {
        CompassMarker {
            bearing_deg,
            distance_units: FADE_START - 1.0,
            kind: CompassMarkerKind::Location {
                marker_type: TWO_FRAME_TYPE,
                discovered,
            },
        }
    }

    /// The laws by the settings' defaults.
    fn laws() -> CompassMarkerLaws {
        CompassMarkerLaws::without_records()
    }

    fn placed(art: &HudArt, heading_deg: f32, markers: Vec<CompassMarker>) -> Vec<IconPlace> {
        placed_by(art, heading_deg, markers, Some(DISTANCES), Some(laws()))
    }

    fn placed_by(
        art: &HudArt,
        heading_deg: f32,
        markers: Vec<CompassMarker>,
        distances: Option<MarkerDistances>,
        laws: Option<CompassMarkerLaws>,
    ) -> Vec<IconPlace> {
        let feed = CompassFeed {
            heading_deg,
            markers,
        };
        let mut out = vec![IconPlace {
            frame: art.frame(HUD_PLAYER_SET_CLIP_ID, 0).unwrap(),
            at: (0.0, 0.0),
            scale: 1.0,
            brightness: 1.0,
        }];
        place_icons(
            art,
            &feed,
            HOLDER,
            Strip::with_scale(SCALE),
            MARKER_Y,
            FOOT_Y,
            distances,
            laws,
            &mut out,
        );
        out
    }

    fn assert_near(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 1e-3, "{actual} vs {expected}");
    }

    #[test]
    fn a_location_icon_slides_along_the_strip_by_its_angle_off_the_view() {
        let art = art(MARKER_HEIGHT);
        for (heading, relative) in [(0.0, 16.0), (20.0, -4.0), (350.0, 26.0)] {
            let icons = placed(&art, heading, vec![location(16.0, true)]);
            assert_eq!(icons.len(), 1, "heading {heading}");
            assert_near(icons[0].at.0, 640.0 + relative * SCALE);
        }
    }

    #[test]
    fn the_art_bottom_sits_the_marker_offset_from_the_baseline_at_any_marker_height() {
        for height in [MARKER_HEIGHT, ORIGINAL_HEIGHT] {
            let art = art(height);
            let icon = placed(&art, 0.0, vec![location(0.0, true)])[0];
            let bottom = icon.at.1 + art.art_bottom(icon.frame);
            assert_near(bottom, 660.0 + MARKER_Y);
            let [_, top, _, lower] = art.bounds(icon.frame);
            assert_near(lower - top, height);
        }
    }

    #[test]
    fn a_discovered_location_shows_the_first_frame_and_an_undiscovered_one_the_second() {
        let art = art(MARKER_HEIGHT);
        let id = hud_marker_clip_id(TWO_FRAME_TYPE);
        let icons = placed(&art, 0.0, vec![location(0.0, true), location(10.0, false)]);
        assert_eq!(icons[0].frame, art.frame(&id, 0).unwrap());
        assert_eq!(icons[1].frame, art.frame(&id, 1).unwrap());
    }

    #[test]
    fn an_icon_is_placed_by_the_linear_rule_at_any_angle_off_the_view() {
        let art = art(MARKER_HEIGHT);
        for relative in [
            HALF_ANGLE_DEG,
            HALF_ANGLE_DEG + 3.0,
            -(HALF_ANGLE_DEG + 3.0),
            120.0,
        ] {
            let icons = placed(&art, 0.0, vec![location(relative, true)]);
            assert_eq!(icons.len(), 1, "{relative}");
            assert_near(icons[0].at.0, 640.0 + relative * SCALE);
        }
    }

    fn at_distance(distance_units: f32) -> IconPlace {
        let art = art(MARKER_HEIGHT);
        let marker = CompassMarker {
            distance_units,
            ..location(0.0, true)
        };
        placed(&art, 0.0, vec![marker])[0]
    }

    /// The distance of the compass range's last unit, where the law has long been at the far end.
    const JUST_INSIDE_RANGE: f32 = MAX_DISTANCE - 1.0;

    #[test]
    fn an_icon_takes_the_brightness_and_size_of_the_location_law_at_its_distance() {
        let law = laws().location;
        for (distance, nearness) in [
            (0.0, 1.0),
            (FADE_START / 2.0, 0.75),
            (FADE_START, 0.0),
            (JUST_INSIDE_RANGE, 0.0),
        ] {
            let icon = at_distance(distance);
            assert_near(icon.brightness, law.brightness(nearness));
            assert_near(icon.scale, law.size(nearness));
        }
    }

    #[test]
    fn the_icon_colour_reaches_a_factor_above_one_close_to_the_marker() {
        assert!(at_distance(0.0).brightness > 1.0);
        assert!(at_distance(3_000.0).brightness > 1.0);
        assert!(at_distance(4_014.0).brightness < 1.0);
    }

    #[test]
    fn without_a_known_fade_start_or_law_an_icon_keeps_its_colour_and_far_size() {
        let art = art(MARKER_HEIGHT);
        let near = CompassMarker {
            distance_units: 0.0,
            ..location(0.0, true)
        };
        for (distances, laws) in [(None, Some(laws())), (Some(DISTANCES), None)] {
            let icon = placed_by(&art, 0.0, vec![near], distances, laws)[0];
            assert_eq!((icon.brightness, icon.scale), (1.0, 1.0));
        }
    }

    #[test]
    fn the_art_bottom_and_the_centre_x_stay_put_as_the_icon_grows() {
        let art = art(MARKER_HEIGHT);
        for distance in [FADE_START, FADE_START / 2.0, 0.0] {
            let marker = CompassMarker {
                distance_units: distance,
                ..location(10.0, true)
            };
            let icon = placed(&art, 0.0, vec![marker])[0];
            let bottom = icon.at.1 + icon.scale * art.art_bottom(icon.frame);
            assert_near(bottom, HOLDER.1 + MARKER_Y);
            assert_near(icon.at.0, HOLDER.0 + 10.0 * SCALE);
        }
    }

    fn player_set(bearing_deg: f32, distance_units: f32) -> CompassMarker {
        CompassMarker {
            bearing_deg,
            distance_units,
            kind: CompassMarkerKind::PlayerSet,
        }
    }

    fn scale_at(distance_units: f32) -> f32 {
        let art = art(MARKER_HEIGHT);
        placed(&art, 0.0, vec![player_set(0.0, distance_units)])[0].scale
    }

    #[test]
    fn the_player_set_marker_is_not_dimmed_at_any_distance() {
        let art = art(ORIGINAL_HEIGHT);
        for distance in [0.0, FADE_START, MAX_DISTANCE, MAX_DISTANCE * 2.0] {
            let icons = placed(&art, 0.0, vec![player_set(0.0, distance)]);
            assert_eq!(icons[0].brightness, 1.0, "{distance}");
        }
    }

    #[test]
    fn the_player_set_marker_is_at_its_authored_size_up_to_the_start_of_its_ramp() {
        for distance in [0.0, 2_950.0, RAMP_START - 1.0, RAMP_START] {
            assert_eq!(scale_at(distance), 1.0, "{distance}");
        }
    }

    #[test]
    fn the_player_set_marker_is_at_its_smallest_from_the_end_of_its_ramp_on() {
        let smallest = laws().player_set.min_share;
        for distance in [
            RAMP_END,
            RAMP_END + 1.0,
            MAX_DISTANCE,
            20_950.0,
            f32::INFINITY,
        ] {
            assert_near(scale_at(distance), smallest);
        }
    }

    #[test]
    fn along_its_ramp_the_player_set_marker_shrinks_linearly() {
        let smallest = laws().player_set.min_share;
        let halfway = f32::midpoint(RAMP_START, RAMP_END);
        assert_near(scale_at(halfway), f32::midpoint(1.0, smallest));
        let (low, high) = (scale_at(RAMP_START + 1.0), scale_at(RAMP_END - 1.0));
        assert!(
            1.0 > low && low > scale_at(halfway) && scale_at(halfway) > high && high > smallest
        );
    }

    #[test]
    fn the_player_set_marker_shrinks_by_its_law_without_the_marker_distances() {
        let art = art(MARKER_HEIGHT);
        let icon = placed_by(
            &art,
            0.0,
            vec![player_set(0.0, RAMP_END)],
            None,
            Some(laws()),
        )[0];
        assert_near(icon.scale, laws().player_set.min_share);
    }

    #[test]
    fn without_the_law_or_a_distance_the_player_set_marker_keeps_its_size() {
        assert_eq!(player_set_scale(RAMP_END, None), 1.0);
        assert_eq!(player_set_scale(f32::NAN, Some(laws().player_set)), 1.0);
    }

    #[test]
    fn the_player_set_marker_stands_on_the_foot_line_at_every_scale() {
        let art = art(ORIGINAL_HEIGHT);
        for distance in [
            RAMP_START - 1.0,
            f32::midpoint(RAMP_START, RAMP_END),
            MAX_DISTANCE,
        ] {
            let icon = placed(&art, 0.0, vec![player_set(0.0, distance)])[0];
            assert_near(icon.at.1, FOOT_Y);
        }
    }

    #[test]
    fn the_player_set_marker_is_drawn_at_its_authored_size_not_the_marker_height() {
        for height in [MARKER_HEIGHT, ORIGINAL_HEIGHT] {
            let art = art(height);
            let icon = placed(&art, 0.0, vec![player_set(0.0, 0.0)])[0];
            assert_eq!(art.bounds(icon.frame), BOUNDS);
        }
    }

    #[test]
    fn the_player_set_marker_follows_the_strip_rule_and_uses_the_player_set_art() {
        let art = art(ORIGINAL_HEIGHT);
        let icons = placed(&art, 0.0, vec![player_set(330.0, 50_000.0)]);
        assert_eq!(icons.len(), 1);
        assert_eq!(
            icons[0].frame,
            art.frame(HUD_PLAYER_SET_CLIP_ID, 0).unwrap()
        );
        assert_near(icons[0].at.0, 640.0 - 30.0 * SCALE);
    }

    #[test]
    fn a_marker_type_without_art_is_left_out_and_the_rest_drawn() {
        let art = art(MARKER_HEIGHT);
        let unknown = CompassMarker {
            kind: CompassMarkerKind::Location {
                marker_type: 40,
                discovered: true,
            },
            ..location(0.0, true)
        };
        assert_eq!(
            placed(&art, 0.0, vec![unknown, location(5.0, true)]).len(),
            1
        );
    }
}
