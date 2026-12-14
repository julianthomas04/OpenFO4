//! Each `SimWorld` wrapper reaches its operation and answers with the seam's types.

use std::collections::HashMap;

use crate::assets::db::globals::GlobalTable;
use crate::assets::db::quests::AliasFill;
use crate::sim::globals::GlobalStore;
use crate::sim::quests::errors::{
    AliasError, GlobalError, InstanceGlobalError, ObjectiveError, OwnerLookupError, QuestError,
    ResetError, ResetOutcome, ResolveError, StageError, StartError, StartOutcome,
};
use crate::sim::quests::events::{QuestEvent, QuestNotice};
use crate::sim::quests::facts::RefTypes;
use crate::sim::quests::keys::{AliasKind, LocationKey, RefKey, RefScriptType, ScriptObject};
use crate::sim::quests::test_support::*;
use crate::sim::quests::{QuestCommand, ScriptContext};
use crate::sim::{EyeHeights, PlayerMovement, SimCommand, SimWorld, WorldClock};

const UNKNOWN: &str = "FFFFFF:Test.esm";

fn sim() -> SimWorld {
    let mut sim = SimWorld::new(
        PlayerMovement::default(),
        EyeHeights::default(),
        WorldClock::fixture(),
    );
    let mut record = with_alias(
        with_alias(
            with_alias(
                with_objectives(
                    with_stage(
                        with_stage(quest(Q1, START_GAME_ENABLED), 5, STARTUP, vec![]),
                        10,
                        0,
                        vec![entry(0, 0, vec![])],
                    ),
                    &[1],
                ),
                1,
                AliasKind::Reference,
                0,
                AliasFill::Forced {
                    reference: R1.into(),
                },
            ),
            2,
            AliasKind::Location,
            0,
            AliasFill::None,
        ),
        3,
        AliasKind::Collection,
        0,
        AliasFill::None,
    );
    record.editor_id = Some("NativeQuest".into());
    record.text_globals = vec![COUNTER.into()];
    sim.install_globals(GlobalStore::new(GlobalTable {
        values: HashMap::from([(COUNTER.to_owned(), 1.0), (GAME_HOUR.to_owned(), 0.0)]),
        form_keys: HashMap::from([("GameHour".to_owned(), GAME_HOUR.to_owned())]),
        ..GlobalTable::default()
    }));
    sim.install_quests(catalog(vec![record]), RefTypes::new([RefKey::new(R1)]));
    sim
}

fn scripts() -> ScriptContext<'static> {
    ScriptContext::without_scripts()
}

#[test]
fn installing_queues_nothing_and_a_new_game_starts_the_start_game_quests() {
    let mut sim = sim();
    sim.set_quest_script_events(true);
    assert_eq!(sim.drain_quest_events(), []);
    assert_eq!(sim.quest_is_running(&qk(Q1)), Ok(false));

    assert_eq!(sim.begin_new_game(&scripts()), []);

    assert_eq!(sim.quest_is_running(&qk(Q1)), Ok(true));
    let records = sim.drain_quest_events();
    assert_eq!(records.first().map(|r| r.seq), Some(0));
    assert_eq!(sim.next_quest_event_seq(), records.len() as u64);
    assert_eq!(
        sim.drain_quest_notices(),
        [QuestNotice::Started { quest: qk(Q1) }]
    );
}

#[test]
fn the_start_stop_and_reset_wrappers_answer_with_their_outcomes_and_errors() {
    let mut sim = sim();

    assert_eq!(
        sim.quest_start(&qk(Q1), &scripts()),
        Ok(StartOutcome::Started)
    );
    assert_eq!(
        sim.quest_start(&qk(UNKNOWN), &scripts()),
        Err(StartError::UnknownQuest(qk(UNKNOWN)))
    );
    assert_eq!(
        sim.quest_reset(&qk(Q1), &scripts()),
        Ok(ResetOutcome::Restarted)
    );
    assert_eq!(
        sim.quest_reset(&qk(UNKNOWN), &scripts()),
        Err(ResetError::UnknownQuest(qk(UNKNOWN)))
    );
    assert_eq!(sim.quest_stop(&qk(Q1), &scripts()), Ok(()));
    assert_eq!(sim.quest_is_stopped(&qk(Q1)), Ok(true));
    assert_eq!(
        sim.quest_stop(&qk(UNKNOWN), &scripts()),
        Err(QuestError::UnknownQuest(qk(UNKNOWN)))
    );
}

