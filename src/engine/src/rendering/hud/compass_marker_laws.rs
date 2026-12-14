//! The laws by which the compass brightens and sizes its markers with their distance, and the
//! game settings they are built from.
//!
//! Every setting is read by name from the game settings of the installed data, like
//! `iMapMarkerFadeStartDistance` ([`super::compass_range`]). Vanilla data has no record of any of
//! them, so the game uses the defaults built into its executable; each is kept here with its name
//! as read in game with `getgs` in the vanilla capture job `20261214-1553-hud_compass_f_settings`
//! (job 1553), and a record of that name in the installed data overrides it. What no setting
//! supplies is a measured constant below.

use super::art::{LargestSizes, MAX_SIZE_RATIO, drawable_at};
use super::compass_range::MarkerDistances;
use crate::assets::db::DbClient;
use crate::rendering::walk_in::positive_distance;

/// A game setting with the value the game uses when no record of it exists.
#[derive(Debug, Clone, Copy)]
struct GameSettingDefault {
    name: &'static str,
    value: f32,
}

/// The brightness of a location icon from the fade start on, in percent of the brightness at the
/// marker. Read in game, job 1553.
const MAP_MARKER_MIN_FADE_ALPHA: GameSettingDefault = GameSettingDefault {
    name: "fMapMarkerMinFadeAlpha",
    value: 40.0,
};

/// The size of a location icon from the fade start on, in percent. Read in game, job 1553.
const MAP_MARKER_MIN_PERCENT_SIZE: GameSettingDefault = GameSettingDefault {
    name: "fMapMarkerMinPercentSize",
    value: 90.0,
};

/// The size of a location icon at the marker, in percent. Read in game, job 1553.
const MAP_MARKER_MAX_PERCENT_SIZE: GameSettingDefault = GameSettingDefault {
    name: "fMapMarkerMaxPercentSize",
    value: 130.0,
};

/// Up to this distance, in [`QUEST_MARKER_DISTANCE_UNIT`]s, the player-set marker keeps its
/// authored size. Read in game, job 1553.
const QUEST_MARKER_FULL_SIZE_DISTANCE: GameSettingDefault = GameSettingDefault {
    name: "fQuestMarkerFullSizeDistance",
    value: 100.0,
};

/// From this distance, in [`QUEST_MARKER_DISTANCE_UNIT`]s, the player-set marker is at its
/// smallest. Read in game, job 1553.
const QUEST_MARKER_MIN_SIZE_DISTANCE: GameSettingDefault = GameSettingDefault {
    name: "fQuestMarkerMinSizeDistance",
    value: 150.0,
};

/// The smallest size of the player-set marker, in percent of its authored size. Read in game,
/// job 1553.
const QUEST_MARKER_MIN_PERCENT_SIZE: GameSettingDefault = GameSettingDefault {
    name: "fQuestMarkerMinPercentSize",
    value: 67.0,
};

/// The brightness factor of a location icon at the marker, on the display bytes of the HUD
/// colour; the settings range of [`MAP_MARKER_MIN_FADE_ALPHA`] to 1 is scaled by it.
///
/// No setting supplies it. Measured in game in the vanilla capture jobs
/// `20261214-1431-hud_compass_d1080` and `20261214-1650`, +-0.01: fitted 1.0996 over thirteen
/// distances of Vault 111 (0.17 G rms), 1.094 from a second case at 900 units. It also gives the
/// far factor of job `20261214-0603-hud_compass_b1080`, 0.439 (+-0.002), as 0.40 times it: the
/// icon core reads (8, 112, 9) against the HUD colour (18, 255, 21) from 10000 to 19846 units.
const NEAR_BRIGHTNESS: f32 = 1.10;

/// The power of d / D that a location icon's nearness falls with.
///
/// No setting supplies it. Measured: free fits gave 2.00 (size) and 2.03 (brightness), +-0.03,
/// with D tied to `iMapMarkerFadeStartDistance`. The distance is the 3D one.
const NEAR_EXPONENT: f32 = 2.0;

/// The game units in one unit of the quest marker size distances.
///
/// A reading made after the fact, not a setting: the readouts 100 and 150 match the measured ends
/// of the player-set marker's ramp in units of 100, the unit the marker's own distance number
/// counts in. Measured in the vanilla capture jobs `20261214-0928-hud_compass_c3_marker` and
/// `20261214-1228-hud_compass_d_marker`: size 1 up to 10000 units, 0.874 at 11950, 0.674 to 0.690
/// at about 14950 and 0.671 at 20950 (the settings' law fits at scale rms 0.008), a series from
/// 2500 to 21000 units.
const QUEST_MARKER_DISTANCE_UNIT: f32 = 100.0;

