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
//! `hud/player_set` at its authored size, scaled by the distance ([`player_set_scale`]), with its
//! foot (the clip's registration point) on the bottom of the compass bar rather than at the
//! location marker height, and it is never dimmed.

use super::art::{ArtFrame, Discovery, HudArt};
use super::compass_range::MarkerDistances;
use super::compass_strip::Strip;
use crate::assets::pipboy_art::HUD_PLAYER_SET_CLIP_ID;
use crate::sim::{CompassFeed, CompassMarkerKind};

/// The near law of a location icon: how its brightness and size follow its distance `d` from the
/// marker, with D the fade start (`iMapMarkerFadeStartDistance`, read from the game settings).
///
/// Measured defaults, origin in game data not yet found (search under way): every constant below
/// is read from the vanilla capture job `20261214-1431-hud_compass_d1080`, thirteen distances of
/// Vault 111 at 1920x1080, apart from the far factor, which jobs A to D agree on. With
/// u = 1 - (d / D)^exponent for d < D and u = 0 from D on, the icon is drawn in the HUD colour
/// times `far_factor + near_gain * u` (a factor on the display bytes, each channel limited only by
/// the byte range) at its far size times `1 + size_gain * u`. The placing code reads the law only
/// through this type, so a constant read from game data replaces its measured default in
/// [`Self::measured`] alone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LocationNearLaw {
    /// The brightness factor from D on, up to the compass's range.
    pub far_factor: f32,
    /// How far the brightness factor rises above the far factor at d = 0.
    pub near_gain: f32,
    /// How far the size factor rises above 1 at d = 0.
    pub size_gain: f32,
    /// The power of d / D that u falls with.
    pub exponent: f32,
}

impl LocationNearLaw {
    /// The measured defaults ([`FAR_FACTOR`], [`NEAR_GAIN`], [`SIZE_GAIN`], [`NEAR_EXPONENT`]).
    pub const fn measured() -> Self {
        Self {
            far_factor: FAR_FACTOR,
            near_gain: NEAR_GAIN,
            size_gain: SIZE_GAIN,
            exponent: NEAR_EXPONENT,
        }
    }

    /// How near the marker is, from 0 at the fade start and beyond to 1 at the marker. 0 for a
    /// distance that is not a number.
    pub fn nearness(&self, distance_units: f32, fade_start: f32) -> f32 {
        if !(distance_units < fade_start) {
            return 0.0;
        }
        1.0 - (distance_units.max(0.0) / fade_start).powf(self.exponent)
    }

    /// The factor on the display bytes of the HUD colour at `nearness`.
    pub fn brightness(&self, nearness: f32) -> f32 {
        self.far_factor + self.near_gain * nearness
    }

    /// The factor on the far size at `nearness`.
    pub fn size(&self, nearness: f32) -> f32 {
        1.0 + self.size_gain * nearness
    }
}

/// The brightness factor of a location icon from the fade start distance on, up to the compass's
/// range.
///
/// Measured in the vanilla capture job `20261214-0603-hud_compass_b1080`: the icon core of Vault
/// 111, Sanctuary and the hollow icons reads (8, 112, 9) against the HUD colour (18, 255, 21), a
/// factor of 0.439 (+-0.002) at 10000, 12960, 14996, 16904, 19489 and 19846 units, constant over
/// the whole span. It is a factor on the colour, not an opacity: below the fade start it exceeds 1.
pub const FAR_FACTOR: f32 = 0.439;

/// How far the brightness factor of a location icon rises above [`FAR_FACTOR`] at distance 0:
/// 0.660 (+-0.002).
///
/// Fitted in the vanilla capture job `20261214-1431-hud_compass_d1080` to one marker (Vault 111) at
/// thirteen distances, residual 0.18 G rms. Refuted by the same data: linear laws (to a fitted near
/// distance, to half the fade start, to the reveal distance, mirrored from the player-set marker),
/// 1 / d laws and a cap of the size at 1.5. Nothing changes at `iMapMarkerRevealDistance`.
pub const NEAR_GAIN: f32 = 0.660;

/// How far the size factor of a location icon rises above 1 at distance 0: 0.446 (+-0.003).
///
/// Fitted in the same job to the same marker, residual 0.05 px rms; the brightness and the size
/// are linear in the same u (their gains are in a fixed ratio).
pub const SIZE_GAIN: f32 = 0.446;

/// The power of d / D that a location icon's nearness falls with.
///
/// Free fits gave 2.00 (size) and 2.03 (brightness); with D, which free fits put at 9998 to 10010
/// units, tied to `iMapMarkerFadeStartDistance`. The distance is the 3D one (the job's other
/// markers fit it; this job cannot tell it from the horizontal one).
pub const NEAR_EXPONENT: f32 = 2.0;

/// The size of the player-set marker at and beyond the end of its shrinking ramp, as a share of
/// its authored size.
///
/// Measured in the vanilla capture jobs `20261214-0928-hud_compass_c3_marker` and
/// `20261214-1228-hud_compass_d_marker` at 1920x1080 from the sub-pixel edges of the marker's
/// head: 0.671 at 20950 units, 0.674 to 0.690 at about 14950, 0.667 as the floor of the fit.
/// Uncertainty about +-0.015, from one series; a second series is requested, and the prediction
/// for it is hashed.
pub const PLAYER_SET_FAR_SCALE: f32 = 2.0 / 3.0;

