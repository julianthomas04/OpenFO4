//! The startup database reads that need no GPU, run beside the GPU construction.

use std::collections::HashMap;
use std::sync::Arc;

use super::container_lock::LockPrompts;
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
};
use crate::assets::db::DbClient;
use crate::assets::db::movement_types::MovementType;
use crate::assets::db::quests::QuestCatalog;
use crate::assets::db::scripts::{QuestAttachment, ScriptFragment};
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
    pub lock_prompts: LockPrompts,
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
    /// The scripts the data attaches to quests and aliases; empty without the script tables.
    pub quest_attachments: Vec<QuestAttachment>,
    /// The fragment functions of quest stages; empty without the script tables.
    pub script_fragments: Vec<ScriptFragment>,
    pub globals: GlobalStore,
    pub ref_types: RefTypes,
    pub world_facts: WorldFacts,
}

impl StartupDbReads {
    /// Every read except the spawn locations and the door prompt, item prompt, lock prompt,
    /// refusal text, too-heavy text and walk-in settings degrades to an empty or default value on failure and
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
        let lock_prompts = LockPrompts::load(&db)?;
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
            lock_prompts,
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
            quest_attachments: Self::load_quest_attachments(&db),
            script_fragments: Self::load_script_fragments(&db),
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

    fn load_quest_attachments(db: &DbClient) -> Vec<QuestAttachment> {
        db.get_quest_attachments().unwrap_or_else(|error| {
            tracing::warn!("quest and alias scripts not read ({error:#}); none are attached");
            Vec::new()
        })
    }

    fn load_script_fragments(db: &DbClient) -> Vec<ScriptFragment> {
        db.get_script_fragments().unwrap_or_else(|error| {
            tracing::warn!("stage fragments not read ({error:#}); no stage runs a fragment");
            Vec::new()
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

    /// Player ground speeds come from the MOVT records (Beth u/s in the DB -> engine u/s via
    /// SCALE): every record by its name, for the movement types the player's graph tags, and
    /// `Player_Default_MT` and `NPC_Sneaking` for a player without a tag, and the jump height of
    /// `fJumpHeightMin`. Each record is read on its own: a record that is missing or unreadable,
    /// or a pre-movt-extraction DB, leaves what it would have set at the vanilla values baked into
    /// Default.
    fn load_player_movement(db_path: &str) -> PlayerMovement {
        let db = match DbClient::new(db_path) {
            Ok(db) => db,
            Err(e) => {
                tracing::warn!("player movement not loaded ({e}); using defaults");
                return PlayerMovement::default();
            }
        };
        let movement = match db.get_movement_types() {
            Ok(records) => PlayerMovement::from_records(&readable_records(records)),
            Err(e) => {
                tracing::warn!("player movement records not loaded ({e}); using defaults");
                PlayerMovement::default()
            }
        }
        .with_jump_height_from(&db);
        tracing::info!(
            "player movement: run {:.2} u/s standing, {:.2} u/s sneaking without a tag; {} movement types for tags; jump {:.2} u high",
            movement.standing.run.forward,
            movement.sneaking.run.forward,
            movement.by_name.len(),
            movement.jump_height
        );
        movement
    }
}

fn readable_records(records: Vec<anyhow::Result<MovementType>>) -> Vec<MovementType> {
    records
        .into_iter()
        .filter_map(|record| {
            record
                .inspect_err(|e| tracing::warn!("movement record not loaded ({e})"))
                .ok()
        })
        .collect()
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

    #[test]
    fn the_jump_height_of_the_database_reaches_the_player_movement() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("data.db");
        crate::assets::db::test_support::database_file_with(
            &path,
            "INSERT INTO game_settings (form_key, editor_id, value_type, value_float)
             VALUES ('1:T.esm', 'fJumpHeightMin', 'float', 60.0);",
        );
        let movement = StartupDbReads::load_player_movement(path.to_str().unwrap());
        assert_eq!(movement.jump_height, 6.0);
    }

    #[test]
    fn an_unreadable_record_is_left_out_and_the_others_stay() {
        let speeds = crate::assets::db::movement_types::DirectionalSpeeds {
            forward: 2.0,
            back: 1.0,
            left: 2.0,
            right: 2.0,
        };
        let readable = |editor_id: &str| MovementType {
            editor_id: editor_id.to_owned(),
            name: editor_id.to_owned(),
            walk: speeds,
            run: speeds,
            forward_sprint: 3.0,
        };
        let records = readable_records(vec![
            Ok(readable("A_MT")),
            Err(anyhow::anyhow!("broken")),
            Ok(readable("B_MT")),
        ]);
        assert_eq!(records, [readable("A_MT"), readable("B_MT")]);
    }

    #[test]
    #[ignore = "needs the converted database in the install"]
    fn the_install_gives_the_baked_in_defaults_and_the_weapon_and_sneak_types_by_direction() {
        let install = std::env::var("OPENFO4_INSTALL_DIR").expect("OPENFO4_INSTALL_DIR");
        let path = format!("{install}/assets/data/data.db");
        let db = DbClient::new(&path).expect("the install database");
        let movement = PlayerMovement::from_records(&readable_records(
            db.get_movement_types().expect("movement types"),
        ));
        let scaled = |beth_speed: f32| beth_speed * crate::bethesda_space::UNITS_TO_ENGINE;
        let defaults = PlayerMovement::default();
        let close = |a: f32, b: f32| (a - b).abs() < 0.01;
        for (posture, record, default) in [
            ("standing", movement.standing, defaults.standing),
            ("sneaking", movement.sneaking, defaults.sneaking),
        ] {
            for (gait, a, b) in [
                ("walk", record.walk, default.walk),
                ("run", record.run, default.run),
            ] {
                for (a, b) in [
                    (a.forward, b.forward),
                    (a.back, b.back),
                    (a.left, b.left),
                    (a.right, b.right),
                ] {
                    assert!(close(a, b), "{posture} {gait}: {a} vs {b}");
                }
            }
            assert!(
                close(record.sprint, default.sprint),
                "{posture} sprint: {} vs {}",
                record.sprint,
                default.sprint
            );
        }
        for name in ["PlayerPistol", "NPCGun"] {
            let run = movement.by_name[name].run;
            assert_eq!(
                [run.forward, run.back, run.left, run.right],
                [
                    scaled(359.54),
                    scaled(270.0),
                    scaled(359.54),
                    scaled(359.54)
                ],
                "{name}"
            );
        }
        assert_eq!(
            movement.by_name["NPCSneaking"].run,
            crate::sim::DirectionalSpeeds::uniform(scaled(205.0))
        );
    }
}
