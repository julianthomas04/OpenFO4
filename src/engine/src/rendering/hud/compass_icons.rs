//! The compass marker icons: each location marker and the player-set marker of the feed drawn
//! at its place on the strip ([`Strip`]), with the bottom of its art `fCompMarkerY` from the
//! baseline, in the art loaded at the compass marker height ([`HudArt::load`]). A discovered
//! location shows its marker's first frame, an undiscovered one the second.
//!
//! Measured in the vanilla capture jobs `20261214-0057-hud_compass_strip` and
//! `20261214-0603-hud_compass_b1080`: location icons follow the strip's linear rule to 0.2 screen
//! pixels at 1080p at any angle and are cut at the strip's clip edge ([`Strip::edge`]) rather than
//! hidden at an angle (partly visible to about 53 degrees off the view, gone at 54), and their art
//! ends 3.0 stage pixels above the baseline. Here an icon is placed unbounded and the scene cuts
//! it at the edge ([`ArtBuilder::frame`](super::art::ArtBuilder::frame)).
//!
//! Brightness by distance ([`FAR_ALPHA`]): beyond the fade start the icon is dimmed. Below the
//! fade start vanilla brightens the icon to the full HUD colour by about 4780 units and enlarges
//! it (height 34.55 px at 2159 units against 23.54 px from 10000 on, at 1920x1080); that near law
//! is measured but not settled, so an icon below the fade start is drawn at full brightness and
//! its normal size.
//!
//! The player-set marker is placed by the same rules but never dimmed: its brightness is not
//! measured, nor is the dimming of any other kind the feed may gain. Open: how the original
//! draws it near the strip ends (the quest marker of the same widget pins to the bar end instead
//! of vanishing), its size (the quest marker is drawn at 2/3 of its authored size with its foot
//! on the baseline, not at the marker height) and its distance text; none of these is measured.

use super::art::{ArtFrame, Discovery, HudArt};
use super::compass_strip::Strip;
use crate::assets::pipboy_art::HUD_PLAYER_SET_CLIP_ID;
use crate::sim::{CompassFeed, CompassMarkerKind};

/// The opacity of a location icon from the fade start distance on, up to the compass's range.
///
/// Measured in the vanilla capture job `20261214-0603-hud_compass_b1080`: the icon core of Vault
/// 111, Sanctuary and the hollow icons reads (8, 112, 9) against the HUD colour (18, 255, 21), a
/// factor of 0.439 (+-0.01) at 10000, 12960, 14996, 16904, 19489 and 19846 units, constant over
/// the whole span. Whether the original dims the icon's alpha or its colour could not be told
/// apart, as the icon lies wholly on its own opaque shadow; it is applied as alpha here, so the
/// icon blends over the panel behind it. The shadow is not dimmed.
pub const FAR_ALPHA: f32 = 0.439;

/// One icon to draw: its frame, the stage point of its registration point and the factor on the
/// opacity of the icon itself (its shadow keeps full opacity).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IconPlace {
    pub frame: ArtFrame,
    pub at: (f32, f32),
    pub dim: f32,
}

/// The opacity factor of a marker `distance_units` away when icons fade from `fade_start` on
/// (`None` before it is known: no icon is dimmed).
fn dim_of(kind: CompassMarkerKind, distance_units: f32, fade_start: Option<f32>) -> f32 {
    match (kind, fade_start) {
        (CompassMarkerKind::Location { .. }, Some(start)) if distance_units >= start => FAR_ALPHA,
        _ => 1.0,
    }
}

