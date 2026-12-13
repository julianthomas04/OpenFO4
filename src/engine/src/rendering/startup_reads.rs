//! The startup database reads that need no GPU, run beside the GPU construction.

use std::collections::HashMap;
use std::sync::Arc;

use super::door_prompt::DoorPrompts;
use super::hud;
use super::item_feedback::load_too_heavy_text;
use super::item_prompt::{ItemPrompts, PlayerOwners};
use super::quest_feedback::QuestTexts;
use super::refusal_texts;
use super::{
    InteriorLightingCatalog, InteriorOption, MaterialBuoyancy, PlayerMovement, ResolvedTarget,
    State, WorldspaceOption, material_buoyancy_table,
    walk_in::{EntranceDistances, WalkInTriggers},
    world_streamer,
};
use crate::assets::db::DbClient;
use crate::assets::db::movement_types::MovementType;
use crate::assets::db::quests::QuestCatalog;
use crate::assets::db::story_manager::StoryManagerTree;
use crate::assets::db::teleports::TeleportRecord;
use crate::game_flow::{SpawnLocation, StartMode, spawn_locations::resolve_spawn_locations};
use crate::sim::{GlobalStore, RefTypes, WorldFacts};
use crate::startup::StartupError;

pub(super) struct StartupDbReads {
    pub spawn_locations: Vec<SpawnLocation>,
    pub worldspaces: Vec<WorldspaceOption>,
    pub interior_lighting: Option<InteriorLightingCatalog>,
    pub interiors: Vec<InteriorOption>,
    pub teleports: HashMap<String, ResolvedTarget>,
    pub door_prompts: DoorPrompts,
    pub item_prompts: ItemPrompts,
    pub player_owners: PlayerOwners,
    pub refusal_texts: HashMap<&'static str, Arc<str>>,
    pub too_heavy_text: Arc<str>,
    pub quest_texts: QuestTexts,
    pub walk_in: WalkInTriggers,
    pub compass_location_range_units: f32,
    pub compass_icon_fade_start_units: f32,
    pub compass_marker_laws: hud::CompassMarkerLaws,
    pub player_movement: PlayerMovement,
    pub buoyancy_table: Option<MaterialBuoyancy>,
    /// `None` for a database without the quest tables or one that failed to load.
    pub quest_catalog: Option<QuestCatalog>,
    /// `None` for a database without the Story Manager tables or one that failed to load.
    pub story_manager: Option<StoryManagerTree>,
    pub globals: GlobalStore,
    pub ref_types: RefTypes,
    pub world_facts: WorldFacts,
}

impl StartupDbReads {
    /// Every read except the spawn locations and the door prompt, item prompt, refusal text,
    /// too-heavy text and walk-in settings degrades to an empty or default value on failure and
    /// reports it; the engine still runs.
    pub(super) fn load(db_path: &str, start_mode: StartMode) -> Result<Self, StartupError> {
        let spawn_locations = match start_mode {
            StartMode::Menu => {
                resolve_spawn_locations(&DbClient::new(db_path).map_err(StartupError::Database)?)?
            }
            StartMode::Direct => Vec::new(),
        };
        let db = DbClient::new(db_path).map_err(StartupError::Database)?;
        let teleport_rows = Self::load_teleport_rows(&db);
        let door_prompts = DoorPrompts::load(&db, &teleport_rows)?;
        let item_prompts = ItemPrompts::load(&db)?;
        let player_owners = PlayerOwners::load(&db).map_err(StartupError::PlayerOwners)?;
        let refusal_texts = refusal_texts::load(&db)?;
        let too_heavy_text = load_too_heavy_text(&db)?;
        let quest_catalog = Self::load_quest_catalog(&db);
        let story_manager = Self::load_story_manager(&db);
        let world_facts = Self::load_world_facts(&db, quest_catalog.as_ref());
        let entrance_distances =
            EntranceDistances::load(&db).map_err(StartupError::WalkInSettings)?;
        let compass_location_range_units =
            hud::load_location_range(&db).map_err(StartupError::CompassSettings)?;
        let compass_icon_fade_start_units =
            hud::load_icon_fade_start(&db).map_err(StartupError::CompassSettings)?;
        let compass_marker_laws =
            hud::load_marker_laws(&db).map_err(StartupError::CompassSettings)?;
        Ok(Self {
            spawn_locations,
            worldspaces: Self::load_worldspaces(db_path),
            interior_lighting: InteriorLightingCatalog::load_or_report(db_path),
            interiors: State::build_interiors(db_path),
            teleports: State::build_teleports(&db, &teleport_rows),
            door_prompts,
            item_prompts,
            player_owners,
            refusal_texts,
            too_heavy_text,
            quest_texts: QuestTexts::load(&db),
            walk_in: State::build_walk_in(&db, entrance_distances),
            compass_location_range_units,
            compass_icon_fade_start_units,
            compass_marker_laws,
            player_movement: Self::load_player_movement(db_path),
            buoyancy_table: material_buoyancy_table(db_path),
            quest_catalog,
            story_manager,
            globals: Self::load_globals(&db),
            ref_types: Self::load_ref_types(&db),
            world_facts,
        })
    }

