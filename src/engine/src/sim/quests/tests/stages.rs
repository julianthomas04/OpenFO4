use std::collections::{BTreeMap, HashMap};

use crate::assets::db::quests::{AliasFill, Quest};
use crate::conditions::{ConditionError, GET_VM_QUEST_VARIABLE, evaluate_on};
use crate::sim::quests::conditions::QuestAliases;
use crate::sim::quests::errors::{
    AliasFillCause, DeferredFill, QuestError, StageError, StartError,
};
use crate::sim::quests::events::{QuestEvent, QuestNotice};
use crate::sim::quests::fill::FillOutcome;
use crate::sim::quests::keys::AliasKind;
use crate::sim::quests::objectives::ObjectiveChange;
use crate::sim::quests::state::QuestState;
use crate::sim::quests::test_support::*;

fn stage_set(quest: &str, stage: u16, entries: &[u32]) -> QuestEvent {
    QuestEvent::StageSet {
        quest: qk(quest),
        stage,
        entries: entries.to_vec(),
    }
}

fn running(harness: &mut Harness, quest: &str) {
    harness.start(quest).unwrap();
    harness.settle();
}

#[test]
fn setting_a_stage_marks_it_done_makes_it_current_and_reports_the_passing_entries_in_order() {
    let record = with_stage(
        quest(Q1, 0),
        10,
        0,
        vec![
            entry(0, 0, vec![stage_done_is(Q1, 5, true)]),
            entry(1, 0, vec![]),
            entry(2, 0, vec![global_is(COUNTER, 0.0)]),
        ],
    );
    let mut harness = Harness::plain(vec![record]);
    running(&mut harness, Q1);

    harness.set_stage(Q1, 10).unwrap();

    assert_eq!(harness.events(), [stage_set(Q1, 10, &[1, 2])]);
    let state = harness.state(Q1);
    assert!(state.stages_done.contains(&10));
    assert_eq!(state.current_stage(), 10);
    assert_eq!(state.shown_entries.get(&10), Some(&1));
}

/// Measured on the original game: `getstage MQ102` read 9 with stages 8 and 9 done (job
/// `20261219-1228-qp_c2_plug_door`), and 70 with 65 and 70 done (job `20261218-1924-qp_trigger_finale_v3`).
/// The shipped `Quest.psc` words it as "the highest completed stage".
#[test]
fn a_lower_stage_set_later_leaves_the_highest_done_stage_current() {
    let record = with_stage(with_stage(quest(Q1, 0), 10, 0, vec![]), 20, 0, vec![]);
    let mut harness = Harness::plain(vec![record]);
    running(&mut harness, Q1);

    harness.set_stage(Q1, 20).unwrap();
    harness.set_stage(Q1, 10).unwrap();

    let state = harness.state(Q1);
    assert!(state.stages_done.contains(&10) && state.stages_done.contains(&20));
    assert_eq!(state.current_stage(), 20);
}

#[test]
fn a_quest_with_no_stage_done_has_stage_zero_current_not_measured() {
    let record = with_stage(quest(Q1, 0), 10, 0, vec![]);
    let mut harness = Harness::plain(vec![record]);
    running(&mut harness, Q1);

    assert_eq!(harness.state(Q1).current_stage(), 0);
}

#[test]
fn a_restart_leaves_the_highest_stage_done_after_the_restart_current_not_measured() {
    let record = with_stage(
        with_stage(with_stage(quest(Q1, 0), 5, STARTUP, vec![]), 10, 0, vec![]),
        20,
        0,
        vec![],
    );
    let mut harness = Harness::plain(vec![record]);
    running(&mut harness, Q1);
    harness.set_stage(Q1, 20).unwrap();
    harness.set_stage(Q1, 10).unwrap();
    assert_eq!(harness.state(Q1).current_stage(), 20);

    harness.stop(Q1);
    harness.start(Q1).unwrap();

    let state = harness.state(Q1);
    assert_eq!(state.stages_done.iter().copied().collect::<Vec<_>>(), [5]);
    assert_eq!(state.current_stage(), 5);
}

