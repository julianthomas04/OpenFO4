use crate::assets::db::quests::AliasFill;
use crate::sim::quests::errors::{
    AliasFillCause, DeferredFill, FillFailure, ResetOutcome, StartError, StartOutcome,
};
use crate::sim::quests::events::{AliasTarget, QuestEvent, QuestNotice};
use crate::sim::quests::facts::PLAYER_REF;
use crate::sim::quests::fill::{AliasFiller, DirectFiller, FillOutcome, FillRequest};
use crate::sim::quests::keys::{AliasKind, LocationKey, RefKey};
use crate::sim::quests::state::{AliasContent, QuestState};
use crate::sim::quests::test_support::*;
use crate::sim::quests::{QuestSystem, RefTypes};

fn reference_alias(
    quest: crate::assets::db::quests::Quest,
    alias_id: u32,
    flags: u32,
) -> crate::assets::db::quests::Quest {
    with_alias(
        quest,
        alias_id,
        AliasKind::Reference,
        flags,
        AliasFill::Conditions,
    )
}

fn started(quest: &str) -> QuestEvent {
    QuestEvent::Started {
        quest: qk(quest),
        story: None,
    }
}

fn stage_set(quest: &str, stage: u16, entries: &[u32]) -> QuestEvent {
    QuestEvent::StageSet {
        quest: qk(quest),
        stage,
        entries: entries.to_vec(),
    }
}

fn filled(quest: &str, alias_id: u32, reference: &str) -> QuestEvent {
    QuestEvent::AliasFilled {
        alias: ak(quest, alias_id),
        target: AliasTarget::Ref(object_ref(reference)),
    }
}

fn cleared(quest: &str, alias_id: u32, reference: &str) -> QuestEvent {
    QuestEvent::AliasCleared {
        alias: ak(quest, alias_id),
        target: AliasTarget::Ref(object_ref(reference)),
    }
}

#[test]
fn a_start_fills_the_aliases_then_reports_the_start_then_sets_the_startup_stages() {
    let record = with_stage(
        with_stage(
            reference_alias(reference_alias(quest(Q1, 0), 7, 0), 3, 0),
            20,
            STARTUP,
            vec![],
        ),
        10,
        STARTUP,
        vec![entry(0, 0, vec![])],
    );
    let filler = ScriptedFiller::default()
        .with(Q1, 7, filled_ref(R1))
        .with(Q1, 3, filled_ref(R2));
    let mut harness = Harness::new(vec![record], filler);

    assert_eq!(harness.start(Q1), Ok(StartOutcome::Started));

    assert_eq!(
        harness.events(),
        [
            filled(Q1, 7, R1),
            filled(Q1, 3, R2),
            started(Q1),
            stage_set(Q1, 10, &[0]),
            stage_set(Q1, 20, &[]),
        ]
    );
    assert_eq!(harness.notices(), [QuestNotice::Started { quest: qk(Q1) }]);
    let state = harness.state(Q1);
    assert!(state.is_running());
    assert_eq!(state.current_stage, 20);
}

#[test]
fn a_required_alias_that_fails_or_is_deferred_blocks_the_start_and_changes_nothing() {
    for outcome in [
        FillOutcome::Failed(FillFailure::NoMatch),
        FillOutcome::Deferred(DeferredFill::NearAlias),
    ] {
        let record = reference_alias(reference_alias(quest(Q1, 0), 1, 0), 2, 0);
        let filler =
            ScriptedFiller::default()
                .with(Q1, 1, filled_ref(R1))
                .with(Q1, 2, outcome.clone());
        let mut harness = Harness::new(vec![record], filler);

        let result = harness.start(Q1);

        let cause = match outcome {
            FillOutcome::Failed(failure) => AliasFillCause::Failed(failure),
            FillOutcome::Deferred(deferred) => AliasFillCause::Deferred(deferred),
            _ => unreachable!(),
        };
        assert_eq!(
            result,
            Err(StartError::AliasNotFilled {
                alias: ak(Q1, 2),
                cause
            })
        );
        assert_eq!(harness.events(), []);
        assert_eq!(harness.notices(), []);
        assert_eq!(*harness.state(Q1), QuestState::default());
    }
}