    /// A database without the quest tables is reported by the schema check; a failed load here.
    fn load_quest_catalog(db: &DbClient) -> Option<QuestCatalog> {
        db.get_quest_catalog().unwrap_or_else(|error| {
            tracing::warn!("quest catalog not loaded ({error:#}); no quest can start");
            None
        })
    }

    fn load_story_manager(db: &DbClient) -> Option<StoryManagerTree> {
        db.get_story_manager_tree().unwrap_or_else(|error| {
            tracing::warn!("Story Manager not loaded ({error:#}); no story event starts a quest");
            None
        })
    }

    fn load_globals(db: &DbClient) -> GlobalStore {
        db.get_globals().map_or_else(
            |error| {
                tracing::warn!("globals not loaded ({error:#}); every global is unknown");
                GlobalStore::default()
            },
            GlobalStore::new,
        )
    }

    /// The references, locations and NPCs quest fills and conditions read; empty without a quest
    /// catalog.
    fn load_world_facts(db: &DbClient, catalog: Option<&QuestCatalog>) -> WorldFacts {
        let Some(catalog) = catalog else {
            return WorldFacts::default();
        };
        match db.get_quest_world() {
            Ok(Some(rows)) => WorldFacts::build(&rows, catalog),
            Ok(None) => WorldFacts::default(),
            Err(error) => {
                tracing::warn!(
                    "quest world facts not loaded ({error:#}); alias fills find no reference and conditions on references stay unanswered"
                );
                WorldFacts::default()
            }
        }
    }

    /// Placed actors, so references the quest fills find are typed as actors.
    fn load_ref_types(db: &DbClient) -> RefTypes {
        db.get_placed_actors().map_or_else(
            |error| {
                tracing::warn!(
                    "placed actors not read ({error:#}); quest fills type only the player as an actor"
                );
                RefTypes::default()
            },
            |actors| RefTypes::from_placed_actors(&actors),
        )
    }

    /// The load door rows both the teleport map and the door prompts are built from. A failed read
    /// is reported once and leaves no load doors.
    fn load_teleport_rows(db: &DbClient) -> Vec<TeleportRecord> {
        db.get_placed_teleports().unwrap_or_else(|error| {
            tracing::warn!("load doors not read ({error:#}); no load door can be used");
            Vec::new()
        })
    }

    /// Debug worldspace dropdown. Open and query failures are reported distinctly; either yields
    /// an empty dropdown and the engine still runs against `WORLDSPACE`.
    fn load_worldspaces(db_path: &str) -> Vec<WorldspaceOption> {
        match DbClient::new(db_path) {
            Ok(db) => match db.get_worldspaces() {
                Ok(rows) => rows
                    .into_iter()
                    .filter_map(|w| WorldspaceOption::from_worldspace(w, &db))
                    .collect(),
                Err(e) => {
                    tracing::warn!("worldspace dropdown query failed: {e}");
                    Vec::new()
                }
            },
            Err(e) => {
                tracing::warn!("worldspace dropdown DB open failed: {e}");
                Vec::new()
            }
        }
    }

    /// Player ground speeds come from the `Player_Default_MT` MOVT record and, for the sneak gaits,
    /// the `NPC_Sneaking` record (Beth u/s in the DB -> engine u/s via SCALE). Each record is read
    /// on its own: a missing row or pre-movt-extraction DB leaves the speeds it would have set at
    /// the vanilla values baked into Default.
    fn load_player_movement(db_path: &str) -> PlayerMovement {
        let movement = match DbClient::new(db_path) {
            Ok(db) => player_movement_from(
                read_movement_record(&db, PLAYER_MOVEMENT_TYPE).as_ref(),
                read_movement_record(&db, SNEAKING_MOVEMENT_TYPE).as_ref(),
            ),
            Err(e) => {
                tracing::warn!("player movement records not loaded ({e}); using defaults");
                PlayerMovement::default()
            }
        };
        tracing::info!(
            "player movement: walk {:.2} u/s, run {:.2} u/s, sprint {:.2} u/s, sneak walk {:.2} u/s, sneak run {:.2} u/s",
            movement.walk_speed,
            movement.run_speed,
            movement.sprint_speed,
            movement.sneak_walk_speed,
            movement.sneak_run_speed
        );
        movement
    }
}

const PLAYER_MOVEMENT_TYPE: &str = "Player_Default_MT";
const SNEAKING_MOVEMENT_TYPE: &str = "NPC_Sneaking";

fn read_movement_record(db: &DbClient, editor_id: &str) -> Option<MovementType> {
    db.get_movement_type(editor_id)
        .inspect_err(|e| tracing::warn!("movement record {editor_id} not loaded ({e})"))
        .ok()
}

