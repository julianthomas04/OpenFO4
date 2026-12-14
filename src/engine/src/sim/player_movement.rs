//! The player's ground speeds: the movement type (MOVT) records, converted from Beth u/s to engine
//! u/s. The movement type is the one the player's behavior graph tags through its
//! `BSiStateTaggingGenerator`s (e.g. `PlayerPistol` with the 10mm drawn, `NPCSneaking` while
//! sneaking with a gun); without a tag the player moves with `Player_Default_MT` standing and
//! `NPC_Sneaking` sneaking.

use std::collections::HashMap;
use std::sync::Arc;

use glam::Vec2;

use crate::assets::db::DbClient;
use crate::assets::db::movement_types::{DirectionalSpeeds as RecordSpeeds, MovementType};
use crate::bethesda_space::UNITS_TO_ENGINE;
use crate::utils::warn_once;

/// The record of a standing player without a tag.
const STANDING_MOVEMENT_TYPE: &str = "Player_Default_MT";
/// The record of a sneaking player without a tag.
const SNEAKING_MOVEMENT_TYPE: &str = "NPC_Sneaking";

/// The game setting that holds how high the player's jump rises, in Bethesda units.
const JUMP_HEIGHT_SETTING: &str = "fJumpHeightMin";
/// `fJumpHeightMin` as the game ships it, in Bethesda units. Applies when the database lacks the
/// setting.
const DEFAULT_JUMP_HEIGHT_BETH: f32 = 90.0;

/// One gait's top speeds by direction of travel, engine u/s.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DirectionalSpeeds {
    pub forward: f32,
    pub back: f32,
    pub left: f32,
    pub right: f32,
}

impl DirectionalSpeeds {
    fn from_record(record: &RecordSpeeds) -> Self {
        Self {
            forward: record.forward * UNITS_TO_ENGINE,
            back: record.back * UNITS_TO_ENGINE,
            left: record.left * UNITS_TO_ENGINE,
            right: record.right * UNITS_TO_ENGINE,
        }
    }

    pub fn uniform(speed: f32) -> Self {
        Self {
            forward: speed,
            back: speed,
            left: speed,
            right: speed,
        }
    }

    /// The velocity in the player's frame (x right, y forward) for the unit input direction
    /// `dir`: each axis moves at the speed of its own direction. How the original mixes the
    /// directions on a diagonal is not known; with four equal speeds this is that speed along
    /// `dir`.
    fn velocity(&self, dir: Vec2) -> Vec2 {
        let sideways = if dir.x >= 0.0 { self.right } else { self.left };
        let lengthways = if dir.y >= 0.0 {
            self.forward
        } else {
            self.back
        };
        Vec2::new(dir.x * sideways, dir.y * lengthways)
    }
}

/// The gaits of one movement type.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MovementSpeeds {
    pub walk: DirectionalSpeeds,
    pub run: DirectionalSpeeds,
    /// The record holds a sprint speed only forward; it applies to the whole input direction.
    pub sprint: f32,
}

impl MovementSpeeds {
    fn from_record(record: &MovementType) -> Self {
        Self {
            walk: DirectionalSpeeds::from_record(&record.walk),
            run: DirectionalSpeeds::from_record(&record.run),
            sprint: record.forward_sprint * UNITS_TO_ENGINE,
        }
    }
}

/// Ground speeds. FO4's default gait is Run; Walk is only forced by carrying a heavy body
/// (`carry::forces_walk`). These are *top* speeds: FO4 ramps up to them, which is not modelled.
///
/// `Default` mirrors the `Player_Default_MT` and `NPC_Sneaking` records and knows no tagged
/// movement types, so unit tests and a missing or old DB still get sane movement.
#[derive(Clone, Debug)]
pub struct PlayerMovement {
    /// Without a tag, standing: `Player_Default_MT`.
    pub standing: MovementSpeeds,
    /// Without a tag, sneaking: `NPC_Sneaking`. The player has no sneak record of its own
    /// (`Player_SneakMelee_MT` is the sneaking melee stance).
    pub sneaking: MovementSpeeds,
    /// Movement types by record name (MOVT `MNAM`), the names the graph's tags select.
    pub by_name: HashMap<Arc<str>, MovementSpeeds>,
    /// How high a jump from level ground carries the soles, engine units: `fJumpHeightMin`.
    pub jump_height: f32,
}

