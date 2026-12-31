//! Event order within one operation, and operations a consumer runs while handling drained
//! events.

use crate::assets::db::quests::{AliasFill, Quest};
use crate::sim::quests::errors::ResetOutcome;
use crate::sim::quests::events::{AliasTarget, QuestEvent, QuestNotice};
use crate::sim::quests::fill::FillOutcome;
use crate::sim::quests::keys::{AliasKind, ScriptObject};
use crate::sim::quests::state::AliasContent;
use crate::sim::quests::test_support::*;

fn started(quest: &str) -> QuestEvent {
    QuestEvent::Started {
        quest: qk(quest),
        story: None,
    }
}

fn stopped(quest: &str) -> QuestEvent {
    QuestEvent::Stopped { quest: qk(quest) }
}

fn stage_set(quest: &str, stage: u16, entries: &[u32]) -> QuestEvent {
    QuestEvent::StageSet {
        quest: qk(quest),
        stage,
        entries: entries.to_vec(),
        startup: false,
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

/// Alias 9 comes first in the record, then the collection 4, then alias 2: record order differs
/// from id order. Two startup stages and two shutdown stages, each defined out of order.
fn record_order_quest() -> Quest {
    let record = with_alias(
        quest(Q1, START_GAME_ENABLED),
        9,
        AliasKind::Reference,
        0,
        AliasFill::Conditions,
    );
    let record = with_alias(record, 4, AliasKind::Collection, 0, AliasFill::Conditions);
    let record = with_alias(record, 2, AliasKind::Reference, 0, AliasFill::Conditions);
    let record = with_stage(record, 20, STARTUP, vec![]);
    let record = with_stage(record, 5, STARTUP, vec![]);
    let record = with_stage(record, 900, SHUTDOWN, vec![]);
    with_stage(record, 100, SHUTDOWN, vec![])
}

fn record_order_filler() -> ScriptedFiller {
    ScriptedFiller::default()
        .with(Q1, 9, filled_ref(R1))
        .with(
            Q1,
            4,
            FillOutcome::Filled(AliasContent::Collection(vec![
                object_ref(R3),
                object_ref(R2),
            ])),
        )
        .with(Q1, 2, filled_ref("000904:Test.esm"))
}

#[test]
fn a_start_fills_in_record_order_not_id_order_with_one_event_per_collection_element() {
    let mut harness = Harness::new(vec![record_order_quest()], record_order_filler());

    harness.start(Q1).unwrap();

    assert_eq!(
        harness.events(),
        [
            filled(Q1, 9, R1),
            filled(Q1, 4, R3),
            filled(Q1, 4, R2),
            filled(Q1, 2, "000904:Test.esm"),
            started(Q1),
            startup_stage_set(Q1, 5, &[]),
            startup_stage_set(Q1, 20, &[]),
        ]
    );
}

#[test]
fn a_stop_runs_shutdown_stages_ascending_then_clears_in_record_order_then_reports_the_stop() {
    let mut harness = Harness::new(vec![record_order_quest()], record_order_filler());
    harness.start(Q1).unwrap();
    harness.settle();

    harness.stop(Q1);

    assert_eq!(
        harness.events(),
        [
            stage_set(Q1, 100, &[]),
            stage_set(Q1, 900, &[]),
            cleared(Q1, 9, R1),
            cleared(Q1, 4, R3),
            cleared(Q1, 4, R2),
            cleared(Q1, 2, "000904:Test.esm"),
            stopped(Q1),
        ]
    );
}

#[test]
fn the_script_object_listing_keeps_alias_id_order_whatever_the_record_order() {
    let harness = Harness::plain(vec![record_order_quest()]);

    let listed: Vec<ScriptObject> = harness
        .system
        .script_objects()
        .map(|entry| entry.object)
        .collect();

    assert_eq!(
        listed,
        [
            ScriptObject::Quest(qk(Q1)),
            ScriptObject::Alias {
                key: ak(Q1, 2),
                kind: AliasKind::Reference
            },
            ScriptObject::Alias {
                key: ak(Q1, 4),
                kind: AliasKind::Collection
            },
            ScriptObject::Alias {
                key: ak(Q1, 9),
                kind: AliasKind::Reference
            },
        ]
    );
}

#[test]
fn a_reset_of_a_running_quest_gives_the_full_stop_sequence_then_reset_then_the_full_start_sequence()
{
    let mut harness = Harness::new(vec![record_order_quest()], record_order_filler());
    harness.start(Q1).unwrap();
    harness.settle();

    let outcome = harness.run(|system, world, scripts| system.reset(&qk(Q1), world, scripts));

    assert_eq!(outcome, Ok(ResetOutcome::Restarted));
    assert_eq!(
        harness.events(),
        [
            stage_set(Q1, 100, &[]),
            stage_set(Q1, 900, &[]),
            cleared(Q1, 9, R1),
            cleared(Q1, 4, R3),
            cleared(Q1, 4, R2),
            cleared(Q1, 2, "000904:Test.esm"),
            stopped(Q1),
            QuestEvent::Reset { quest: qk(Q1) },
            filled(Q1, 9, R1),
            filled(Q1, 4, R3),
            filled(Q1, 4, R2),
            filled(Q1, 2, "000904:Test.esm"),
            started(Q1),
            startup_stage_set(Q1, 5, &[]),
            startup_stage_set(Q1, 20, &[]),
        ]
    );
}

#[test]
fn a_stage_set_on_a_stopped_quest_gives_the_start_sequence_then_the_stage_sequence() {
    let record = with_stage(
        with_stage(quest(Q1, 0), 5, STARTUP, vec![]),
        10,
        0,
        vec![entry(0, COMPLETES, vec![])],
    );
    let mut harness = Harness::plain(vec![record]);

    harness.set_stage(Q1, 10).unwrap();

    assert_eq!(
        harness.events(),
        [
            started(Q1),
            startup_stage_set(Q1, 5, &[]),
            stage_set(Q1, 10, &[0])
        ]
    );
    assert_eq!(
        harness.notices(),
        [
            QuestNotice::Started { quest: qk(Q1) },
            log_updated(Q1, 10, 0),
            QuestNotice::Completed { quest: qk(Q1) },
        ]
    );
}

#[test]
fn a_startup_stage_set_on_a_stopped_quest_with_repeated_stages_runs_twice() {
    let record = with_stage(quest(Q1, ALLOW_REPEATED_STAGES), 5, STARTUP, vec![]);
    let mut harness = Harness::plain(vec![record]);

    harness.set_stage(Q1, 5).unwrap();

    assert_eq!(
        harness.events(),
        [
            started(Q1),
            startup_stage_set(Q1, 5, &[]),
            stage_set(Q1, 5, &[])
        ]
    );
}

#[test]
fn a_completing_startup_stage_reports_the_start_notice_before_the_completion() {
    let record = with_stage(quest(Q1, 0), 5, STARTUP, vec![entry(0, COMPLETES, vec![])]);
    let mut harness = Harness::plain(vec![record]);

    harness.start(Q1).unwrap();

    assert_eq!(
        harness.notices(),
        [
            QuestNotice::Started { quest: qk(Q1) },
            log_updated(Q1, 5, 0),
            QuestNotice::Completed { quest: qk(Q1) },
        ]
    );
    assert!(harness.state(Q1).completed);
}

#[test]
fn operations_run_while_handling_drained_events_continue_the_numbering_after_them() {
    let record = with_alias(
        with_stage(quest(Q1, 0), 10, 0, vec![]),
        1,
        AliasKind::Reference,
        0,
        AliasFill::Conditions,
    );
    let mut harness = Harness::new(
        vec![record],
        ScriptedFiller::default().with(Q1, 1, filled_ref(R1)),
    );
    harness.start(Q1).unwrap();
    let first = harness.system.sink_mut().drain_script_events();

    // A handler of the drained `Started` sets a stage and stops the quest before the next drain.
    let mark = harness.system.sink().next_seq();
    harness.set_stage(Q1, 10).unwrap();
    harness.stop(Q1);
    let second = harness.system.sink_mut().drain_script_events();

    let first_seqs: Vec<u64> = first.iter().map(|record| record.seq).collect();
    assert_eq!(first_seqs, [0, 1]);
    assert_eq!(mark, 2);
    let second_seqs: Vec<u64> = second.iter().map(|record| record.seq).collect();
    assert_eq!(second_seqs, [2, 3, 4]);
    assert_eq!(first[0].event, filled(Q1, 1, R1));
    let second_events: Vec<QuestEvent> = second.into_iter().map(|record| record.event).collect();
    assert_eq!(
        second_events,
        [stage_set(Q1, 10, &[]), cleared(Q1, 1, R1), stopped(Q1)]
    );
}

#[test]
fn payloads_keep_the_state_of_queue_time_after_the_state_moved_on() {
    let record = with_alias(
        quest(Q1, 0),
        1,
        AliasKind::Reference,
        0,
        AliasFill::Conditions,
    );
    let mut harness = Harness::plain(vec![record]);
    harness.start(Q1).unwrap();
    harness.settle();

    harness
        .system
        .force_ref_to(&ak(Q1, 1), &object_ref(R1))
        .unwrap();
    harness.system.clear_reference(&ak(Q1, 1)).unwrap();
    harness.stop(Q1);
    harness.start(Q1).unwrap();

    assert_eq!(
        harness.events(),
        [
            filled(Q1, 1, R1),
            cleared(Q1, 1, R1),
            stopped(Q1),
            started(Q1),
        ]
    );
    assert_eq!(harness.system.reference(&ak(Q1, 1)), Ok(None));
}

#[test]
fn reinstalling_the_catalog_keeps_the_sequence_numbers_counting() {
    let mut harness = Harness::plain(vec![quest(Q1, 0)]);
    harness.start(Q1).unwrap();
    harness.settle();

    harness.system.install(catalog(vec![quest(Q1, 0)]));
    harness.start(Q1).unwrap();

    let records = harness.system.sink_mut().drain_script_events();
    let seqs: Vec<u64> = records.iter().map(|record| record.seq).collect();
    assert_eq!(seqs, [1]);
}
