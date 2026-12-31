//! Stage, completion and objective edge cases the seam documents.

use crate::sim::quests::errors::{ObjectiveError, QuestError, StageError, StartError};
use crate::sim::quests::events::{ObjectiveFlags, QuestEvent, QuestNotice};
use crate::sim::quests::objectives::{ObjectiveChange, ObjectiveEnd};
use crate::sim::quests::test_support::*;

const UNKNOWN: &str = "FFFFFF:Test.esm";

fn stage_set(quest: &str, stage: u16, entries: &[u32]) -> QuestEvent {
    QuestEvent::StageSet {
        quest: qk(quest),
        stage,
        entries: entries.to_vec(),
        startup: false,
    }
}

fn running(harness: &mut Harness, quest: &str) {
    harness.start(quest).unwrap();
    harness.settle();
}

#[test]
fn an_unknown_quest_is_reported_before_the_stage_number_is_checked() {
    let mut harness = Harness::plain(vec![quest(Q1, 0)]);

    for stage in [-1, 70_000, 10] {
        assert_eq!(
            harness.set_stage(UNKNOWN, stage),
            Err(StageError::UnknownQuest(qk(UNKNOWN))),
            "stage {stage}"
        );
    }
}

#[test]
fn the_highest_stage_number_is_in_range_and_one_above_it_is_not() {
    let mut harness = Harness::plain(vec![with_stage(quest(Q1, 0), 65_535, 0, vec![])]);
    running(&mut harness, Q1);

    assert_eq!(harness.set_stage(Q1, 65_535), Ok(()));
    assert_eq!(
        harness.set_stage(Q1, 65_536),
        Err(StageError::StageOutOfRange {
            quest: qk(Q1),
            stage: 65_536
        })
    );
    assert_eq!(harness.state(Q1).current_stage(), 65_535);
    assert_eq!(harness.events(), [stage_set(Q1, 65_535, &[])]);
}

#[test]
fn a_stage_on_a_stopped_run_once_quest_that_ran_fails_with_the_start_error_and_changes_nothing() {
    let mut harness = Harness::plain(vec![with_stage(quest(Q1, RUN_ONCE), 10, 0, vec![])]);
    harness.start(Q1).unwrap();
    harness.stop(Q1);
    harness.settle();
    let before = harness.state(Q1).clone();

    let result = harness.set_stage(Q1, 10);

    assert_eq!(
        result,
        Err(StageError::StartFailed(StartError::RunOnceEnded(qk(Q1))))
    );
    assert_eq!(harness.state(Q1), &before);
    assert_eq!(harness.events(), []);
    assert_eq!(harness.notices(), []);
}

#[test]
fn the_first_passing_entry_is_shown_and_only_its_fail_flag_applies() {
    let record = with_stage(
        quest(Q1, 0),
        10,
        0,
        vec![
            entry(0, COMPLETES, vec![stage_done_is(Q1, 10, false)]),
            entry(1, FAILS, vec![]),
            entry(2, COMPLETES, vec![]),
        ],
    );
    let mut harness = Harness::plain(vec![record]);
    running(&mut harness, Q1);

    harness.set_stage(Q1, 10).unwrap();

    assert_eq!(harness.events(), [stage_set(Q1, 10, &[1, 2])]);
    assert_eq!(
        harness.notices(),
        [
            log_updated(Q1, 10, 1),
            QuestNotice::Failed { quest: qk(Q1) }
        ]
    );
    let state = harness.state(Q1);
    assert!(state.failed);
    assert!(!state.completed);
    assert_eq!(state.shown_entries.get(&10), Some(&1));
}

#[test]
fn a_repeated_stage_reports_again_but_does_not_complete_a_completed_quest_twice() {
    let record = with_stage(
        quest(Q1, ALLOW_REPEATED_STAGES),
        10,
        0,
        vec![entry(0, COMPLETES, vec![])],
    );
    let mut harness = Harness::plain(vec![record]);
    running(&mut harness, Q1);

    harness.set_stage(Q1, 10).unwrap();
    harness.set_stage(Q1, 10).unwrap();

    assert_eq!(
        harness.events(),
        [stage_set(Q1, 10, &[0]), stage_set(Q1, 10, &[0])]
    );
    assert_eq!(
        harness.notices(),
        [
            log_updated(Q1, 10, 0),
            QuestNotice::Completed { quest: qk(Q1) },
            log_updated(Q1, 10, 0),
        ]
    );
}