#[test]
fn an_optional_alias_that_fails_does_not_block_and_is_recorded_as_unfilled() {
    let record = reference_alias(quest(Q1, 0), 4, OPTIONAL);
    let filler = ScriptedFiller::default().with(Q1, 4, FillOutcome::Deferred(DeferredFill::Create));
    let mut harness = Harness::new(vec![record], filler);

    assert_eq!(harness.start(Q1), Ok(StartOutcome::Started));

    assert_eq!(harness.events(), [started(Q1)]);
    assert_eq!(
        harness.state(Q1).unfilled_optional.get(&4),
        Some(&AliasFillCause::Deferred(DeferredFill::Create))
    );
}

#[test]
fn a_required_alias_the_data_leaves_empty_does_not_block() {
    let mut harness = Harness::plain(vec![reference_alias(quest(Q1, 0), 4, 0)]);

    assert_eq!(harness.start(Q1), Ok(StartOutcome::Started));
    assert!(harness.state(Q1).unfilled_optional.is_empty());
}

#[test]
fn a_run_once_quest_does_not_start_a_second_time() {
    let mut harness = Harness::plain(vec![quest(Q1, RUN_ONCE)]);
    harness.start(Q1).unwrap();
    harness.stop(Q1);
    harness.settle();

    assert_eq!(harness.start(Q1), Err(StartError::RunOnceEnded(qk(Q1))));
    assert_eq!(harness.events(), []);
}

#[test]
fn starting_a_running_quest_succeeds_without_doing_anything() {
    let mut harness = Harness::plain(vec![with_stage(quest(Q1, 0), 10, STARTUP, vec![])]);
    harness.start(Q1).unwrap();
    harness.settle();

    assert_eq!(harness.start(Q1), Ok(StartOutcome::AlreadyRunning));

    assert_eq!(harness.events(), []);
    assert_eq!(harness.notices(), []);
}

#[test]
fn a_start_after_a_stop_clears_the_progress_of_the_run_before() {
    let mut harness = Harness::plain(vec![with_objectives(
        with_stage(quest(Q1, 0), 10, 0, vec![entry(0, COMPLETES, vec![])]),
        &[1],
    )]);
    harness.start(Q1).unwrap();
    harness.set_stage(Q1, 10).unwrap();
    harness
        .system
        .set_objective(
            &qk(Q1),
            1,
            crate::sim::quests::objectives::ObjectiveChange::Failed(true),
        )
        .unwrap();
    harness.stop(Q1);

    harness.start(Q1).unwrap();

    let state = harness.state(Q1);
    assert!(state.stages_done.is_empty() && state.objectives.is_empty());
    assert!(!state.completed);
    assert_eq!(state.current_stage, 0);
}

#[test]
fn a_stop_runs_the_shutdown_stages_clears_every_alias_and_keeps_the_completed_flag() {
    let record = with_stage(
        with_stage(
            with_alias(
                reference_alias(quest(Q1, 0), 1, RESERVES),
                2,
                AliasKind::Collection,
                0,
                AliasFill::Conditions,
            ),
            10,
            0,
            vec![entry(0, COMPLETES, vec![])],
        ),
        90,
        SHUTDOWN,
        vec![],
    );
    let filler = ScriptedFiller::default().with(Q1, 1, filled_ref(R1)).with(
        Q1,
        2,
        FillOutcome::Filled(AliasContent::Collection(vec![
            object_ref(R2),
            object_ref(R3),
        ])),
    );
    let mut harness = Harness::new(vec![record], filler);
    harness.start(Q1).unwrap();
    harness.set_stage(Q1, 10).unwrap();
    assert_eq!(
        harness.system.reservations.holder(&RefKey::new(R1)),
        Some(&ak(Q1, 1))
    );
    harness.settle();

    harness.stop(Q1);

    assert_eq!(
        harness.events(),
        [
            stage_set(Q1, 90, &[]),
            cleared(Q1, 1, R1),
            cleared(Q1, 2, R2),
            cleared(Q1, 2, R3),
            QuestEvent::Stopped { quest: qk(Q1) },
        ]
    );
    let state = harness.state(Q1);
    assert!(!state.is_running() && state.completed && state.aliases.is_empty());
    assert_eq!(harness.system.reservations.holder(&RefKey::new(R1)), None);
}