impl Default for PlayerMovement {
    fn default() -> Self {
        Self {
            standing: MovementSpeeds {
                walk: DirectionalSpeeds::uniform(9.255),
                run: DirectionalSpeeds::uniform(37.298),
                sprint: 50.0,
            },
            sneaking: MovementSpeeds {
                walk: DirectionalSpeeds::uniform(9.0),
                run: DirectionalSpeeds::uniform(20.5),
                sprint: 38.85,
            },
            by_name: HashMap::new(),
            jump_height: DEFAULT_JUMP_HEIGHT_BETH * UNITS_TO_ENGINE,
        }
    }
}

/// What the player asks of its legs in one step.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Stride<'a> {
    /// The movement type the graph tags; `None` without a tag.
    pub tagged: Option<&'a str>,
    pub sprint: bool,
    pub crouching: bool,
    pub forced_walk: bool,
}

impl PlayerMovement {
    /// Every record by its name, and the posture defaults by editor id. A missing default record
    /// keeps its baked-in speeds without touching the other's.
    pub fn from_records(records: &[MovementType]) -> Self {
        let baked_in = Self::default();
        let by_editor_id = |editor_id: &str| {
            let record = records.iter().find(|record| record.editor_id == editor_id);
            if record.is_none() {
                tracing::warn!("movement record {editor_id} not loaded; its baked-in speeds stay");
            }
            record.map(MovementSpeeds::from_record)
        };
        Self {
            standing: by_editor_id(STANDING_MOVEMENT_TYPE).unwrap_or(baked_in.standing),
            sneaking: by_editor_id(SNEAKING_MOVEMENT_TYPE).unwrap_or(baked_in.sneaking),
            by_name: records
                .iter()
                .map(|record| {
                    (
                        Arc::from(record.name.as_str()),
                        MovementSpeeds::from_record(record),
                    )
                })
                .collect(),
            jump_height: baked_in.jump_height,
        }
    }

    /// The jump height `fJumpHeightMin` gives in the database. A database without the setting, or
    /// one that gives no positive height, leaves the baked-in height, with a note in the log.
    #[must_use]
    pub fn with_jump_height_from(self, db: &DbClient) -> Self {
        let jump_height_beth = match db.get_game_setting_number(JUMP_HEIGHT_SETTING) {
            Ok(Some(height)) if height.is_finite() && height > 0.0 => height,
            Ok(Some(height)) => {
                tracing::warn!(
                    "{JUMP_HEIGHT_SETTING} is {height}, not a positive height; the baked-in {DEFAULT_JUMP_HEIGHT_BETH} applies"
                );
                DEFAULT_JUMP_HEIGHT_BETH
            }
            Ok(None) => {
                tracing::info!(
                    "{JUMP_HEIGHT_SETTING} is not in the database; the baked-in {DEFAULT_JUMP_HEIGHT_BETH} applies"
                );
                DEFAULT_JUMP_HEIGHT_BETH
            }
            Err(error) => {
                tracing::warn!(
                    "{JUMP_HEIGHT_SETTING} not read ({error:#}); the baked-in {DEFAULT_JUMP_HEIGHT_BETH} applies"
                );
                DEFAULT_JUMP_HEIGHT_BETH
            }
        };
        Self {
            jump_height: jump_height_beth * UNITS_TO_ENGINE,
            ..self
        }
    }

    /// The movement type of `stride`: the tagged one, else the posture's default.
    fn speeds(&self, stride: &Stride<'_>) -> &MovementSpeeds {
        let fallback = if stride.crouching {
            &self.sneaking
        } else {
            &self.standing
        };
        let Some(name) = stride.tagged else {
            return fallback;
        };
        self.by_name.get(name).unwrap_or_else(|| {
            warn_once(&format!("player-movement-type:{name}"), || {
                format!(
                    "player movement: the graph tags movement type '{name}', which no record names; moving with the {} default",
                    if stride.crouching { "sneaking" } else { "standing" }
                )
            });
            fallback
        })
    }

    /// Top ground velocity in the player's frame (x right, y forward) for the unit input direction
    /// `dir`: walking while forced to, else sprinting when asked and not crouched, else running.
    pub(crate) fn ground_velocity(&self, stride: &Stride<'_>, dir: Vec2) -> Vec2 {
        let speeds = self.speeds(stride);
        if stride.forced_walk {
            speeds.walk.velocity(dir)
        } else if stride.sprint && !stride.crouching {
            dir * speeds.sprint
        } else {
            speeds.run.velocity(dir)
        }
    }