/// Whether the condition function `GetStage quest >= stage` passes.
fn get_stage_at_least(harness: &mut Harness, quest: &str, stage: f32) -> bool {
    harness.run(|system, world, scripts| {
        let view = system.condition_view(world, scripts);
        evaluate_on(
            &[stage_at_least(quest, stage)],
            &view,
            &QuestAliases(&BTreeMap::new()),
        )
        .passed
    })
}

#[test]
fn the_condition_function_answers_the_highest_done_stage_whatever_the_order_of_the_sets() {
    for (sets, expected) in [(vec![20, 10], 20.0), (vec![10, 20], 20.0), (vec![10], 10.0)] {
        let record = with_stage(with_stage(quest(Q1, 0), 10, 0, vec![]), 20, 0, vec![]);
        let mut harness = Harness::plain(vec![record]);
        running(&mut harness, Q1);
        for stage in &sets {
            harness.set_stage(Q1, *stage).unwrap();
        }

        assert!(
            get_stage_at_least(&mut harness, Q1, expected),
            "sets {sets:?}"
        );
        assert!(
            !get_stage_at_least(&mut harness, Q1, expected + 1.0),
            "sets {sets:?}"
        );
    }
}

/// The vault elevator trigger reads `GetStage() >= 9` after the control panel set stage 9 and then
/// stage 8.
#[test]
fn getstage_at_least_nine_holds_after_stage_nine_then_stage_eight() {
    let record = with_stage(with_stage(quest(Q1, 0), 8, 0, vec![]), 9, 0, vec![]);
    let mut harness = Harness::plain(vec![record]);
    running(&mut harness, Q1);

    harness.set_stage(Q1, 9).unwrap();
    harness.set_stage(Q1, 8).unwrap();

    assert!(get_stage_at_least(&mut harness, Q1, 9.0));
}

#[test]
fn the_highest_of_three_done_stages_is_current_whatever_the_order_of_the_sets() {
    let record = with_stage(
        with_stage(with_stage(quest(Q1, 0), 10, 0, vec![]), 20, 0, vec![]),
        30,
        0,
        vec![],
    );
    let mut harness = Harness::plain(vec![record]);
    running(&mut harness, Q1);

    for stage in [20, 30, 10] {
        harness.set_stage(Q1, stage).unwrap();
    }

    let state = harness.state(Q1);
    assert_eq!(
        state.stages_done.iter().copied().collect::<Vec<_>>(),
        [10, 20, 30]
    );
    assert_eq!(state.current_stage(), 30);
}

/// What the code answers for a condition on a quest the system holds no state for, not what the
/// original game answers: stage 0.
#[test]
fn a_get_stage_condition_on_a_quest_without_state_reads_stage_zero_not_measured() {
    let record = with_stage(
        quest(Q1, 0),
        10,
        0,
        vec![
            entry(0, 0, vec![stage_at_least(Q2, 1.0)]),
            entry(1, 0, vec![stage_at_least(Q2, 0.0)]),
        ],
    );
    let mut harness = Harness::plain(vec![record]);
    running(&mut harness, Q1);

    harness.set_stage(Q1, 10).unwrap();

    assert_eq!(harness.events(), [stage_set(Q1, 10, &[1])]);
}
fn variable_entry_quest() -> Quest {
    with_stage(
        quest(Q1, 0),
        10,
        0,
        vec![entry(0, 0, vec![quest_variable_is(Q1, "::step_var", 2.0)])],
    )
}

#[test]
fn an_entry_on_a_quest_variable_passes_when_the_script_side_answers_the_matching_value() {
    for (answer, expected) in [(2.0, vec![0]), (3.0, vec![])] {
        let mut harness = Harness::plain(vec![variable_entry_quest()]);
        running(&mut harness, Q1);
        let variables = TableVariables(HashMap::from([(
            (Q1.to_owned(), "::step_var".to_owned()),
            answer,
        )]));

        harness
            .run_with(&variables, |system, world, scripts| {
                system.set_stage(&qk(Q1), 10, world, scripts)
            })
            .unwrap();

        assert_eq!(
            harness.events(),
            [stage_set(Q1, 10, &expected)],
            "answer {answer}"
        );
        assert!(harness.system.unanswered_entries().is_empty());
    }
}