#[test]
fn stopping_a_stopped_quest_queues_nothing() {
    let mut harness = Harness::plain(vec![with_stage(quest(Q1, 0), 90, SHUTDOWN, vec![])]);

    harness.stop(Q1);

    assert_eq!(harness.events(), []);
    assert!(harness.state(Q1).stages_done.is_empty());
}

#[test]
fn resetting_a_running_quest_stops_it_reports_the_reset_and_starts_it_again() {
    let record = with_stage(
        with_stage(quest(Q1, 0), 10, STARTUP, vec![]),
        90,
        SHUTDOWN,
        vec![],
    );
    let mut harness = Harness::plain(vec![record]);
    harness.start(Q1).unwrap();
    harness.settle();

    let outcome = harness.run(|system, world, scripts| system.reset(&qk(Q1), world, scripts));

    assert_eq!(outcome, Ok(ResetOutcome::Restarted));
    assert_eq!(
        harness.events(),
        [
            stage_set(Q1, 90, &[]),
            QuestEvent::Stopped { quest: qk(Q1) },
            QuestEvent::Reset { quest: qk(Q1) },
            started(Q1),
            stage_set(Q1, 10, &[]),
        ]
    );
}

#[test]
fn resetting_a_stopped_quest_clears_its_progress_and_only_reports_the_reset() {
    let mut harness = Harness::plain(vec![with_stage(quest(Q1, 0), 10, 0, vec![])]);
    harness.start(Q1).unwrap();
    harness.set_stage(Q1, 10).unwrap();
    harness.stop(Q1);
    harness.settle();

    let outcome = harness.run(|system, world, scripts| system.reset(&qk(Q1), world, scripts));

    assert_eq!(outcome, Ok(ResetOutcome::Reset));
    assert_eq!(harness.events(), [QuestEvent::Reset { quest: qk(Q1) }]);
    assert!(harness.state(Q1).stages_done.is_empty());
}

#[test]
fn a_reset_whose_restart_fails_reports_the_failure_and_leaves_the_quest_stopped() {
    let mut harness = Harness::plain(vec![quest(Q1, RUN_ONCE)]);
    harness.start(Q1).unwrap();

    let outcome = harness.run(|system, world, scripts| system.reset(&qk(Q1), world, scripts));

    assert_eq!(
        outcome,
        Ok(ResetOutcome::RestartFailed(StartError::RunOnceEnded(qk(
            Q1
        ))))
    );
    assert!(!harness.state(Q1).is_running());
}

#[test]
fn installing_a_catalog_starts_nothing_and_queues_nothing() {
    let mut system = QuestSystem::default();
    system.sink_mut().set_recording(true);

    system.install(catalog(vec![with_stage(
        quest(Q1, START_GAME_ENABLED),
        10,
        STARTUP,
        vec![],
    )]));

    assert!(system.states.values().all(|state| !state.is_running()));
    assert_eq!(system.sink_mut().drain_script_events(), []);
    assert_eq!(system.sink_mut().drain_notices(), []);
}