/// The near law of a location icon: how its brightness and size follow its distance `d` from the
/// marker, with D the fade start (`iMapMarkerFadeStartDistance`).
///
/// With u = 1 - (d / D)^exponent for d < D and u = 0 from D on, the icon is drawn in the HUD
/// colour times `near_brightness * lerp(min_fade_alpha, 1, u)` (a factor on the display bytes,
/// each channel limited only by the byte range) at its far size times
/// `lerp(min_percent_size, max_percent_size, u) / min_percent_size`, about the bottom of its art.
/// The brightness is a factor on the colour, not an opacity: near the marker it exceeds 1.
/// Refuted by the job 1431 data: linear laws, 1 / d laws, a cap of the size at 1.5, and a full
/// brightness distance of `iMapMarkerRevealDistance`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LocationNearLaw {
    /// The share of the brightness at the marker that is left from D on.
    pub min_fade_alpha: f32,
    /// The size from D on, in percent.
    pub min_percent_size: f32,
    /// The size at the marker, in percent.
    pub max_percent_size: f32,
    /// The brightness factor at the marker.
    pub near_brightness: f32,
    /// The power of d / D that u falls with.
    pub exponent: f32,
}

impl LocationNearLaw {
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
        self.near_brightness * lerp(self.min_fade_alpha, 1.0, nearness)
    }

    /// The factor on the far size at `nearness`.
    pub fn size(&self, nearness: f32) -> f32 {
        lerp(self.min_percent_size, self.max_percent_size, nearness) / self.min_percent_size
    }

    /// The smallest and the largest size the law draws at, the far size (1) and the size at the
    /// marker being its ends.
    fn size_range(&self) -> (f32, f32) {
        let at_marker = self.size(1.0);
        (at_marker.min(1.0), at_marker.max(1.0))
    }
}

/// The size law of the player-set marker: its authored size up to the full-size distance, then
/// linear down to its smallest share at the min-size distance, flat beyond.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerSetSizeLaw {
    /// In game units.
    pub full_size_distance: f32,
    /// In game units.
    pub min_size_distance: f32,
    /// The smallest size as a share of the authored size.
    pub min_share: f32,
}

impl PlayerSetSizeLaw {
    /// The size `distance_units` away as a share of the authored size; 1 for a distance that is not
    /// a number. The min-size distance is beyond the full-size one in every law
    /// [`CompassMarkerLaws::from_settings`] builds.
    pub fn scale(&self, distance_units: f32) -> f32 {
        if !(distance_units > self.full_size_distance) {
            return 1.0;
        }
        if distance_units >= self.min_size_distance {
            return self.min_share;
        }
        let along = (distance_units - self.full_size_distance)
            / (self.min_size_distance - self.full_size_distance);
        lerp(1.0, self.min_share, along)
    }

    /// The smallest and the largest size the law draws at: the authored size and the smallest
    /// share are its ends.
    fn size_range(&self) -> (f32, f32) {
        (self.min_share.min(1.0), self.min_share.max(1.0))
    }
}

/// Everything the compass draws its markers by that the game settings decide.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompassMarkerConfig {
    pub distances: MarkerDistances,
    pub laws: CompassMarkerLaws,
}

/// The laws of both kinds of compass marker.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompassMarkerLaws {
    pub location: LocationNearLaw,
    pub player_set: PlayerSetSizeLaw,
}

impl CompassMarkerLaws {
    /// The largest size each kind of marker is drawn at, which the HUD rasterises its art for.
    pub fn largest_sizes(&self) -> LargestSizes {
        LargestSizes {
            markers: self.location.size_range().1,
            player_set: self.player_set.size_range().1,
        }
    }

    /// The laws as the game has them when the installed data holds no record of their settings.
    #[cfg(test)]
    pub fn without_records() -> Self {
        Self::from_settings(|_| Ok(None)).expect("the executable defaults are valid settings")
    }

