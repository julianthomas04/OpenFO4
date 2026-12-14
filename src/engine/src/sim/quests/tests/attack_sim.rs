//! The seam as the script side and the engine reach it on a `SimWorld`: the queues, the globals
//! and the start-up order.

use std::collections::HashSet;

use crate::assets::db::globals::GlobalTable;
use crate::sim::globals::GlobalStore;
use crate::sim::quests::errors::{
    AliasError, GlobalError, InstanceGlobalError, QuestError, StartError,
};
use crate::sim::quests::events::QuestNotice;
use crate::sim::quests::facts::RefTypes;
use crate::sim::quests::test_support::*;
use crate::sim::quests::{QuestCommand, ScriptContext};
use crate::sim::world_clock::ClockError;
use crate::sim::{EyeHeights, PlayerMovement, SimCommand, SimWorld, WorldClock};

const UNKNOWN: &str = "FFFFFF:Test.esm";
const CONSTANT: &str = "000B03:Test.esm";
const DAYS_PASSED: &str = "000B04:Test.esm";
const TIME_SCALE: &str = "000B05:Test.esm";

fn bare_sim() -> SimWorld {
    SimWorld::new(
        PlayerMovement::default(),
        EyeHeights::default(),
        WorldClock::fixture(),
    )
}

fn sim() -> SimWorld {
    let mut sim = bare_sim();
    let globals = [
        (COUNTER, "TestCounter", 1.0),
        (GAME_HOUR, "GameHour", 0.0),
        (CONSTANT, "TestFixed", 5.0),
        (DAYS_PASSED, "GameDaysPassed", 0.0),
        (TIME_SCALE, "TimeScale", 0.0),
    ];
    sim.install_globals(GlobalStore::new(GlobalTable {
        values: globals
            .iter()
            .map(|&(key, _, value)| (key.to_owned(), value))
            .collect(),
        form_keys: globals
            .iter()
            .map(|&(key, editor_id, _)| (editor_id.to_owned(), key.to_owned()))
            .collect(),
        constants: HashSet::from([CONSTANT.to_owned()]),
    }));
    let started_at_new_game = with_stage(quest(Q1, START_GAME_ENABLED), 5, STARTUP, vec![]);
    let objectives = with_objectives(with_stage(quest(Q2, 0), 10, 0, vec![]), &[1]);
    sim.install_quests(
        catalog(vec![started_at_new_game, objectives]),
        RefTypes::default(),
    );
    sim
}

fn scripts() -> ScriptContext<'static> {
    ScriptContext::without_scripts()
}

#[test]
fn script_events_are_not_recorded_until_turned_on_and_then_number_from_zero() {
    let mut sim = sim();

    sim.begin_new_game(&scripts());
    sim.quest_set_current_stage_id(&qk(Q2), 10, &scripts())
        .unwrap();
    sim.quest_stop(&qk(Q2), &scripts()).unwrap();
    let while_off = sim.drain_quest_events();
    let seq_while_off = sim.next_quest_event_seq();
    sim.set_quest_script_events(true);
    sim.quest_stop(&qk(Q1), &scripts()).unwrap();

    assert_eq!(while_off, []);
    assert_eq!(seq_while_off, 0);
    let seqs: Vec<u64> = sim
        .drain_quest_events()
        .iter()
        .map(|record| record.seq)
        .collect();
    assert_eq!(seqs, [0]);
}

#[test]
fn notices_queue_without_recording_and_a_drain_empties_them() {
    let mut sim = sim();

    sim.begin_new_game(&scripts());
    sim.quest_set_objective_displayed(&qk(Q2), 1, true, false)
        .unwrap();

    assert_eq!(
        sim.drain_quest_notices(),
        [
            QuestNotice::Started { quest: qk(Q1) },
            QuestNotice::ObjectiveChanged {
                quest: qk(Q2),
                objective: 1,
                state: crate::sim::quests::ObjectiveFlags {
                    displayed: true,
                    ..Default::default()
                },
                forced: false
            },
        ]
    );
    assert_eq!(sim.drain_quest_notices(), []);
}