/// The player's gaits: standing posture from `default`, sneaking posture from `sneaking`. A
/// record that is missing leaves its gaits at the baked-in defaults without touching the other's.
fn player_movement_from(
    default: Option<&MovementType>,
    sneaking: Option<&MovementType>,
) -> PlayerMovement {
    let engine_speed = |beth_speed: f32| beth_speed * world_streamer::SCALE;
    let baked_in = PlayerMovement::default();
    let standing = default.map_or(
        (
            baked_in.walk_speed,
            baked_in.run_speed,
            baked_in.sprint_speed,
        ),
        |record| {
            (
                engine_speed(record.forward_walk),
                engine_speed(record.forward_run),
                engine_speed(record.forward_sprint),
            )
        },
    );
    let sneak = sneaking.map_or(
        (baked_in.sneak_walk_speed, baked_in.sneak_run_speed),
        |record| {
            (
                engine_speed(record.forward_walk),
                engine_speed(record.forward_run),
            )
        },
    );
    PlayerMovement {
        walk_speed: standing.0,
        run_speed: standing.1,
        sprint_speed: standing.2,
        sneak_walk_speed: sneak.0,
        sneak_run_speed: sneak.1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unopenable_database_stops_startup_in_every_start_mode() {
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("missing.db");
        for mode in [StartMode::Menu, StartMode::Direct] {
            let result = StartupDbReads::load(missing.to_str().unwrap(), mode);
            assert!(
                matches!(result.err(), Some(StartupError::Database(_))),
                "{mode:?}"
            );
        }
    }

    fn record(walk: f32, run: f32, sprint: f32) -> MovementType {
        MovementType {
            forward_walk: walk,
            forward_run: run,
            forward_sprint: sprint,
        }
    }

    fn scaled(beth_speed: f32) -> f32 {
        beth_speed * world_streamer::SCALE
    }

    #[test]
    fn both_movement_records_set_the_standing_and_the_sneaking_gaits() {
        let movement = player_movement_from(
            Some(&record(100.0, 300.0, 500.0)),
            Some(&record(70.0, 170.0, 0.0)),
        );
        assert_eq!(movement.walk_speed, scaled(100.0));
        assert_eq!(movement.run_speed, scaled(300.0));
        assert_eq!(movement.sprint_speed, scaled(500.0));
        assert_eq!(movement.sneak_walk_speed, scaled(70.0));
        assert_eq!(movement.sneak_run_speed, scaled(170.0));
    }

    #[test]
    fn a_missing_sneaking_record_keeps_the_standing_speeds_of_the_other_record() {
        let movement = player_movement_from(Some(&record(100.0, 300.0, 500.0)), None);
        let baked_in = PlayerMovement::default();
        assert_eq!(movement.run_speed, scaled(300.0));
        assert_eq!(movement.sneak_walk_speed, baked_in.sneak_walk_speed);
        assert_eq!(movement.sneak_run_speed, baked_in.sneak_run_speed);
    }

    #[test]
    fn a_missing_standing_record_keeps_the_sneak_speeds_of_the_other_record() {
        let movement = player_movement_from(None, Some(&record(70.0, 170.0, 0.0)));
        let baked_in = PlayerMovement::default();
        assert_eq!(movement.sneak_run_speed, scaled(170.0));
        assert_eq!(movement.walk_speed, baked_in.walk_speed);
        assert_eq!(movement.run_speed, baked_in.run_speed);
        assert_eq!(movement.sprint_speed, baked_in.sprint_speed);
    }

    #[test]
    fn without_either_record_the_baked_in_speeds_stay() {
        let movement = player_movement_from(None, None);
        let baked_in = PlayerMovement::default();
        assert_eq!(movement.run_speed, baked_in.run_speed);
        assert_eq!(movement.sneak_run_speed, baked_in.sneak_run_speed);
    }

    #[test]
    #[ignore = "needs the converted database in the install"]
    fn the_default_gaits_are_the_movement_records_of_the_install_in_both_postures() {
        let install = std::env::var("OPENFO4_INSTALL_DIR").expect("OPENFO4_INSTALL_DIR");
        let path = format!("{install}/assets/data/data.db");
        let db = DbClient::new(&path).expect("the install database");
        let read = |id| db.get_movement_type(id).expect(id);
        let from_records = player_movement_from(
            Some(&read(PLAYER_MOVEMENT_TYPE)),
            Some(&read(SNEAKING_MOVEMENT_TYPE)),
        );
        let defaults = PlayerMovement::default();
        for (name, record, default) in [
            ("walk", from_records.walk_speed, defaults.walk_speed),
            ("run", from_records.run_speed, defaults.run_speed),
            ("sprint", from_records.sprint_speed, defaults.sprint_speed),
            (
                "sneak walk",
                from_records.sneak_walk_speed,
                defaults.sneak_walk_speed,
            ),
            (
                "sneak run",
                from_records.sneak_run_speed,
                defaults.sneak_run_speed,
            ),
        ] {
            assert!(
                (record - default).abs() < 0.01,
                "{name}: {record} vs {default}"
            );
        }
        assert!(from_records.sneak_walk_speed < from_records.sneak_run_speed);
        assert!(from_records.sneak_run_speed < from_records.run_speed);
        let power_armor = read("PowerArmor_Sneaking");
        assert_eq!(
            power_armor.forward_run,
            read(SNEAKING_MOVEMENT_TYPE).forward_run
        );
    }
}