    /// The laws from the settings `lookup` finds by name (`Ok(None)` for no record), each missing
    /// one at its executable default. A lookup error propagates; a value the law cannot use, a
    /// min-size distance not beyond the full-size one, and sizes further apart than the HUD art
    /// can be drawn at ([`MAX_SIZE_RATIO`]), are errors naming their settings.
    fn from_settings(lookup: impl Fn(&str) -> anyhow::Result<Option<f32>>) -> anyhow::Result<Self> {
        let read = |setting: GameSettingDefault| -> anyhow::Result<f32> {
            Ok(lookup(setting.name)?.unwrap_or(setting.value))
        };
        let percent_size = |setting: GameSettingDefault| -> anyhow::Result<f32> {
            let value = read(setting)?;
            anyhow::ensure!(
                value.is_finite() && value > 0.0,
                "game setting {} is {value}, not a positive percentage",
                setting.name
            );
            Ok(value)
        };
        let quest_distance = |setting: GameSettingDefault| -> anyhow::Result<f32> {
            Ok(positive_distance(setting.name, read(setting)?)? * QUEST_MARKER_DISTANCE_UNIT)
        };
        let min_fade_alpha = read(MAP_MARKER_MIN_FADE_ALPHA)?;
        anyhow::ensure!(
            (0.0..=100.0).contains(&min_fade_alpha),
            "game setting {} is {min_fade_alpha}, not a percentage from 0 to 100",
            MAP_MARKER_MIN_FADE_ALPHA.name
        );
        let laws = Self {
            location: LocationNearLaw {
                min_fade_alpha: min_fade_alpha / 100.0,
                min_percent_size: percent_size(MAP_MARKER_MIN_PERCENT_SIZE)?,
                max_percent_size: percent_size(MAP_MARKER_MAX_PERCENT_SIZE)?,
                near_brightness: NEAR_BRIGHTNESS,
                exponent: NEAR_EXPONENT,
            },
            player_set: PlayerSetSizeLaw {
                full_size_distance: quest_distance(QUEST_MARKER_FULL_SIZE_DISTANCE)?,
                min_size_distance: quest_distance(QUEST_MARKER_MIN_SIZE_DISTANCE)?,
                min_share: percent_size(QUEST_MARKER_MIN_PERCENT_SIZE)? / 100.0,
            },
        };
        anyhow::ensure!(
            laws.player_set.min_size_distance > laws.player_set.full_size_distance,
            "game setting {} ({} units) is not beyond {} ({} units)",
            QUEST_MARKER_MIN_SIZE_DISTANCE.name,
            laws.player_set.min_size_distance,
            QUEST_MARKER_FULL_SIZE_DISTANCE.name,
            laws.player_set.full_size_distance
        );
        let drawable = |(smallest, largest): (f32, f32), settings: &str| {
            anyhow::ensure!(
                drawable_at(largest, smallest),
                "game settings {settings} size markers from {smallest} to {largest} times, \
                 more than the {MAX_SIZE_RATIO} times apart the HUD art can be drawn at"
            );
            Ok(())
        };
        drawable(
            laws.location.size_range(),
            &format!(
                "{} and {}",
                MAP_MARKER_MIN_PERCENT_SIZE.name, MAP_MARKER_MAX_PERCENT_SIZE.name
            ),
        )?;
        drawable(
            laws.player_set.size_range(),
            QUEST_MARKER_MIN_PERCENT_SIZE.name,
        )?;
        Ok(laws)
    }
}

/// The compass marker laws from the game settings of `db`, each setting without a record at its
/// executable default. A database error, a setting that is not a number, and a value the law
/// cannot use are errors naming the setting.
pub(in crate::rendering) fn load_marker_laws(db: &DbClient) -> anyhow::Result<CompassMarkerLaws> {
    CompassMarkerLaws::from_settings(|name| db.get_game_setting_number(name))
}

fn lerp(from: f32, to: f32, share: f32) -> f32 {
    from + (to - from) * share
}

#[cfg(test)]
mod tests {
    use super::*;

    const FADE_START: f32 = 10_000.0;

    fn assert_near(actual: f32, expected: f32, tolerance: f32) {
        assert!(
            (actual - expected).abs() <= tolerance,
            "{actual} vs {expected} (+-{tolerance})"
        );
    }

    /// The laws with the one setting `name` recorded as `value` and every other one missing.
    fn with_record(name: &'static str, value: f32) -> anyhow::Result<CompassMarkerLaws> {
        CompassMarkerLaws::from_settings(|asked| Ok((asked == name).then_some(value)))
    }

