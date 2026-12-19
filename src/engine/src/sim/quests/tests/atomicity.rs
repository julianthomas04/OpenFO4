//! An `Err` means nothing changed and nothing was queued.

use crate::assets::db::quests::AliasFill;
use crate::sim::quests::errors::DeferredFill;
use crate::sim::quests::fill::FillOutcome;
use crate::sim::quests::keys::{AliasKind, LocationKey, RefKey};
use crate::sim::quests::objectives::{ObjectiveChange, ObjectiveEnd};
use crate::sim::quests::test_support::*;
use crate::sim::quests::{QuestSystem, ScriptContext, WorldInputs};

/// Q1 runs with a reference and a collection alias filled; Q2 is stopped and cannot start; Q3 is
/// run-once and ran.
fn harness() -> Harness {
    let running = with_alias(
        with_alias(
            with_objectives(
                with_stage(quest(Q1, 0), 10, 0, vec![entry(0, COMPLETES, vec![])]),
                &[1],
            ),
            1,
            AliasKind::Reference,
            RESERVES,
            AliasFill::Conditions,
        ),
        2,
        AliasKind::Collection,
        0,
        AliasFill::Conditions,
    );
    let blocked = with_alias(
        with_stage(quest(Q2, 0), 10, 0, vec![]),
        1,
        AliasKind::Reference,
        0,
        AliasFill::Conditions,
    );
    let filler = ScriptedFiller::default().with(Q1, 1, filled_ref(R1)).with(
        Q2,
        1,
        FillOutcome::Deferred(DeferredFill::NotBuilt),
    );
    let mut harness = Harness::new(vec![running, blocked, quest(Q3, RUN_ONCE)], filler);
    harness.start(Q1).unwrap();
    harness.set_stage(Q1, 10).unwrap();
    harness
        .system
        .collection_add(&ak(Q1, 2), &object_ref(R2))
        .unwrap();
    harness.start(Q3).unwrap();
    harness.stop(Q3);
    harness
}

type Call = fn(&mut QuestSystem, &WorldInputs<'_>, &ScriptContext<'_>) -> bool;

#[test]
fn every_failing_call_leaves_the_state_and_both_queues_unchanged() {
    let calls: [(&str, Call); 22] = [
        ("start unknown", |s, w, c| {
            s.start(&qk("FFFFFF:Test.esm"), None, w, c).is_err()
        }),
        ("start blocked", |s, w, c| {
            s.start(&qk(Q2), None, w, c).is_err()
        }),
        ("start run-once", |s, w, c| {
            s.start(&qk(Q3), None, w, c).is_err()
        }),
        ("stop unknown", |s, w, c| {
            s.stop(&qk("FFFFFF:Test.esm"), w, c).is_err()
        }),
        ("reset unknown", |s, w, c| {
            s.reset(&qk("FFFFFF:Test.esm"), w, c).is_err()
        }),
        ("stage out of range", |s, w, c| {
            s.set_stage(&qk(Q1), -5, w, c).is_err()
        }),
        ("stage undefined", |s, w, c| {
            s.set_stage(&qk(Q1), 11, w, c).is_err()
        }),
        ("stage done", |s, w, c| {
            s.set_stage(&qk(Q1), 10, w, c).is_err()
        }),
        ("stage with blocked start", |s, w, c| {
            s.set_stage(&qk(Q2), 10, w, c).is_err()
        }),
        ("complete unknown", |s, w, c| {
            s.complete_quest(&qk("FFFFFF:Test.esm"), w, c).is_err()
        }),
        ("objective undefined", |s, _, _| {
            s.set_objective(&qk(Q1), 9, ObjectiveChange::Completed(true))
                .is_err()
        }),
        ("all objectives unknown", |s, _, _| {
            s.end_all_objectives(&qk("FFFFFF:Test.esm"), ObjectiveEnd::Fail)
                .is_err()
        }),
        ("instance global unknown", |s, w, _| {
            s.update_instance_global(&qk(Q1), "FFFFFF:Test.esm", w)
                .is_err()
        }),
        ("set active unknown", |s, _, _| {
            s.set_active(&qk("FFFFFF:Test.esm"), true).is_err()
        }),
        ("force wrong kind", |s, _, _| {
            s.force_ref_to(&ak(Q1, 2), &object_ref(R3)).is_err()
        }),
        ("force stopped", |s, _, _| {
            s.force_ref_to(&ak(Q2, 1), &object_ref(R3)).is_err()
        }),
        ("force unknown alias", |s, _, _| {
            s.force_ref_to(&ak(Q1, 7), &object_ref(R3)).is_err()
        }),
        ("clear wrong kind", |s, _, _| {
            s.clear_reference(&ak(Q1, 2)).is_err()
        }),
        ("location wrong kind", |s, _, _| {
            s.force_location_to(&ak(Q1, 1), &LocationKey::new(L1))
                .is_err()
        }),
        ("add wrong kind", |s, _, _| {
            s.collection_add(&ak(Q1, 1), &object_ref(R3)).is_err()
        }),
        ("remove all wrong kind", |s, _, _| {
            s.collection_remove_all(&ak(Q1, 1)).is_err()
        }),
        ("apply wrong kind", |s, _, _| {
            s.apply_to_ref(&ak(Q1, 2), &RefKey::new(R3)).is_err()
        }),
    ];
    for (name, call) in calls {
        let mut harness = harness();
        let system = &harness.system;
        let before = (
            system.states.clone(),
            system.reservations.clone(),
            system.effects.clone(),
            system.sink.clone(),
        );

        assert!(harness.run(call), "{name} did not fail");

        let system = &harness.system;
        let after = (
            system.states.clone(),
            system.reservations.clone(),
            system.effects.clone(),
            system.sink.clone(),
        );
        assert!(
            before == after,
            "{name} changed the state or queued something"
        );
    }
}
