use crate::sim::quests::errors::{ObjectiveError, QuestError};
use crate::sim::quests::events::{ObjectiveFlags, QuestNotice};
use crate::sim::quests::objectives::{ObjectiveChange, ObjectiveEnd};
use crate::sim::quests::test_support::*;

fn harness() -> Harness {
    let mut harness = Harness::plain(vec![with_objectives(quest(Q1, 0), &[10, 20, 30])]);
    harness.start(Q1).unwrap();
    harness.settle();
    harness
}

fn changed(objective: u16, state: ObjectiveFlags, forced: bool) -> QuestNotice {
    QuestNotice::ObjectiveChanged {
        quest: qk(Q1),
        objective,
        state,
        forced,
    }
}

const DISPLAYED: ObjectiveFlags = ObjectiveFlags {
    displayed: true,
    completed: false,
    failed: false,
};

fn show(force: bool) -> ObjectiveChange {
    ObjectiveChange::Displayed { value: true, force }
}

#[test]
fn a_write_reports_the_objective_only_when_its_flags_change() {
    let mut harness = harness();

    harness
        .system
        .set_objective(&qk(Q1), 10, show(false))
        .unwrap();
    harness
        .system
        .set_objective(&qk(Q1), 10, show(false))
        .unwrap();

    assert_eq!(harness.notices(), [changed(10, DISPLAYED, false)]);
    assert_eq!(harness.system.objective_flags(&qk(Q1), 10), Ok(DISPLAYED));
    assert_eq!(harness.events(), []);
}

#[test]
fn a_forced_display_reports_a_displayed_objective_again() {
    let mut harness = harness();
    harness
        .system
        .set_objective(&qk(Q1), 10, show(false))
        .unwrap();
    harness.settle();

    harness
        .system
        .set_objective(&qk(Q1), 10, show(true))
        .unwrap();

    assert_eq!(harness.notices(), [changed(10, DISPLAYED, true)]);
}

#[test]
fn completing_an_objective_does_not_display_it() {
    let mut harness = harness();

    harness
        .system
        .set_objective(&qk(Q1), 20, ObjectiveChange::Completed(true))
        .unwrap();

    let completed = ObjectiveFlags {
        completed: true,
        ..ObjectiveFlags::default()
    };
    assert_eq!(harness.notices(), [changed(20, completed, false)]);
}

#[test]
fn an_objective_the_quest_does_not_define_is_refused_for_writes_and_reads_as_unset() {
    let mut harness = harness();

    for objective in [15, -1, 70_000] {
        assert_eq!(
            harness
                .system
                .set_objective(&qk(Q1), objective, ObjectiveChange::Failed(true)),
            Err(ObjectiveError::UndefinedObjective {
                quest: qk(Q1),
                objective
            })
        );
        assert_eq!(
            harness.system.objective_flags(&qk(Q1), objective),
            Ok(ObjectiveFlags::default())
        );
    }
    assert_eq!(harness.notices(), []);
}

#[test]
fn objective_writes_work_on_a_stopped_quest() {
    let mut harness = harness();
    harness.stop(Q1);

    assert_eq!(
        harness.system.set_objective(&qk(Q1), 10, show(false)),
        Ok(())
    );
}

#[test]
fn has_objective_answers_from_the_record() {
    let harness = harness();

    assert_eq!(harness.system.has_objective(&qk(Q1), 20), Ok(true));
    assert_eq!(harness.system.has_objective(&qk(Q1), 25), Ok(false));
    assert_eq!(
        harness.system.has_objective(&qk(Q2), 20),
        Err(QuestError::UnknownQuest(qk(Q2)))
    );
}

#[test]
fn completing_all_objectives_ends_only_the_displayed_open_ones_in_ascending_order() {
    let mut harness = harness();
    for objective in [30, 10, 20] {
        harness
            .system
            .set_objective(&qk(Q1), objective, show(false))
            .unwrap();
    }
    harness
        .system
        .set_objective(&qk(Q1), 20, ObjectiveChange::Failed(true))
        .unwrap();
    harness.settle();

    harness
        .system
        .end_all_objectives(&qk(Q1), ObjectiveEnd::Complete)
        .unwrap();

    let done = ObjectiveFlags {
        completed: true,
        ..DISPLAYED
    };
    assert_eq!(
        harness.notices(),
        [changed(10, done, false), changed(30, done, false)]
    );
}

#[test]
fn failing_all_objectives_fails_the_displayed_open_ones() {
    let mut harness = harness();
    harness
        .system
        .set_objective(&qk(Q1), 10, show(false))
        .unwrap();
    harness.settle();

    harness
        .system
        .end_all_objectives(&qk(Q1), ObjectiveEnd::Fail)
        .unwrap();

    let failed = ObjectiveFlags {
        failed: true,
        ..DISPLAYED
    };
    assert_eq!(harness.notices(), [changed(10, failed, false)]);
}