/// Where the player-set marker's shrinking ends, as the share of the way from the fade start
/// distance to the compass's location range: the midpoint.
///
/// Measured in the same series: the size is 1 up to 10000 units, 0.874 at 11950, 0.674 to 0.690
/// at about 14950 and 0.671 at 20950, which puts the end of the ramp between 14800 and 15600
/// units. With the original's settings (fade start 10000, location range 20000) the midpoint is
/// 15000. That the original ties the end to these two settings is an inference from that number
/// alone; the one series cannot tell it from a constant 15000, and a second series is requested,
/// with its prediction hashed. The ramp is linear in the distance (a 10000 / distance law with
/// the same floor misses the 11950 point by 2.5 times the measurement error).
pub const PLAYER_SET_RAMP_END_SHARE: f32 = 0.5;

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
/// law changes it from `fade_start` on. Without a known fade start the icon keeps the full colour
/// and its far size.
fn location_look(law: LocationNearLaw, distance_units: f32, fade_start: Option<f32>) -> (f32, f32) {
    match fade_start {
        Some(start) => {
            let nearness = law.nearness(distance_units, start);
            (law.brightness(nearness), law.size(nearness))
        }
        None => (1.0, 1.0),
    }
}

/// The size of the player-set marker `distance_units` away, as a share of its authored size: 1 up
/// to the fade start, then linear down to [`PLAYER_SET_FAR_SCALE`] at the end of the ramp
/// ([`PLAYER_SET_RAMP_END_SHARE`] of the way to the location range), flat beyond. 1 while the
/// distances are not known or the distance is not a number.
pub fn player_set_scale(distance_units: f32, distances: Option<MarkerDistances>) -> f32 {
    let Some(MarkerDistances {
        fade_start,
        location_range,
    }) = distances
    else {
        return 1.0;
    };
    if !(distance_units > fade_start) {
        return 1.0;
    }
    let ramp_end = fade_start + (location_range - fade_start) * PLAYER_SET_RAMP_END_SHARE;
    if distance_units >= ramp_end {
        return PLAYER_SET_FAR_SCALE;
    }
    let along = (distance_units - fade_start) / (ramp_end - fade_start);
    1.0 + (PLAYER_SET_FAR_SCALE - 1.0) * along
}