    #[test]
    fn the_defaults_reproduce_the_constants_fitted_before_the_settings_were_read() {
        let location = CompassMarkerLaws::without_records().location;
        // The fits of jobs 0603 and 1431, each within its uncertainty: far factor 0.439 (+-0.002),
        // near gain 0.660 (+-0.002), size gain 0.446 (+-0.003).
        assert_near(location.brightness(0.0), 0.439, 0.002);
        assert_near(
            location.brightness(1.0) - location.brightness(0.0),
            0.660,
            0.002,
        );
        assert_near(location.size(0.0), 1.0, 1e-6);
        assert_near(location.size(1.0) - 1.0, 0.446, 0.003);
    }

    #[test]
    fn the_nearness_is_one_minus_the_squared_share_of_the_fade_start_and_zero_from_it_on() {
        let location = CompassMarkerLaws::without_records().location;
        assert_near(location.nearness(0.0, FADE_START), 1.0, 1e-6);
        assert_near(location.nearness(FADE_START / 2.0, FADE_START), 0.75, 1e-6);
        assert_near(location.nearness(500.0, 1_000.0), 0.75, 1e-6);
        for distance in [FADE_START, FADE_START + 1.0, 19_999.0, f32::NAN] {
            assert_eq!(location.nearness(distance, FADE_START), 0.0, "{distance}");
        }
    }

    #[test]
    fn the_player_set_defaults_reproduce_the_measured_ramp() {
        let law = CompassMarkerLaws::without_records().player_set;
        assert_eq!(law.scale(FADE_START), 1.0);
        // The measured floor, 2/3 (+-0.015), from 15000 units on.
        assert_near(law.scale(15_000.0), 2.0 / 3.0, 0.005);
        assert_eq!(law.scale(15_000.0), law.scale(20_950.0));
        assert_near(law.scale(12_500.0), lerp(1.0, law.min_share, 0.5), 1e-6);
    }

    #[test]
    fn the_min_fade_alpha_sets_the_far_brightness_as_a_share_of_the_near_one() {
        let location = with_record("fMapMarkerMinFadeAlpha", 50.0)
            .unwrap()
            .location;
        assert_near(location.brightness(0.0), NEAR_BRIGHTNESS * 0.5, 1e-6);
        assert_near(location.brightness(1.0), NEAR_BRIGHTNESS, 1e-6);
    }

    #[test]
    fn the_percent_sizes_set_the_near_size_as_a_factor_on_the_far_one() {
        let location = with_record("fMapMarkerMinPercentSize", 100.0)
            .unwrap()
            .location;
        assert_near(location.size(0.0), 1.0, 1e-6);
        assert_near(location.size(1.0), 1.3, 1e-6);
        let location = with_record("fMapMarkerMaxPercentSize", 180.0)
            .unwrap()
            .location;
        assert_near(location.size(1.0), 2.0, 1e-6);
    }

    #[test]
    fn the_quest_marker_distances_count_in_hundreds_of_game_units() {
        let law = with_record("fQuestMarkerFullSizeDistance", 50.0)
            .unwrap()
            .player_set;
        assert_eq!(law.scale(5_000.0), 1.0);
        assert!(law.scale(5_001.0) < 1.0);
        let law = with_record("fQuestMarkerMinSizeDistance", 200.0)
            .unwrap()
            .player_set;
        assert!(law.scale(19_999.0) > law.min_share);
        assert_near(law.scale(20_000.0), law.min_share, 1e-6);
    }

    #[test]
    fn the_quest_marker_min_percent_size_sets_the_floor() {
        let law = with_record("fQuestMarkerMinPercentSize", 50.0)
            .unwrap()
            .player_set;
        assert_near(law.scale(15_000.0), 0.5, 1e-6);
        assert_near(law.scale(f32::INFINITY), 0.5, 1e-6);
    }

    #[test]
    fn the_player_set_marker_keeps_its_size_for_a_distance_that_is_not_a_number() {
        let law = CompassMarkerLaws::without_records().player_set;
        assert_eq!(law.scale(f32::NAN), 1.0);
    }

    #[test]
    fn a_min_size_distance_not_beyond_the_full_size_one_is_an_error_naming_both_settings() {
        for (name, value) in [
            ("fQuestMarkerMinSizeDistance", 100.0),
            ("fQuestMarkerMinSizeDistance", 50.0),
            ("fQuestMarkerFullSizeDistance", 150.0),
            ("fQuestMarkerFullSizeDistance", 200.0),
        ] {
            let message = with_record(name, value).unwrap_err().to_string();
            assert!(
                message.contains("fQuestMarkerMinSizeDistance")
                    && message.contains("fQuestMarkerFullSizeDistance"),
                "{name} {value}: {message}"
            );
        }
        assert!(with_record("fQuestMarkerMinSizeDistance", 100.5).is_ok());
    }

