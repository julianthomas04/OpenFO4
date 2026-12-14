//! The compass marker icons: each location marker and the player-set marker of the feed drawn
//! at its place on the strip ([`Strip`]), with the bottom of its art `fCompMarkerY` from the
//! baseline, in the art loaded at the compass marker height ([`HudArt::load`]). A discovered
//! location shows its marker's first frame, an undiscovered one the second.
//!
//! Measured in the vanilla capture job `20261214-0057-hud_compass_strip`: location icons follow
//! the strip's linear rule to 0.2 screen pixels at 1080p, are shown at 44 degrees off the view
//! and gone at 54 (whether the original cuts them at the half angle, and whether it removes them
//! whole or clips them, is pending; they are removed whole here), and their art ends 3.0 stage
//! pixels above the baseline. Not done here: vanilla draws them at 0.44 of the HUD colour at
//! 10000 and 12960 game units, but how that depends on distance is not measured yet, so they are
//! drawn at the full HUD colour.
//!
//! The player-set marker is placed by the same rules. Open: how the original draws it near the
//! strip ends (the quest marker of the same widget pins to the bar end instead of vanishing), its
//! size (the quest marker is drawn at 2/3 of its authored size with its foot on the baseline, not
//! at the marker height) and its distance text; none of these is measured.

use super::art::{ArtFrame, Discovery, HudArt};
use super::compass_strip::Strip;
use crate::assets::pipboy_art::HUD_PLAYER_SET_CLIP_ID;
use crate::sim::{CompassFeed, CompassMarkerKind};

/// One icon to draw: its frame and the stage point of its registration point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IconPlace {
    pub frame: ArtFrame,
    pub at: (f32, f32),
}

/// Replaces `out` with the icons of `feed` inside the strip, around the marker holder at the
/// stage point `holder`, with the art bottom `marker_y` stage pixels below the holder. A marker
/// whose art `art` lacks is left out; the art loaded at start covers every marker type of the
/// catalog the feed reads.
pub fn place_icons(
    art: &HudArt,
    feed: &CompassFeed,
    holder: (f32, f32),
    strip: Strip,
    marker_y: f32,
    out: &mut Vec<IconPlace>,
) {
    out.clear();
    out.extend(feed.markers.iter().filter_map(|marker| {
        let offset = strip.offset_of_bearing(marker.bearing_deg, feed.heading_deg)?;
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
            distance_units: 10_000.0,
            kind: CompassMarkerKind::Location {
                marker_type: TWO_FRAME_TYPE,
                discovered,
            },
        }
    }

    fn placed(art: &HudArt, heading_deg: f32, markers: Vec<CompassMarker>) -> Vec<IconPlace> {
        let feed = CompassFeed {
            heading_deg,
            markers,
        };
        let mut out = vec![IconPlace {
            frame: art.frame(HUD_PLAYER_SET_CLIP_ID, 0).unwrap(),
            at: (0.0, 0.0),
        }];
        place_icons(
            art,
            &feed,
            HOLDER,
            Strip::with_scale(SCALE),
            MARKER_Y,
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
    fn icons_show_only_strictly_inside_the_half_angle() {
        let art = art(MARKER_HEIGHT);
        let count = |bearing: f32| placed(&art, 0.0, vec![location(bearing, true)]).len();
        assert_eq!(count(HALF_ANGLE_DEG - 0.1), 1);
        assert_eq!(count(-(HALF_ANGLE_DEG - 0.1)), 1);
        assert_eq!(count(HALF_ANGLE_DEG), 0);
        assert_eq!(count(HALF_ANGLE_DEG + 0.1), 0);
        assert_eq!(count(360.0 - HALF_ANGLE_DEG - 0.1), 0);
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
        assert_eq!(
            placed(
                &art,
                0.0,
                vec![CompassMarker {
                    bearing_deg: 60.0,
                    ..marker
                }]
            ),
            []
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
