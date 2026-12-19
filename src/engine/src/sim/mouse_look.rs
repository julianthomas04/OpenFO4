//! How the original turns a drawn frame's mouse motion into the look input of the player's graph,
//! read from its graph variables logged in the running game (`GetAnimationVariableFloat` on the
//! player during mouse turns): `fControllerXRaw` and `fControllerYRaw` follow the frame's raw mouse
//! counts over `fMouseHeadingNormalizeMax`, clamped to one. The engine's own mouse turns the view at
//! its own rate per count, so the original's counts are recovered from how far the view turned: the
//! counts that turn the original's view as far. Live mouse motion and a replay's recorded turns
//! both reach the graph that way, frame by frame.

use std::f32::consts::PI;

use glam::Vec2;

use crate::assets::ini::{GameIni, IniError, IniKey};

const HEADING_SENSITIVITY: IniKey = IniKey::new("Controls", "fMouseHeadingSensitivity");
const HEADING_X_SCALE: IniKey = IniKey::new("Controls", "fMouseHeadingXScale");
const HEADING_Y_SCALE: IniKey = IniKey::new("Controls", "fMouseHeadingYScale");
const PITCH_SPEED_RATIO: IniKey = IniKey::new("Controls", "fPitchSpeedRatio");
const HEADING_NORMALIZE_MAX: IniKey = IniKey::new("Controls", "fMouseHeadingNormalizeMax");

/// `fPitchSpeedRatio` as read in the running game's console; none of the game's INIs sets it. The
/// 15.70 mouse counts per degree of pitch measured in the game agree with it (15.75).
const DEFAULT_PITCH_SPEED_RATIO: f32 = 0.56;
/// `fMouseHeadingNormalizeMax` as read in the running game's console; none of the game's INIs sets
/// it. The logged `fControllerXRaw` stops growing at this many counts per frame.
const DEFAULT_HEADING_NORMALIZE_MAX: f32 = 20.0;

/// The original's mouse look settings. Only [`MouseLookSettings::from_ini`] builds one, so every
/// value is a finite number above 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MouseLookSettings {
    heading_sensitivity: f32,
    heading_x_scale: f32,
    heading_y_scale: f32,
    pitch_speed_ratio: f32,
    heading_normalize_max: f32,
}

impl MouseLookSettings {
    /// The sensitivity and the two axis scales come from the INI cascade, which carries them in
    /// the original (`Fallout4Prefs.ini` and `Fallout4.ini`); the pitch speed ratio and the
    /// normaliser take the original's built-in values unless an INI sets them, as in the original.
    pub fn from_ini(ini: &GameIni) -> Result<Self, IniError> {
        Ok(Self {
            heading_sensitivity: ini.require_positive(HEADING_SENSITIVITY)?,
            heading_x_scale: ini.require_positive(HEADING_X_SCALE)?,
            heading_y_scale: ini.require_positive(HEADING_Y_SCALE)?,
            pitch_speed_ratio: built_in_or(ini, PITCH_SPEED_RATIO, DEFAULT_PITCH_SPEED_RATIO)?,
            heading_normalize_max: built_in_or(
                ini,
                HEADING_NORMALIZE_MAX,
                DEFAULT_HEADING_NORMALIZE_MAX,
            )?,
        })
    }

    /// Radians the original turns the view by per mouse count: to the right per count right, and
    /// up per count up. `fMouseHeadingXScale` times `fMouseHeadingSensitivity` half turns; the
    /// pitch slower by `fPitchSpeedRatio`. At the default settings that is 8.82 counts per degree
    /// of yaw and 15.75 of pitch; 8.83 and 15.70 were measured in the game.
    fn radians_per_count(&self) -> Vec2 {
        let half_turns = Vec2::new(
            self.heading_x_scale,
            self.heading_y_scale * self.pitch_speed_ratio,
        ) * self.heading_sensitivity;
        half_turns * PI
    }

    /// The raw mouse counts the original needs to turn the view by `view_turn` (yaw right and
    /// pitch up, radians), in its convention: right and down are positive.
    fn counts(&self, view_turn: Vec2) -> Vec2 {
        let counts_right_up = view_turn / self.radians_per_count();
        Vec2::new(counts_right_up.x, -counts_right_up.y)
    }

    /// The look input a drawn frame whose view turned by `view_turn` (yaw right and pitch up,
    /// radians) gives the graph: the frame's counts over `fMouseHeadingNormalizeMax`, clamped to
    /// `[-1, 1]`; right and up are positive. The counts of a frame count whole, whatever its time.
    pub fn frame_input(&self, view_turn: Vec2) -> Vec2 {
        let counts = self.counts(view_turn);
        (Vec2::new(counts.x, -counts.y) / self.heading_normalize_max).clamp(-Vec2::ONE, Vec2::ONE)
    }

    /// The view turn (yaw right and pitch up, radians) of `counts_right_up` mouse counts.
    #[cfg(test)]
    pub(crate) fn view_turn_of_counts(&self, counts_right_up: Vec2) -> Vec2 {
        counts_right_up * self.radians_per_count()
    }
}