#[test]
fn a_refused_repeat_leaves_the_current_stage_and_queues_nothing() {
    let record = with_stage(with_stage(quest(Q1, 0), 10, 0, vec![]), 20, 0, vec![]);
    let mut harness = Harness::plain(vec![record]);
    running(&mut harness, Q1);
    harness.set_stage(Q1, 10).unwrap();
    harness.set_stage(Q1, 20).unwrap();
    harness.settle();

    let result = harness.set_stage(Q1, 10);

    assert_eq!(
        result,
        Err(StageError::AlreadyDone {
            quest: qk(Q1),
            stage: 10
        })
    );
    assert_eq!(harness.state(Q1).current_stage(), 20);
    assert_eq!(harness.events(), []);
}

#[test]
fn completing_a_stopped_quest_sets_the_flag_once_without_starting_it() {
    let mut harness = Harness::plain(vec![quest(Q1, 0)]);

    for _ in 0..2 {
        harness
            .run(|system, world, scripts| system.complete_quest(&qk(Q1), world, scripts))
            .unwrap();
    }

    assert!(harness.state(Q1).completed);
    assert!(!harness.state(Q1).is_running());
    assert_eq!(harness.events(), []);
    assert_eq!(
        harness.notices(),
        [QuestNotice::Completed { quest: qk(Q1) }]
    );
}

#[test]
fn completing_an_unknown_quest_is_an_error_that_queues_nothing() {
    let mut harness = Harness::plain(vec![quest(Q1, 0)]);

    let result =
        harness.run(|system, world, scripts| system.complete_quest(&qk(UNKNOWN), world, scripts));

    assert_eq!(result, Err(QuestError::UnknownQuest(qk(UNKNOWN))));
    assert_eq!(harness.notices(), []);
}

#[test]
fn the_end_flags_survive_a_stop_and_are_cleared_by_the_next_start() {
    let record = with_stage(quest(Q1, 0), 10, 0, vec![entry(0, FAILS, vec![])]);
    let mut harness = Harness::plain(vec![record]);
    running(&mut harness, Q1);
    harness.set_stage(Q1, 10).unwrap();
    harness
        .run(|system, world, scripts| system.complete_quest(&qk(Q1), world, scripts))
        .unwrap();

    harness.stop(Q1);
    let after_stop = (harness.state(Q1).completed, harness.state(Q1).failed);
    harness.start(Q1).unwrap();

    assert_eq!(after_stop, (true, true));
    assert!(!harness.state(Q1).completed);
    assert!(!harness.state(Q1).failed);
}

#[test]
fn objectives_written_on_a_quest_that_never_ran_report_notices_and_no_script_events() {
    let mut harness = Harness::plain(vec![with_objectives(quest(Q1, 0), &[10])]);

    harness
        .system
        .set_objective(
            &qk(Q1),
            10,
            ObjectiveChange::Displayed {
                value: true,
                force: false,
            },
        )
        .unwrap();

    assert_eq!(harness.events(), []);
    assert_eq!(
        harness.notices(),
        [QuestNotice::ObjectiveChanged {
            quest: qk(Q1),
            objective: 10,
            state: ObjectiveFlags {
                displayed: true,
                ..ObjectiveFlags::default()
            },
            forced: false
        }]
    );
    assert!(!harness.state(Q1).is_running());
}

#[test]
fn a_forced_hide_of_a_hidden_objective_reports_nothing() {
    let mut harness = Harness::plain(vec![with_objectives(quest(Q1, 0), &[10])]);

    harness
        .system
        .set_objective(
            &qk(Q1),
            10,
            ObjectiveChange::Displayed {
                value: false,
                force: true,
            },
        )
        .unwrap();

    assert_eq!(harness.notices(), []);
}

#[test]
fn a_negative_objective_is_undefined_and_named_with_the_value_given() {
    let mut harness = Harness::plain(vec![with_objectives(quest(Q1, 0), &[0])]);

    let result = harness
        .system
        .set_objective(&qk(Q1), -1, ObjectiveChange::Completed(true));

    assert_eq!(
        result,
        Err(ObjectiveError::UndefinedObjective {
            quest: qk(Q1),
            objective: -1
        })
    );
    assert_eq!(harness.notices(), []);
}

#[test]
fn failing_all_after_completing_all_changes_nothing() {
    let mut harness = Harness::plain(vec![with_objectives(quest(Q1, 0), &[1, 2])]);
    for objective in [1, 2] {
        harness
            .system
            .set_objective(
                &qk(Q1),
                objective,
                ObjectiveChange::Displayed {
                    value: true,
                    force: false,
                },
            )
            .unwrap();
    }
    harness
        .system
        .end_all_objectives(&qk(Q1), ObjectiveEnd::Complete)
        .unwrap();
    harness.settle();

    harness
        .system
        .end_all_objectives(&qk(Q1), ObjectiveEnd::Fail)
        .unwrap();

    assert_eq!(harness.notices(), []);
    assert!(!harness.state(Q1).objective(1).failed);
    assert!(harness.state(Q1).objective(2).completed);
}