    #[test]
    fn a_value_the_law_cannot_use_is_an_error_naming_its_setting() {
        for (name, value) in [
            ("fMapMarkerMinFadeAlpha", -1.0),
            ("fMapMarkerMinFadeAlpha", 101.0),
            ("fMapMarkerMinFadeAlpha", f32::NAN),
            ("fMapMarkerMinPercentSize", 0.0),
            ("fMapMarkerMaxPercentSize", f32::INFINITY),
            ("fQuestMarkerFullSizeDistance", 0.0),
            ("fQuestMarkerMinSizeDistance", -150.0),
            ("fQuestMarkerMinPercentSize", f32::NAN),
        ] {
            let error = with_record(name, value).unwrap_err();
            assert!(error.to_string().contains(name), "{name} {value}: {error}");
        }
    }

    #[test]
    fn the_largest_sizes_are_the_location_icon_s_at_the_marker_and_the_authored_player_set_marker()
    {
        let largest = CompassMarkerLaws::without_records().largest_sizes();
        assert_near(largest.markers, 130.0 / 90.0, 1e-6);
        assert_eq!(largest.player_set, 1.0);
        let grown = with_record("fQuestMarkerMinPercentSize", 150.0)
            .unwrap()
            .largest_sizes();
        assert_eq!(grown.player_set, 1.5);
        let shrinking = with_record("fMapMarkerMaxPercentSize", 60.0)
            .unwrap()
            .largest_sizes();
        assert_eq!(shrinking.markers, 1.0);
    }

    #[test]
    fn sizes_further_apart_than_the_hud_art_can_be_drawn_at_are_an_error_naming_the_settings() {
        let apart = 90.0 * MAX_SIZE_RATIO;
        let error = with_record("fMapMarkerMaxPercentSize", apart * 1.01).unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("fMapMarkerMinPercentSize")
                && message.contains("fMapMarkerMaxPercentSize"),
            "{message}"
        );
        assert!(with_record("fMapMarkerMaxPercentSize", apart * 0.99).is_ok());
        let smallest = 100.0 / MAX_SIZE_RATIO;
        let error = with_record("fQuestMarkerMinPercentSize", smallest * 0.99).unwrap_err();
        assert!(
            error.to_string().contains("fQuestMarkerMinPercentSize"),
            "{error}"
        );
        assert!(with_record("fQuestMarkerMinPercentSize", smallest * 1.01).is_ok());
    }

    #[test]
    fn markers_drawn_exactly_the_size_ratio_limit_apart_are_accepted() {
        let laws = CompassMarkerLaws::from_settings(|asked| match asked {
            "fMapMarkerMinPercentSize" => Ok(Some(100.0)),
            "fMapMarkerMaxPercentSize" => Ok(Some(100.0 * MAX_SIZE_RATIO)),
            _ => Ok(None),
        })
        .unwrap();
        assert_eq!(laws.largest_sizes().markers, MAX_SIZE_RATIO);
    }

    #[test]
    fn the_size_ratio_limit_bounds_absurd_percentages_and_lets_equal_ones_cancel() {
        let error = with_record("fMapMarkerMaxPercentSize", 1e9).unwrap_err();
        assert!(
            error.to_string().contains("fMapMarkerMaxPercentSize"),
            "{error}"
        );
        let error = with_record("fQuestMarkerMinPercentSize", 1e9).unwrap_err();
        assert!(
            error.to_string().contains("fQuestMarkerMinPercentSize"),
            "{error}"
        );
        let both = CompassMarkerLaws::from_settings(|name| {
            Ok(matches!(
                name,
                "fMapMarkerMinPercentSize" | "fMapMarkerMaxPercentSize"
            )
            .then_some(1e9))
        })
        .unwrap();
        assert_eq!(both.location.size(1.0), 1.0);
    }

    #[test]
    fn a_lookup_error_propagates() {
        let result = CompassMarkerLaws::from_settings(|name| {
            anyhow::bail!("game setting {name} is of type string, not a number")
        });
        assert!(result.is_err());
    }
}