/// The setting from the INI, else the original's built-in `default`, with a note in the log.
fn built_in_or(ini: &GameIni, key: IniKey, default: f32) -> Result<f32, IniError> {
    Ok(ini.optional_positive(key)?.unwrap_or_else(|| {
        tracing::info!(
            "{} is not set in any game INI; the original's built-in default {default} applies",
            key.name
        );
        default
    }))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The `[Controls]` mouse settings of the original's INIs, as the installer copies them.
    pub(crate) const ORIGINAL_CONTROLS_INI: &str = "[Controls]\nfMouseHeadingXScale=.021\nfMouseHeadingYScale=.021\nfMouseHeadingSensitivity=0.0300\n";

    pub(crate) fn original_settings() -> MouseLookSettings {
        MouseLookSettings::from_ini(&GameIni::from_texts([ORIGINAL_CONTROLS_INI])).unwrap()
    }

    /// The yaw of `counts` mouse counts at the original's settings, radians.
    pub(crate) fn yaw_of_counts(counts: f32) -> f32 {
        original_settings()
            .view_turn_of_counts(Vec2::new(counts, 0.0))
            .x
    }

    /// The pitch of `counts` mouse counts up at the original's settings, radians.
    pub(crate) fn pitch_of_counts(counts: f32) -> f32 {
        original_settings()
            .view_turn_of_counts(Vec2::new(0.0, counts))
            .y
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4 * b.abs().max(1.0)
    }

    #[test]
    fn the_original_settings_turn_the_view_as_far_per_count_as_measured_in_the_game() {
        let per_degree =
            Vec2::splat(1.0_f32.to_radians()) / original_settings().radians_per_count();
        assert!((per_degree.x - 8.83).abs() < 0.02, "{per_degree}");
        assert!((per_degree.y - 15.70).abs() < 0.06, "{per_degree}");
    }

    #[test]
    fn the_counts_follow_the_original_convention_right_and_down_positive() {
        let settings = original_settings();
        let counts = settings.counts(Vec2::new(yaw_of_counts(3.0), -pitch_of_counts(4.0)));
        assert!(close(counts.x, 3.0) && close(counts.y, 4.0), "{counts}");
        let counts = settings.counts(Vec2::new(-yaw_of_counts(3.0), pitch_of_counts(4.0)));
        assert!(close(counts.x, -3.0) && close(counts.y, -4.0), "{counts}");
    }

    #[test]
    fn the_input_is_the_counts_over_the_normaliser_right_and_up_positive() {
        let settings = original_settings();
        for (turn, expected) in [
            (Vec2::new(yaw_of_counts(1.0), 0.0), Vec2::new(0.05, 0.0)),
            (Vec2::new(-yaw_of_counts(7.0), 0.0), Vec2::new(-0.35, 0.0)),
            (Vec2::new(0.0, pitch_of_counts(9.0)), Vec2::new(0.0, 0.45)),
            (
                Vec2::new(0.0, -pitch_of_counts(19.0)),
                Vec2::new(0.0, -0.95),
            ),
        ] {
            let input = settings.frame_input(turn);
            assert!(
                close(input.x, expected.x) && close(input.y, expected.y),
                "{turn}: {input}, expected {expected}"
            );
        }
    }

    #[test]
    fn beyond_the_normaliser_the_input_holds_at_one() {
        let settings = original_settings();
        for counts in [20.0, 21.0, 300.0] {
            let input =
                settings.frame_input(Vec2::new(yaw_of_counts(counts), pitch_of_counts(counts)));
            assert!(
                close(input.x, 1.0) && close(input.y, 1.0),
                "{counts}: {input}"
            );
            let input =
                settings.frame_input(Vec2::new(-yaw_of_counts(counts), -pitch_of_counts(counts)));
            assert!(
                close(input.x, -1.0) && close(input.y, -1.0),
                "{counts}: {input}"
            );
        }
        let below = settings.frame_input(Vec2::new(yaw_of_counts(19.5), 0.0));
        assert!(close(below.x, 0.975), "{below}");
    }

    #[test]
    fn a_higher_sensitivity_needs_fewer_counts_for_the_same_turn() {
        let doubled = MouseLookSettings::from_ini(&GameIni::from_texts([
            ORIGINAL_CONTROLS_INI,
            "[Controls]\nfMouseHeadingSensitivity=0.06\n",
        ]))
        .unwrap();
        let input = doubled.frame_input(Vec2::new(yaw_of_counts(10.0), pitch_of_counts(10.0)));
        assert!(close(input.x, 0.25) && close(input.y, 0.25), "{input}");
    }

    #[test]
    fn the_built_in_ratio_and_normaliser_apply_unless_an_ini_sets_them() {
        assert_eq!(
            original_settings().pitch_speed_ratio,
            DEFAULT_PITCH_SPEED_RATIO
        );
        assert_eq!(
            original_settings().heading_normalize_max,
            DEFAULT_HEADING_NORMALIZE_MAX
        );
        let set = MouseLookSettings::from_ini(&GameIni::from_texts([
            ORIGINAL_CONTROLS_INI,
            "[Controls]\nfPitchSpeedRatio=0.28\nfMouseHeadingNormalizeMax=10\n",
        ]))
        .unwrap();
        let input = set.frame_input(Vec2::new(yaw_of_counts(5.0), pitch_of_counts(5.0)));
        assert!(close(input.x, 0.5), "the normaliser halves: {input}");
        assert!(
            close(input.y, 1.0),
            "half the ratio doubles the pitch counts: {input}"
        );
    }

    #[test]
    fn missing_or_invalid_settings_are_errors() {
        let without_sensitivity =
            "[Controls]\nfMouseHeadingXScale=.021\nfMouseHeadingYScale=.021\n";
        assert!(matches!(
            MouseLookSettings::from_ini(&GameIni::from_texts([without_sensitivity])),
            Err(IniError::MissingKey { .. })
        ));
        for invalid in ["fMouseHeadingXScale=0", "fMouseHeadingNormalizeMax=-20"] {
            let ini =
                GameIni::from_texts([ORIGINAL_CONTROLS_INI, &format!("[Controls]\n{invalid}\n")]);
            assert!(MouseLookSettings::from_ini(&ini).is_err(), "{invalid}");
        }
    }
}