    /// The speed of `stride` straight ahead.
    pub(crate) fn forward_speed(&self, stride: &Stride<'_>) -> f32 {
        self.ground_velocity(stride, Vec2::Y).y
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::test_support::{database_with, installed_database};

    fn speeds(forward: f32, back: f32, sides: f32) -> DirectionalSpeeds {
        DirectionalSpeeds {
            forward,
            back,
            left: sides,
            right: sides + 1.0,
        }
    }

    /// Standing, sneaking and one tagged type, each with distinct speeds per gait and direction.
    fn movement() -> PlayerMovement {
        PlayerMovement {
            standing: MovementSpeeds {
                walk: speeds(11.0, 10.0, 12.0),
                run: speeds(31.0, 30.0, 32.0),
                sprint: 53.0,
            },
            sneaking: MovementSpeeds {
                walk: speeds(7.0, 6.0, 8.0),
                run: speeds(17.0, 16.0, 18.0),
                sprint: 40.0,
            },
            by_name: HashMap::from([(
                Arc::from("Pistol"),
                MovementSpeeds {
                    walk: speeds(10.1, 10.1, 10.1),
                    run: speeds(36.0, 27.0, 36.0),
                    sprint: 50.0,
                },
            )]),
            ..PlayerMovement::default()
        }
    }

    fn stride(
        tagged: Option<&str>,
        sprint: bool,
        crouching: bool,
        forced_walk: bool,
    ) -> Stride<'_> {
        Stride {
            tagged,
            sprint,
            crouching,
            forced_walk,
        }
    }

    #[test]
    fn every_gait_takes_the_forward_speed_of_its_movement_state_and_posture() {
        let movement = movement();
        let cases = [
            (false, false, false, 31.0),
            (true, false, false, 53.0),
            (false, false, true, 11.0),
            (false, true, false, 17.0),
            (true, true, false, 17.0),
            (false, true, true, 7.0),
            (true, true, true, 7.0),
        ];
        for (sprint, crouching, forced_walk, expected) in cases {
            assert_eq!(
                movement.forward_speed(&stride(None, sprint, crouching, forced_walk)),
                expected,
                "sprint {sprint}, crouching {crouching}, forced walk {forced_walk}"
            );
        }
    }

    #[test]
    fn each_direction_moves_at_the_speed_the_record_gives_it() {
        let movement = movement();
        let run = stride(None, false, false, false);
        let cases = [
            (Vec2::Y, Vec2::new(0.0, 31.0)),
            (-Vec2::Y, Vec2::new(0.0, -30.0)),
            (-Vec2::X, Vec2::new(-32.0, 0.0)),
            (Vec2::X, Vec2::new(33.0, 0.0)),
        ];
        for (dir, expected) in cases {
            assert_eq!(movement.ground_velocity(&run, dir), expected, "{dir}");
        }
    }

    #[test]
    fn a_diagonal_moves_each_axis_at_the_speed_of_its_direction() {
        let movement = movement();
        let back_left = Vec2::new(-1.0, -1.0).normalize();
        let velocity = movement.ground_velocity(&stride(None, false, false, false), back_left);
        assert!((velocity - back_left * Vec2::new(32.0, 30.0)).length() < 1e-5);
    }

    #[test]
    fn a_sprint_runs_the_records_sprint_speed_in_the_input_direction() {
        let movement = movement();
        let back = movement.ground_velocity(&stride(None, true, false, false), -Vec2::Y);
        assert_eq!(back, Vec2::new(0.0, -53.0));
    }

    #[test]
    fn a_tagged_movement_type_replaces_the_posture_default_in_both_postures() {
        let movement = movement();
        for crouching in [false, true] {
            let tagged = stride(Some("Pistol"), false, crouching, false);
            assert_eq!(
                movement.ground_velocity(&tagged, -Vec2::Y),
                Vec2::new(0.0, -27.0)
            );
            assert_eq!(
                movement.ground_velocity(&tagged, Vec2::X),
                Vec2::new(37.0, 0.0)
            );
        }
    }

    #[test]
    fn a_tag_no_record_names_falls_back_to_the_posture_default() {
        let movement = movement();
        for (crouching, expected) in [(false, 31.0), (true, 17.0)] {
            let unknown = stride(Some("Unknown"), false, crouching, false);
            assert_eq!(
                movement.forward_speed(&unknown),
                expected,
                "crouching {crouching}"
            );
        }
    }