#[test]
fn an_entry_on_a_quest_variable_without_an_answer_is_left_out_and_recorded() {
    let mut harness = Harness::plain(vec![variable_entry_quest()]);
    running(&mut harness, Q1);

    harness.set_stage(Q1, 10).unwrap();

    assert_eq!(harness.events(), [stage_set(Q1, 10, &[])]);
    assert_eq!(
        harness.system.unanswered_entries().get(&(qk(Q1), 10, 0)),
        Some(&ConditionError::ScriptVariableUnanswered {
            function: GET_VM_QUEST_VARIABLE,
            variable: "::step_var".into()
        })
    );
}

#[test]
fn the_first_passing_entry_decides_completion_and_a_later_ones_flag_does_nothing() {
    let record = with_stage(
        with_stage(
            quest(Q1, 0),
            10,
            0,
            vec![entry(0, 0, vec![]), entry(1, FAILS, vec![])],
        ),
        20,
        0,
        vec![entry(0, COMPLETES, vec![]), entry(1, FAILS, vec![])],
    );
    let mut harness = Harness::plain(vec![record]);
    running(&mut harness, Q1);

    harness.set_stage(Q1, 10).unwrap();
    assert_eq!(harness.notices(), [log_updated(Q1, 10, 0)]);
    harness.set_stage(Q1, 20).unwrap();

    assert_eq!(
        harness.notices(),
        [
            log_updated(Q1, 20, 0),
            QuestNotice::Completed { quest: qk(Q1) }
        ]
    );
    let state = harness.state(Q1);
    assert!(state.completed && !state.failed && state.is_running());
}

#[test]
fn a_failing_entry_fails_the_quest_once() {
    let record = with_stage(
        quest(Q1, ALLOW_REPEATED_STAGES),
        10,
        0,
        vec![entry(0, FAILS, vec![])],
    );
    let mut harness = Harness::plain(vec![record]);
    running(&mut harness, Q1);

    harness.set_stage(Q1, 10).unwrap();
    harness.set_stage(Q1, 10).unwrap();

    assert_eq!(
        harness.notices(),
        [
            log_updated(Q1, 10, 0),
            QuestNotice::Failed { quest: qk(Q1) },
            log_updated(Q1, 10, 0),
        ]
    );
}

#[test]
fn a_done_stage_is_refused_without_allow_repeated_stages_and_set_again_with_it() {
    for (flags, repeats) in [(0, false), (ALLOW_REPEATED_STAGES, true)] {
        let mut harness = Harness::plain(vec![with_stage(quest(Q1, flags), 10, 0, vec![])]);
        running(&mut harness, Q1);
        harness.set_stage(Q1, 10).unwrap();
        harness.settle();

        let result = harness.set_stage(Q1, 10);

        if repeats {
            assert_eq!(result, Ok(()));
            assert_eq!(harness.events(), [stage_set(Q1, 10, &[])]);
        } else {
            assert_eq!(
                result,
                Err(StageError::AlreadyDone {
                    quest: qk(Q1),
                    stage: 10
                })
            );
            assert_eq!(harness.events(), []);
        }
    }
}

#[test]
fn a_stage_number_no_stage_can_have_is_out_of_range() {
    let mut harness = Harness::plain(vec![quest(Q1, 0)]);
    running(&mut harness, Q1);

    for stage in [-1, 70_000] {
        assert_eq!(
            harness.set_stage(Q1, stage),
            Err(StageError::StageOutOfRange {
                quest: qk(Q1),
                stage
            })
        );
    }
}

#[test]
fn a_stage_the_quest_does_not_define_is_refused() {
    let mut harness = Harness::plain(vec![with_stage(quest(Q1, 0), 10, 0, vec![])]);
    running(&mut harness, Q1);

    assert_eq!(
        harness.set_stage(Q1, 15),
        Err(StageError::UndefinedStage {
            quest: qk(Q1),
            stage: 15
        })
    );
    assert_eq!(harness.events(), []);
}