#[test]
fn the_run_state_reads_answer_from_the_quest_and_name_an_unknown_quest() {
    let mut sim = sim();
    sim.quest_start(&qk(Q1), &scripts()).unwrap();
    sim.quest_set_active(&qk(Q1), true).unwrap();
    sim.quest_complete_quest(&qk(Q1), &scripts()).unwrap();

    assert_eq!(sim.quest_is_running(&qk(Q1)), Ok(true));
    assert_eq!(sim.quest_is_starting(&qk(Q1)), Ok(false));
    assert_eq!(sim.quest_is_stopping(&qk(Q1)), Ok(false));
    assert_eq!(sim.quest_is_stopped(&qk(Q1)), Ok(false));
    assert_eq!(sim.quest_is_active(&qk(Q1)), Ok(true));
    assert_eq!(sim.quest_is_completed(&qk(Q1)), Ok(true));
    assert_eq!(sim.quest_reset_speech_challenges(&qk(Q1)), Ok(()));
    let unknown = Err(QuestError::UnknownQuest(qk(UNKNOWN)));
    assert_eq!(sim.quest_is_running(&qk(UNKNOWN)), unknown);
    assert_eq!(sim.quest_is_starting(&qk(UNKNOWN)), unknown);
    assert_eq!(sim.quest_is_stopping(&qk(UNKNOWN)), unknown);
    assert_eq!(sim.quest_is_stopped(&qk(UNKNOWN)), unknown);
    assert_eq!(sim.quest_is_active(&qk(UNKNOWN)), unknown);
    assert_eq!(sim.quest_is_completed(&qk(UNKNOWN)), unknown);
    assert_eq!(
        sim.quest_set_active(&qk(UNKNOWN), true),
        Err(QuestError::UnknownQuest(qk(UNKNOWN)))
    );
    assert_eq!(
        sim.quest_complete_quest(&qk(UNKNOWN), &scripts()),
        Err(QuestError::UnknownQuest(qk(UNKNOWN)))
    );
    assert_eq!(
        sim.quest_reset_speech_challenges(&qk(UNKNOWN)),
        Err(QuestError::UnknownQuest(qk(UNKNOWN)))
    );
}

#[test]
fn the_stage_wrappers_set_and_read_stages() {
    let mut sim = sim();

    assert_eq!(
        sim.quest_set_current_stage_id(&qk(Q1), 10, &scripts()),
        Ok(())
    );

    assert_eq!(sim.quest_get_current_stage_id(&qk(Q1)), Ok(10));
    assert_eq!(sim.quest_is_stage_done(&qk(Q1), 5), Ok(true));
    assert_eq!(sim.quest_is_stage_done(&qk(Q1), -3), Ok(false));
    assert_eq!(
        sim.quest_set_current_stage_id(&qk(Q1), 70_000, &scripts()),
        Err(StageError::StageOutOfRange {
            quest: qk(Q1),
            stage: 70_000
        })
    );
    assert_eq!(
        sim.quest_get_current_stage_id(&qk(UNKNOWN)),
        Err(QuestError::UnknownQuest(qk(UNKNOWN)))
    );
    assert_eq!(
        sim.quest_is_stage_done(&qk(UNKNOWN), 5),
        Err(QuestError::UnknownQuest(qk(UNKNOWN)))
    );
}

#[test]
fn the_objective_wrappers_write_and_read_the_flags() {
    let mut sim = sim();

    sim.quest_set_objective_displayed(&qk(Q1), 1, true, false)
        .unwrap();
    assert_eq!(sim.quest_is_objective_displayed(&qk(Q1), 1), Ok(true));
    sim.quest_complete_all_objectives(&qk(Q1)).unwrap();
    assert_eq!(sim.quest_is_objective_completed(&qk(Q1), 1), Ok(true));
    sim.quest_set_objective_failed(&qk(Q1), 1, true).unwrap();
    assert_eq!(sim.quest_is_objective_failed(&qk(Q1), 1), Ok(true));
    sim.quest_set_objective_completed(&qk(Q1), 1, false)
        .unwrap();
    assert_eq!(sim.quest_is_objective_completed(&qk(Q1), 1), Ok(false));
    assert_eq!(sim.quest_fail_all_objectives(&qk(Q1)), Ok(()));
    assert_eq!(sim.quest_has_objective(&qk(Q1), 1), Ok(true));
    assert_eq!(
        sim.quest_set_objective_completed(&qk(Q1), 4, true),
        Err(ObjectiveError::UndefinedObjective {
            quest: qk(Q1),
            objective: 4
        })
    );
    assert_eq!(
        sim.quest_fail_all_objectives(&qk(UNKNOWN)),
        Err(ObjectiveError::UnknownQuest(qk(UNKNOWN)))
    );
    assert_eq!(
        sim.quest_is_objective_failed(&qk(UNKNOWN), 1),
        Err(QuestError::UnknownQuest(qk(UNKNOWN)))
    );
}