/// Replaces `out` with the icons of `feed`, around the marker holder at the stage point `holder`,
/// with the art bottom `marker_y` stage pixels below the holder, dimmed by their distance from
/// `fade_start` on. An icon beyond the strip's clip edge is placed all the same; cutting it is the
/// drawing's part. A marker whose art `art` lacks is left out; the art loaded at start covers
/// every marker type of the catalog the feed reads; so is one whose bearing or whose view heading
/// is not a number.
pub fn place_icons(
    art: &HudArt,
    feed: &CompassFeed,
    holder: (f32, f32),
    strip: Strip,
    marker_y: f32,
    fade_start: Option<f32>,
    out: &mut Vec<IconPlace>,
) {
    out.clear();
    out.extend(feed.markers.iter().filter_map(|marker| {
        let offset = strip.offset_of_bearing_unbounded(marker.bearing_deg, feed.heading_deg);
        if !offset.is_finite() {
            return None;
        }
        let frame = match marker.kind {
            CompassMarkerKind::Location {
                marker_type,
                discovered,
            } => {
                let discovery = if discovered {
                    Discovery::Discovered
                } else {
                    Discovery::Undiscovered
                };
                art.marker(marker_type, discovery)?
            }
            CompassMarkerKind::PlayerSet => art.frame(HUD_PLAYER_SET_CLIP_ID, 0)?,
        };
        Some(IconPlace {
            frame,
            at: (
                holder.0 + offset,
                holder.1 + marker_y - art.art_bottom(frame),
            ),
            dim: dim_of(marker.kind, marker.distance_units, fade_start),
        })
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::pipboy_art::hud_marker_clip_id;
    use crate::rendering::hud::CompassMarkerSettings;
    use crate::rendering::hud::art::test_support::{MARKER_HEIGHT, TWO_FRAME_TYPE, library};
    use crate::rendering::hud::compass_strip::HALF_ANGLE_DEG;
    use crate::sim::CompassMarker;

    const HOLDER: (f32, f32) = (640.0, 660.0);
    const SCALE: f32 = 3.0;
    /// A fade start apart from every distance the other tests use.
    const FADE_START: f32 = 10_000.0;
    /// The compass's location range as the original sets it, which markers never exceed.
    const MAX_DISTANCE: f32 = 20_000.0;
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
        placed_fading(art, heading_deg, markers, Some(FADE_START))
    }

    fn placed_fading(
        art: &HudArt,
        heading_deg: f32,
        markers: Vec<CompassMarker>,
        fade_start: Option<f32>,
    ) -> Vec<IconPlace> {
        let feed = CompassFeed {
            heading_deg,
            markers,
        };
        let mut out = vec![IconPlace {
            frame: art.frame(HUD_PLAYER_SET_CLIP_ID, 0).unwrap(),
            at: (0.0, 0.0),
            dim: 1.0,
        }];
        place_icons(
            art,
            &feed,
            HOLDER,
            Strip::with_scale(SCALE),
            MARKER_Y,
            fade_start,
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

    fn dim_at(distance_units: f32) -> f32 {
        let art = art(MARKER_HEIGHT);
        let marker = CompassMarker {
            distance_units,
            ..location(0.0, true)
        };
        placed(&art, 0.0, vec![marker])[0].dim
    }

    #[test]
    fn a_location_icon_is_dimmed_from_the_fade_start_on_up_to_the_range() {
        for distance in [
            FADE_START,
            FADE_START + 1.0,
            MAX_DISTANCE - 1.0,
            MAX_DISTANCE,
        ] {
            assert_eq!(dim_at(distance), FAR_ALPHA, "{distance}");
        }
    }

    #[test]
    fn a_location_icon_below_the_fade_start_is_drawn_at_full_brightness() {
        for distance in [0.0, 2_159.0, FADE_START - 1.0] {
            assert_eq!(dim_at(distance), 1.0, "{distance}");
        }
    }

    #[test]
    fn without_a_known_fade_start_no_icon_is_dimmed() {
        let art = art(MARKER_HEIGHT);
        let far = CompassMarker {
            distance_units: MAX_DISTANCE,
            ..location(0.0, true)
        };
        assert_eq!(placed_fading(&art, 0.0, vec![far], None)[0].dim, 1.0);
    }

    #[test]
    fn the_player_set_marker_is_not_dimmed_at_any_distance() {
        let art = art(ORIGINAL_HEIGHT);
        let marker = CompassMarker {
            bearing_deg: 0.0,
            distance_units: MAX_DISTANCE * 2.0,
            kind: CompassMarkerKind::PlayerSet,
        };
        assert_eq!(placed(&art, 0.0, vec![marker])[0].dim, 1.0);
    }

    #[test]
    fn the_player_set_marker_follows_the_same_placement() {
        let art = art(ORIGINAL_HEIGHT);
        let marker = CompassMarker {
            bearing_deg: 330.0,
            distance_units: 50_000.0,
            kind: CompassMarkerKind::PlayerSet,
        };
        let icons = placed(&art, 0.0, vec![marker]);
        assert_eq!(icons.len(), 1);
        assert_eq!(
            icons[0].frame,
            art.frame(HUD_PLAYER_SET_CLIP_ID, 0).unwrap()
        );
        assert_near(icons[0].at.0, 640.0 - 30.0 * SCALE);
        assert_near(
            icons[0].at.1 + art.art_bottom(icons[0].frame),
            660.0 + MARKER_Y,
        );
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