/// Replaces `out` with the icons of `feed`, around the marker holder at the stage point `holder`:
/// a location icon with its art bottom `marker_y` stage pixels below the holder, with the
/// brightness and size `law` gives at its distance; the player-set marker with its foot at the stage height
/// `foot_y`, scaled by its distance. An icon beyond the strip's clip edge is placed all the same;
/// cutting it is the drawing's part. A marker whose art `art` lacks is left out; the art loaded at
/// start covers every marker type of the catalog the feed reads; so is one whose bearing or whose
/// view heading is not a number.
pub fn place_icons(
    art: &HudArt,
    feed: &CompassFeed,
    holder: (f32, f32),
    strip: Strip,
    marker_y: f32,
    foot_y: f32,
    distances: Option<MarkerDistances>,
    law: LocationNearLaw,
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
                    law,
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
                scale: player_set_scale(marker.distance_units, distances),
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
    /// Where the player-set marker stops shrinking with these two settings: the midpoint of
    /// [`FADE_START`] and [`MAX_DISTANCE`], as measured (14800 to 15600 units).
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

    fn placed(art: &HudArt, heading_deg: f32, markers: Vec<CompassMarker>) -> Vec<IconPlace> {
        placed_by(art, heading_deg, markers, Some(DISTANCES))
    }

    fn placed_by(
        art: &HudArt,
        heading_deg: f32,
        markers: Vec<CompassMarker>,
        distances: Option<MarkerDistances>,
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
            LocationNearLaw::measured(),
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

    const U_AT_HALF: f32 = 0.75;
    /// The distance of the compass range's last unit, where the law has long been at the far end.
    const JUST_INSIDE_RANGE: f32 = MAX_DISTANCE - 1.0;

    #[test]
    fn the_nearness_is_one_minus_the_squared_share_of_the_fade_start_and_zero_from_it_on() {
        let law = LocationNearLaw::measured();
        assert_near(law.nearness(0.0, FADE_START), 1.0);
        assert_near(law.nearness(FADE_START / 2.0, FADE_START), U_AT_HALF);
        for distance in [FADE_START, FADE_START + 1.0, JUST_INSIDE_RANGE, f32::NAN] {
            assert_eq!(law.nearness(distance, FADE_START), 0.0, "{distance}");
        }
    }

    #[test]
    fn the_brightness_and_size_factors_are_the_measured_ones_at_the_ends_and_halfway() {
        let law = LocationNearLaw::measured();
        for (distance, brightness, size) in [
            (0.0, FAR_FACTOR + NEAR_GAIN, 1.0 + SIZE_GAIN),
            (
                FADE_START / 2.0,
                FAR_FACTOR + NEAR_GAIN * U_AT_HALF,
                1.0 + SIZE_GAIN * U_AT_HALF,
            ),
            (FADE_START, FAR_FACTOR, 1.0),
            (JUST_INSIDE_RANGE, FAR_FACTOR, 1.0),
        ] {
            let icon = at_distance(distance);
            assert_near(icon.brightness, brightness);
            assert_near(icon.scale, size);
            let nearness = law.nearness(distance, FADE_START);
            assert_near(law.brightness(nearness), brightness);
            assert_near(law.size(nearness), size);
        }
    }

    #[test]
    fn the_measured_constants_are_the_ones_fitted_to_the_vault_111_series() {
        assert_eq!(
            LocationNearLaw::measured(),
            LocationNearLaw {
                far_factor: 0.439,
                near_gain: 0.660,
                size_gain: 0.446,
                exponent: 2.0,
            }
        );
    }

    #[test]
    fn the_law_follows_the_fade_start_setting_and_its_own_constants() {
        let half_way =
            |fade_start: f32| LocationNearLaw::measured().nearness(fade_start / 2.0, fade_start);
        assert_near(half_way(FADE_START), U_AT_HALF);
        assert_near(half_way(1_000.0), U_AT_HALF);
        let linear = LocationNearLaw {
            exponent: 1.0,
            ..LocationNearLaw::measured()
        };
        assert_near(linear.nearness(FADE_START / 2.0, FADE_START), 0.5);
    }

    #[test]
    fn the_icon_colour_reaches_a_factor_above_one_close_to_the_marker() {
        assert!(at_distance(0.0).brightness > 1.0);
        assert!(at_distance(3_000.0).brightness > 1.0);
        assert!(at_distance(4_014.0).brightness < 1.0);
    }

    #[test]
    fn without_a_known_fade_start_an_icon_keeps_its_colour_and_far_size() {
        let art = art(MARKER_HEIGHT);
        let near = CompassMarker {
            distance_units: 0.0,
            ..location(0.0, true)
        };
        let icon = placed_by(&art, 0.0, vec![near], None)[0];
        assert_eq!((icon.brightness, icon.scale), (1.0, 1.0));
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
    fn the_player_set_marker_is_at_its_authored_size_up_to_the_fade_start() {
        for distance in [0.0, 2_950.0, FADE_START - 1.0, FADE_START] {
            assert_eq!(scale_at(distance), 1.0, "{distance}");
        }
    }

    #[test]
    fn the_player_set_marker_is_two_thirds_of_its_size_at_the_midpoint_and_beyond() {
        for distance in [
            RAMP_END,
            RAMP_END + 1.0,
            MAX_DISTANCE,
            20_950.0,
            f32::INFINITY,
        ] {
            assert_near(scale_at(distance), PLAYER_SET_FAR_SCALE);
        }
        assert_near(PLAYER_SET_FAR_SCALE, 2.0 / 3.0);
    }

    #[test]
    fn between_the_fade_start_and_the_midpoint_the_player_set_marker_shrinks_linearly() {
        let halfway = f32::midpoint(FADE_START, RAMP_END);
        assert_near(scale_at(halfway), f32::midpoint(1.0, PLAYER_SET_FAR_SCALE));
        let (low, high) = (scale_at(FADE_START + 1.0), scale_at(RAMP_END - 1.0));
        assert!(
            1.0 > low
                && low > scale_at(halfway)
                && scale_at(halfway) > high
                && high > PLAYER_SET_FAR_SCALE
        );
    }

    #[test]
    fn the_midpoint_follows_the_two_settings() {
        let narrow = MarkerDistances {
            fade_start: 1_000.0,
            location_range: 3_000.0,
        };
        assert_near(
            player_set_scale(1_500.0, Some(narrow)),
            f32::midpoint(1.0, PLAYER_SET_FAR_SCALE),
        );
        assert_near(
            player_set_scale(2_000.0, Some(narrow)),
            PLAYER_SET_FAR_SCALE,
        );
    }

    #[test]
    fn a_range_not_beyond_the_fade_start_gives_a_step_not_a_division_by_nothing() {
        let backwards = MarkerDistances {
            fade_start: 1_000.0,
            location_range: 1_000.0,
        };
        assert_eq!(player_set_scale(1_000.0, Some(backwards)), 1.0);
        assert_near(
            player_set_scale(1_001.0, Some(backwards)),
            PLAYER_SET_FAR_SCALE,
        );
    }

    #[test]
    fn without_the_distances_or_a_distance_the_player_set_marker_keeps_its_size() {
        assert_eq!(player_set_scale(15_000.0, None), 1.0);
        assert_eq!(player_set_scale(f32::NAN, Some(DISTANCES)), 1.0);
    }

    #[test]
    fn the_player_set_marker_stands_on_the_foot_line_at_every_scale() {
        let art = art(ORIGINAL_HEIGHT);
        for distance in [
            FADE_START - 1.0,
            f32::midpoint(FADE_START, RAMP_END),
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