#[test]
fn the_alias_wrappers_reach_the_aliases_with_their_types() {
    let mut sim = sim();
    sim.quest_start(&qk(Q1), &scripts()).unwrap();
    let reference = ak(Q1, 1);
    let location = ak(Q1, 2);
    let collection = ak(Q1, 3);

    assert_eq!(
        sim.quest_get_alias(&qk(Q1), 3),
        Ok(ScriptObject::Alias {
            key: collection.clone(),
            kind: AliasKind::Collection
        })
    );
    assert_eq!(sim.alias_get_owning_quest(&reference), Ok(qk(Q1)));
    assert_eq!(sim.alias_start_object_profiling(&reference), Ok(()));
    assert_eq!(
        sim.alias_stop_object_profiling(&ak(Q1, 9)),
        Err(AliasError::UnknownAlias(ak(Q1, 9)))
    );
    assert_eq!(
        sim.ref_alias_get_reference(&reference),
        Ok(Some(actor_ref(R1)))
    );
    assert_eq!(
        sim.ref_script_type(&RefKey::new(R1)),
        Some(RefScriptType::Actor)
    );
    sim.ref_alias_force_ref_to(&reference, &object_ref(R2))
        .unwrap();
    assert_eq!(
        sim.ref_script_type(&RefKey::new(R2)),
        Some(RefScriptType::ObjectReference)
    );
    assert_eq!(
        sim.quest_aliases_holding(&RefKey::new(R2)),
        [(reference.clone(), AliasKind::Reference)]
    );
    sim.ref_alias_apply_to_ref(&reference, &RefKey::new(R3))
        .unwrap();
    sim.ref_alias_remove_from_ref(&reference, &RefKey::new(R3))
        .unwrap();
    sim.ref_alias_clear(&reference).unwrap();
    assert_eq!(sim.ref_alias_get_reference(&reference), Ok(None));

    sim.location_alias_force_location_to(&location, &LocationKey::new(L1))
        .unwrap();
    assert_eq!(
        sim.location_alias_get_location(&location),
        Ok(Some(LocationKey::new(L1)))
    );
    sim.location_alias_clear(&location).unwrap();
    assert_eq!(sim.location_alias_get_location(&location), Ok(None));

    sim.collection_add_ref(&collection, &object_ref(R3))
        .unwrap();
    assert_eq!(sim.collection_get_count(&collection), Ok(1));
    assert_eq!(sim.collection_get_at(&collection, 0), Ok(object_ref(R3)));
    assert_eq!(
        sim.collection_find(&collection, &RefKey::new(R3)),
        Ok(Some(0))
    );
    sim.collection_remove_ref(&collection, &RefKey::new(R3))
        .unwrap();
    sim.collection_add_ref(&collection, &object_ref(R2))
        .unwrap();
    sim.collection_remove_all(&collection).unwrap();
    assert_eq!(sim.collection_get_count(&collection), Ok(0));
    assert_eq!(
        sim.collection_get_count(&reference),
        Err(AliasError::WrongKind {
            alias: reference,
            expected: AliasKind::Collection,
            actual: AliasKind::Reference
        })
    );
}

#[test]
fn the_lookup_wrappers_resolve_objects_owners_and_editor_ids() {
    let sim = sim();

    assert_eq!(
        sim.quest_resolve_object(Q1, None),
        Ok(ScriptObject::Quest(qk(Q1)))
    );
    assert_eq!(
        sim.quest_parse_object(&format!("{Q1}#alias2")),
        Ok(ScriptObject::Alias {
            key: ak(Q1, 2),
            kind: AliasKind::Location
        })
    );
    assert_eq!(
        sim.quest_get_alias(&qk(UNKNOWN), 0),
        Err(ResolveError::UnknownQuest(qk(UNKNOWN)))
    );
    assert_eq!(sim.quest_script_objects().count(), 4);
    assert_eq!(sim.quest_key_by_editor_id("nativequest"), Some(qk(Q1)));
    assert!(sim.quest_state(&qk(Q1)).is_some_and(|view| !view.running));
    for lookup in [
        SimWorld::scene_owning_quest,
        SimWorld::topic_info_owning_quest,
        SimWorld::package_owning_quest,
    ] {
        assert_eq!(
            lookup(&sim, "S1"),
            Err(OwnerLookupError::UnknownForm("S1".into()))
        );
    }
}

#[test]
fn the_global_wrappers_read_and_write_stored_and_clock_globals() {
    let mut sim = sim();

    sim.set_global_value(COUNTER, 3.0).unwrap();
    sim.set_global_value(GAME_HOUR, 7.0).unwrap();

    assert_eq!(sim.global_value(COUNTER), Ok(3.0));
    assert_eq!(sim.global_value(GAME_HOUR), Ok(7.0));
    assert_eq!(
        sim.global_value(UNKNOWN),
        Err(GlobalError::UnknownGlobal(UNKNOWN.into()))
    );
    assert_eq!(
        sim.quest_update_current_instance_global(&qk(Q1), COUNTER),
        Ok(true)
    );
    assert_eq!(
        sim.quest_update_current_instance_global(&qk(Q1), UNKNOWN),
        Err(InstanceGlobalError::UnknownGlobal(UNKNOWN.into()))
    );
}

#[test]
fn a_quest_command_runs_the_operation_and_a_refused_one_changes_nothing() {
    let mut sim = sim();
    sim.set_quest_script_events(true);

    sim.apply(SimCommand::Quest(QuestCommand::SetStage {
        quest: qk(Q1),
        stage: 10,
    }));
    sim.apply(SimCommand::Quest(QuestCommand::SetStage {
        quest: qk(Q1),
        stage: 10,
    }));

    assert_eq!(sim.quest_get_current_stage_id(&qk(Q1)), Ok(10));
    let stage_sets = sim
        .drain_quest_events()
        .into_iter()
        .filter(|record| matches!(record.event, QuestEvent::StageSet { stage: 10, .. }))
        .count();
    assert_eq!(stage_sets, 1);
}