    fn record(editor_id: &str, name: &str, run_forward: f32) -> MovementType {
        let speeds = |forward: f32, back: f32, sides: f32| RecordSpeeds {
            forward,
            back,
            left: sides,
            right: sides + 1.0,
        };
        MovementType {
            editor_id: editor_id.to_owned(),
            name: name.to_owned(),
            walk: speeds(100.0, 90.0, 95.0),
            run: speeds(run_forward, 200.0, 240.0),
            forward_sprint: 500.0,
        }
    }

    fn engine(beth_speed: f32) -> f32 {
        beth_speed * UNITS_TO_ENGINE
    }

    fn jump_height_given_by(statements: &str) -> f32 {
        PlayerMovement::default()
            .with_jump_height_from(&database_with(statements))
            .jump_height
    }

    #[test]
    fn every_record_is_a_movement_type_by_its_name_with_every_speed_in_engine_units() {
        let movement = PlayerMovement::from_records(&[record("Pistol_MT", "Pistol", 300.0)]);
        let pistol = movement.by_name["Pistol"];
        let expected = |forward, back, left| DirectionalSpeeds {
            forward: engine(forward),
            back: engine(back),
            left: engine(left),
            right: engine(left + 1.0),
        };
        assert_eq!(pistol.walk, expected(100.0, 90.0, 95.0));
        assert_eq!(pistol.run, expected(300.0, 200.0, 240.0));
        assert_eq!(pistol.sprint, engine(500.0));
    }

    #[test]
    fn the_posture_defaults_are_the_records_of_their_editor_ids() {
        let movement = PlayerMovement::from_records(&[
            record(STANDING_MOVEMENT_TYPE, "PlayerDefault", 300.0),
            record(SNEAKING_MOVEMENT_TYPE, "NPCSneaking", 170.0),
        ]);
        assert_eq!(movement.standing.run.forward, engine(300.0));
        assert_eq!(movement.sneaking.run.forward, engine(170.0));
    }

    #[test]
    fn a_missing_default_record_keeps_its_baked_in_speeds_and_not_the_others() {
        let baked_in = PlayerMovement::default();
        let standing_only =
            PlayerMovement::from_records(&[record(STANDING_MOVEMENT_TYPE, "PlayerDefault", 300.0)]);
        assert_eq!(standing_only.standing.run.forward, engine(300.0));
        assert_eq!(standing_only.sneaking, baked_in.sneaking);
        let sneaking_only =
            PlayerMovement::from_records(&[record(SNEAKING_MOVEMENT_TYPE, "NPCSneaking", 170.0)]);
        assert_eq!(sneaking_only.standing, baked_in.standing);
        assert_eq!(sneaking_only.sneaking.run.forward, engine(170.0));
    }

    #[test]
    fn the_jump_height_is_the_game_setting_in_engine_units() {
        let height = jump_height_given_by(
            "INSERT INTO game_settings (form_key, editor_id, value_type, value_float)
             VALUES ('1:T.esm', 'fJumpHeightMin', 'float', 60.0);",
        );
        assert_eq!(height, engine(60.0));
    }

    #[test]
    fn without_the_setting_the_jump_height_is_the_one_the_game_ships() {
        assert_eq!(jump_height_given_by(""), engine(90.0));
        assert_eq!(PlayerMovement::default().jump_height, engine(90.0));
    }

    #[test]
    fn a_setting_that_is_no_positive_height_leaves_the_jump_height_the_game_ships() {
        for (kind, column, value) in [
            ("float", "value_float", "0.0"),
            ("float", "value_float", "-90.0"),
            ("string", "value_string", "'tall'"),
        ] {
            let height = jump_height_given_by(&format!(
                "INSERT INTO game_settings (form_key, editor_id, value_type, {column})
                 VALUES ('1:T.esm', 'fJumpHeightMin', '{kind}', {value});"
            ));
            assert_eq!(height, engine(90.0), "{value}");
        }
    }

    #[test]
    fn reading_the_records_keeps_the_jump_height_the_game_ships() {
        let movement = PlayerMovement::from_records(&[record("Pistol_MT", "Pistol", 300.0)]);
        assert_eq!(movement.jump_height, engine(90.0));
    }

    #[test]
    #[ignore = "needs the converted database in the install"]
    fn the_install_holds_the_jump_height_the_game_ships() {
        let movement = PlayerMovement::default().with_jump_height_from(&installed_database());
        assert_eq!(movement.jump_height, engine(90.0));
    }
}