#[test]
fn a_stage_of_an_unknown_quest_is_an_error() {
    let mut harness = Harness::plain(vec![]);

    assert_eq!(
        harness.set_stage(Q1, 10),
        Err(StageError::UnknownQuest(qk(Q1)))
    );
}

#[test]
fn setting_a_stage_on_a_stopped_quest_starts_it_first() {
    let record = with_stage(with_stage(quest(Q1, 0), 5, STARTUP, vec![]), 10, 0, vec![]);
    let mut harness = Harness::plain(vec![record]);

    harness.set_stage(Q1, 10).unwrap();

    assert_eq!(
        harness.events(),
        [
            QuestEvent::Started {
                quest: qk(Q1),
                story: None
            },
            stage_set(Q1, 5, &[]),
            stage_set(Q1, 10, &[]),
        ]
    );
    assert!(harness.state(Q1).is_running());
}

#[test]
fn setting_a_startup_stage_on_a_stopped_quest_is_refused_when_the_start_sets_it() {
    let record = with_stage(quest(Q1, 0), 5, STARTUP, vec![]);
    let mut harness = Harness::plain(vec![record]);

    assert_eq!(
        harness.set_stage(Q1, 5),
        Err(StageError::AlreadyDone {
            quest: qk(Q1),
            stage: 5
        })
    );
    assert_eq!(harness.events(), []);
    assert!(!harness.state(Q1).is_running());
}

#[test]
fn a_stage_on_a_stopped_quest_whose_start_is_blocked_fails_and_changes_nothing() {
    let record = with_alias(
        with_stage(quest(Q1, 0), 10, 0, vec![]),
        1,
        AliasKind::Reference,
        0,
        AliasFill::Conditions,
    );
    let filler =
        ScriptedFiller::default().with(Q1, 1, FillOutcome::Deferred(DeferredFill::NotBuilt));
    let mut harness = Harness::new(vec![record], filler);

    let result = harness.set_stage(Q1, 10);

    assert_eq!(
        result,
        Err(StageError::StartFailed(StartError::AliasNotFilled {
            alias: ak(Q1, 1),
            cause: AliasFillCause::Deferred(DeferredFill::NotBuilt)
        }))
    );
    assert_eq!(harness.events(), []);
    assert_eq!(harness.notices(), []);
    assert_eq!(*harness.state(Q1), QuestState::default());
}

#[test]
fn a_condition_read_after_the_write_sees_the_new_stage_while_the_event_waits() {
    let record = with_stage(
        with_stage(quest(Q1, 0), 10, 0, vec![]),
        20,
        0,
        vec![entry(0, 0, vec![stage_done_is(Q1, 10, true)])],
    );
    let mut harness = Harness::plain(vec![record]);
    running(&mut harness, Q1);

    harness.set_stage(Q1, 10).unwrap();
    harness.set_stage(Q1, 20).unwrap();

    assert_eq!(
        harness.events(),
        [stage_set(Q1, 10, &[]), stage_set(Q1, 20, &[0])]
    );
}

#[test]
fn a_log_entry_reads_a_global_set_just_before() {
    let record = with_stage(
        quest(Q1, 0),
        10,
        0,
        vec![entry(0, 0, vec![global_is("TestCounter", 4.0)])],
    );
    let mut harness = Harness::plain(vec![record]);
    running(&mut harness, Q1);
    let Harness { globals, clock, .. } = &mut harness;
    globals.set(COUNTER, 4.0, clock).unwrap();

    harness.set_stage(Q1, 10).unwrap();

    assert_eq!(harness.events(), [stage_set(Q1, 10, &[0])]);
}

#[test]
fn completing_a_quest_reports_it_once_and_leaves_it_running() {
    let mut harness = Harness::plain(vec![quest(Q1, 0)]);
    running(&mut harness, Q1);

    for _ in 0..2 {
        harness
            .run(|system, world, scripts| system.complete_quest(&qk(Q1), world, scripts))
            .unwrap();
    }

    assert_eq!(
        harness.notices(),
        [QuestNotice::Completed { quest: qk(Q1) }]
    );
    assert!(harness.state(Q1).is_running());
    assert_eq!(
        harness.run(|system, world, scripts| system.complete_quest(&qk(Q2), world, scripts)),
        Err(QuestError::UnknownQuest(qk(Q2)))
    );
}