#[test]
fn before_any_install_every_quest_is_unknown_and_a_new_game_starts_nothing() {
    let mut sim = bare_sim();
    sim.set_quest_script_events(true);

    assert_eq!(sim.begin_new_game(&scripts()), []);
    assert_eq!(
        sim.quest_start(&qk(Q1), &scripts()),
        Err(StartError::UnknownQuest(qk(Q1)))
    );
    assert_eq!(
        sim.quest_is_running(&qk(Q1)),
        Err(QuestError::UnknownQuest(qk(Q1)))
    );
    assert_eq!(
        sim.ref_alias_get_reference(&ak(Q1, 0)),
        Err(AliasError::UnknownQuest(qk(Q1)))
    );
    assert_eq!(sim.quest_script_objects().count(), 0);
    assert_eq!(sim.drain_quest_events(), []);
    assert_eq!(sim.drain_quest_notices(), []);
    assert_eq!(
        sim.global_value(COUNTER),
        Err(GlobalError::UnknownGlobal(COUNTER.into()))
    );
}

#[test]
fn installing_starts_nothing_until_the_new_game() {
    let mut sim = sim();
    sim.set_quest_script_events(true);

    assert_eq!(sim.quest_is_running(&qk(Q1)), Ok(false));
    assert_eq!(sim.drain_quest_events(), []);
    assert_eq!(sim.drain_quest_notices(), []);
    assert_eq!(sim.quest_script_objects().count(), 2);
}

#[test]
fn a_constant_global_reads_its_value_and_refuses_a_write() {
    let mut sim = sim();

    let result = sim.set_global_value(CONSTANT, 9.0);

    assert_eq!(result, Err(GlobalError::Constant(CONSTANT.into())));
    assert_eq!(sim.global_value(CONSTANT), Ok(5.0));
}

#[test]
fn globals_are_named_by_form_key_not_by_editor_id() {
    let mut sim = sim();

    assert_eq!(
        sim.global_value("TestCounter"),
        Err(GlobalError::UnknownGlobal("TestCounter".into()))
    );
    assert_eq!(
        sim.set_global_value("TestCounter", 2.0),
        Err(GlobalError::UnknownGlobal("TestCounter".into()))
    );
    assert_eq!(sim.global_value(COUNTER), Ok(1.0));
}

#[test]
fn a_game_hour_that_is_not_a_number_is_refused_and_leaves_the_clock() {
    let mut sim = sim();
    let before = sim.global_value(GAME_HOUR);

    let result = sim.set_global_value(GAME_HOUR, f32::NAN);

    assert!(
        matches!(
            result,
            Err(GlobalError::ClockRefused {
                ref global,
                error: ClockError::HourOutOfRange(hour)
            }) if global == GAME_HOUR && hour.is_nan()
        ),
        "{result:?}"
    );
    assert_eq!(sim.global_value(GAME_HOUR), before);
}

#[test]
fn time_scale_takes_a_write_and_days_passed_refuses_one() {
    let mut sim = sim();

    sim.set_global_value(TIME_SCALE, 6.0).unwrap();
    let days_result = sim.set_global_value(DAYS_PASSED, 4.0);

    assert_eq!(sim.global_value(TIME_SCALE), Ok(6.0));
    assert_eq!(
        days_result,
        Err(GlobalError::ClockOwned(DAYS_PASSED.into()))
    );
}

#[test]
fn an_instance_global_names_the_unknown_quest_before_the_unknown_global() {
    let mut sim = sim();

    assert_eq!(
        sim.quest_update_current_instance_global(&qk(UNKNOWN), UNKNOWN),
        Err(InstanceGlobalError::UnknownQuest(qk(UNKNOWN)))
    );
    assert_eq!(
        sim.quest_update_current_instance_global(&qk(Q1), COUNTER),
        Ok(false)
    );
}

#[test]
fn a_refused_quest_command_changes_nothing_and_queues_nothing() {
    let mut sim = sim();
    sim.set_quest_script_events(true);

    sim.apply(SimCommand::Quest(QuestCommand::SetStage {
        quest: qk(Q2),
        stage: 11,
    }));
    sim.apply(SimCommand::Quest(QuestCommand::Start(qk(UNKNOWN))));

    assert_eq!(sim.quest_is_running(&qk(Q2)), Ok(false));
    assert_eq!(sim.drain_quest_events(), []);
    assert_eq!(sim.drain_quest_notices(), []);
}

#[test]
fn a_new_game_called_twice_starts_nothing_more() {
    let mut sim = sim();
    sim.begin_new_game(&scripts());
    sim.set_quest_script_events(true);
    drop(sim.drain_quest_notices());

    let failures = sim.begin_new_game(&scripts());

    assert_eq!(failures, []);
    assert_eq!(sim.drain_quest_events(), []);
    assert_eq!(sim.drain_quest_notices(), []);
}