#[test]
fn a_new_game_starts_the_start_game_quests_by_priority_then_key_and_returns_the_failures() {
    let mut low = quest(Q1, START_GAME_ENABLED);
    low.priority = 10;
    let mut high = quest(Q3, START_GAME_ENABLED);
    high.priority = 60;
    let mut blocked = reference_alias(quest(Q2, START_GAME_ENABLED), 1, 0);
    blocked.priority = 10;
    let not_at_start = quest("000804:Test.esm", 0);
    let filler =
        ScriptedFiller::default().with(Q2, 1, FillOutcome::Deferred(DeferredFill::NotBuilt));
    let mut harness = Harness::new(vec![low, high, blocked, not_at_start], filler);

    let failures = harness.run(QuestSystem::begin_new_game);

    assert_eq!(
        failures,
        [(
            qk(Q2),
            StartError::AliasNotFilled {
                alias: ak(Q2, 1),
                cause: AliasFillCause::Deferred(DeferredFill::NotBuilt)
            }
        )]
    );
    assert_eq!(harness.events(), [started(Q3), started(Q1)]);
    assert!(!harness.state("000804:Test.esm").is_running());
}

#[test]
fn the_direct_filler_fills_forced_references_and_specific_locations_and_defers_the_rest_by_type() {
    let record = [
        (
            1,
            AliasKind::Reference,
            AliasFill::Forced {
                reference: PLAYER_REF.into(),
            },
        ),
        (
            2,
            AliasKind::Reference,
            AliasFill::Forced {
                reference: R1.into(),
            },
        ),
        (
            3,
            AliasKind::Location,
            AliasFill::SpecificLocation {
                location: L1.into(),
            },
        ),
        (4, AliasKind::Reference, AliasFill::None),
        (
            5,
            AliasKind::Reference,
            AliasFill::NearAlias {
                alias: 1,
                near_type: None,
            },
        ),
        (
            6,
            AliasKind::Reference,
            AliasFill::UniqueActor {
                actor: "000C01:Test.esm".into(),
            },
        ),
        (
            7,
            AliasKind::Collection,
            AliasFill::Forced {
                reference: R2.into(),
            },
        ),
        (
            8,
            AliasKind::Reference,
            AliasFill::FromEvent {
                event: None,
                data: None,
            },
        ),
        (
            9,
            AliasKind::Reference,
            AliasFill::Create {
                object: "000C02:Test.esm".into(),
                alias: 1,
                mode: 0,
                level: 0,
            },
        ),
    ]
    .into_iter()
    .fold(quest(Q1, 0), |quest, (id, kind, fill)| {
        with_alias(quest, id, kind, 0, fill)
    });
    let facts = RefTypes::default();
    let system = QuestSystem::default();
    let globals = crate::sim::globals::GlobalStore::default();
    let clock = crate::sim::world_clock::WorldClock::fixture();
    let world = crate::sim::quests::WorldInputs {
        globals: &globals,
        clock: &clock,
        facts: &facts,
    };
    let scripts = crate::sim::quests::ScriptContext::without_scripts();
    let view = system.condition_view(&world, &scripts);

    let decisions = DirectFiller.fill(&FillRequest {
        quest: &record,
        story: None,
        states: &system.states,
        reservations: &system.reservations,
        facts: &facts,
        conditions: &view,
    });

    let outcomes: Vec<(u32, FillOutcome)> = decisions
        .into_iter()
        .map(|d| (d.alias_id, d.outcome))
        .collect();
    assert_eq!(
        outcomes,
        [
            (
                1,
                FillOutcome::Filled(AliasContent::Ref(actor_ref(PLAYER_REF)))
            ),
            (2, filled_ref(R1)),
            (
                3,
                FillOutcome::Filled(AliasContent::Location(LocationKey::new(L1)))
            ),
            (4, FillOutcome::Empty),
            (5, FillOutcome::Deferred(DeferredFill::NearAlias)),
            (6, FillOutcome::Deferred(DeferredFill::NotBuilt)),
            (7, FillOutcome::Deferred(DeferredFill::CollectionMultiFill)),
            (8, FillOutcome::Deferred(DeferredFill::FromEvent)),
            (9, FillOutcome::Deferred(DeferredFill::Create)),
        ]
    );
}