#[test]
fn a_stage_gives_a_log_notice_for_the_shown_entry_only_even_when_it_has_no_text() {
    let record = with_stage(
        with_stage(
            quest(Q1, 0),
            10,
            0,
            vec![
                entry(0, 0, vec![stage_done_is(Q1, 5, true)]),
                entry(1, 0, vec![]),
                entry(2, 0, vec![]),
            ],
        ),
        20,
        0,
        vec![entry(0, 0, vec![stage_done_is(Q1, 5, true)])],
    );
    let mut harness = Harness::plain(vec![record]);
    running(&mut harness, Q1);

    harness.set_stage(Q1, 10).unwrap();
    assert_eq!(harness.notices(), [log_updated(Q1, 10, 1)]);
    harness.set_stage(Q1, 20).unwrap();

    assert_eq!(harness.notices(), []);
    assert_eq!(harness.state(Q1).shown_entries.get(&10), Some(&1));
    assert_eq!(harness.state(Q1).shown_entries.get(&20), None);
}

#[test]
fn a_stage_without_log_entries_gives_no_log_notice() {
    let mut harness = Harness::plain(vec![with_stage(quest(Q1, 0), 10, 0, vec![])]);
    running(&mut harness, Q1);

    harness.set_stage(Q1, 10).unwrap();

    assert_eq!(harness.notices(), []);
}

#[test]
fn failing_a_quest_sets_the_flag_once_like_the_fail_flag_of_an_entry_and_leaves_it_running() {
    let by_entry = with_stage(
        quest(Q1, ALLOW_REPEATED_STAGES),
        10,
        0,
        vec![entry(0, FAILS, vec![])],
    );
    let mut stage_harness = Harness::plain(vec![by_entry]);
    running(&mut stage_harness, Q1);
    stage_harness.set_stage(Q1, 10).unwrap();
    let mut harness = Harness::plain(vec![quest(Q1, 0)]);
    running(&mut harness, Q1);

    for _ in 0..2 {
        harness
            .run(|system, world, scripts| system.fail_quest(&qk(Q1), world, scripts))
            .unwrap();
    }

    assert_eq!(harness.notices(), [QuestNotice::Failed { quest: qk(Q1) }]);
    let (by_command, by_entry) = (harness.state(Q1), stage_harness.state(Q1));
    assert_eq!(
        (
            by_command.failed,
            by_command.completed,
            by_command.is_running()
        ),
        (by_entry.failed, by_entry.completed, by_entry.is_running())
    );
}

#[test]
fn failing_an_unknown_quest_is_an_error_that_queues_nothing() {
    let mut harness = Harness::plain(vec![quest(Q1, 0)]);

    assert_eq!(
        harness.run(|system, world, scripts| system.fail_quest(&qk(Q2), world, scripts)),
        Err(QuestError::UnknownQuest(qk(Q2)))
    );
    assert_eq!(harness.notices(), []);
}

/// The order is what the code produces, not a measured vanilla order: see [`QuestNotice`].
#[test]
fn notices_come_out_in_the_order_the_operations_ran() {
    let record = with_stage(
        with_stage(
            with_objectives(quest(Q1, 0), &[10]),
            5,
            STARTUP,
            vec![entry(0, 0, vec![])],
        ),
        10,
        0,
        vec![entry(0, COMPLETES, vec![])],
    );
    let mut harness = Harness::plain(vec![record]);

    harness.start(Q1).unwrap();
    let after_start = harness.notices();
    harness.set_stage(Q1, 10).unwrap();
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
    let after_stage = harness.notices();

    assert_eq!(
        after_start,
        [
            QuestNotice::Started { quest: qk(Q1) },
            log_updated(Q1, 5, 0)
        ]
    );
    assert!(matches!(
        after_stage.as_slice(),
        [
            QuestNotice::LogUpdated { stage: 10, .. },
            QuestNotice::Completed { .. },
            QuestNotice::ObjectiveChanged { objective: 10, .. },
        ]
    ));
}
