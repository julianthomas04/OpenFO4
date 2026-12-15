//! Attacks on the create-reference alias fill: the counter across a reset, what holds a created
//! reference after its quest stops, conditions on the created reference itself, an anchor that
//! is deferred, and a closest search anchored on a created reference.
//!
//! Tests marked `#[ignore]` state the contract the fill should keep and break today; the reason
//! names the finding in `quests_attack-p9.md`.

use super::fill::{OTHER_NPC, STATIC, decisions, is_id, placed, with_conditions, world};
use crate::assets::db::quest_world::PlacedReferenceRow;
use crate::assets::db::quests::{AliasFill, Quest};
use crate::sim::quests::errors::{DeferredFill, ResetOutcome};
use crate::sim::quests::facts::RefTypes;
use crate::sim::quests::fill::FillOutcome;
use crate::sim::quests::keys::{AliasKind, RefKey};
use crate::sim::quests::state::AliasContent;
use crate::sim::quests::test_support::*;

const FIRST: &str = "FF000001";
const SECOND: &str = "FF000002";
const R3: &str = "000903:Test.esm";
const MATCHING_REF_CLOSEST: u32 = 0x2000;

fn at(key: &str, base: &str, position: [f64; 3]) -> PlacedReferenceRow {
    PlacedReferenceRow {
        position,
        ..placed(key, base)
    }
}

fn create_at(anchor: u32) -> AliasFill {
    AliasFill::Create {
        object: STATIC.into(),
        alias: anchor,
        mode: 0,
        level: 0,
    }
}

/// `R1` is forced into alias 1; alias 2 creates a static at it.
fn creating() -> Quest {
    let record = with_alias(
        quest(Q1, 0),
        1,
        AliasKind::Reference,
        0,
        AliasFill::Forced {
            reference: R1.into(),
        },
    );
    with_alias(record, 2, AliasKind::Reference, 0, create_at(1))
}

fn harness_in(quests: Vec<Quest>, references: Vec<PlacedReferenceRow>) -> Harness {
    Harness::with_data(quests, world(references), RefTypes::default())
}

fn harness(quests: Vec<Quest>) -> Harness {
    harness_in(quests, vec![at(R1, OTHER_NPC, [10.0, 20.0, 30.0])])
}

fn created_keys(harness: &Harness) -> Vec<RefKey> {
    harness
        .world
        .created()
        .all()
        .into_iter()
        .map(|created| created.key)
        .collect()
}

#[test]
fn a_reset_of_a_running_quest_deletes_its_reference_and_the_restart_takes_the_next_key() {
    let mut harness = harness(vec![creating()]);
    harness.start(Q1).unwrap();

    let outcome = harness
        .run(|system, world, scripts| system.reset(&qk(Q1), world, scripts))
        .unwrap();

    assert!(matches!(outcome, ResetOutcome::Restarted));
    assert_eq!(created_keys(&harness), [RefKey::new(SECOND)]);
    assert_eq!(harness.world.known_reference(FIRST), None);
    assert_eq!(
        harness.state(Q1).aliases.get(&2),
        Some(&AliasContent::Ref(object_ref(SECOND)))
    );
}

#[test]
#[ignore = "F1: the last holder of a created reference whose quest stopped never deletes it"]
fn a_created_reference_held_after_its_quest_stopped_is_deleted_when_the_last_holder_stops() {
    let holder = with_alias(
        quest(Q2, 0),
        1,
        AliasKind::Reference,
        0,
        AliasFill::External {
            quest: Q1.into(),
            alias: 2,
        },
    );
    let mut harness = harness(vec![creating(), holder]);
    harness.start(Q1).unwrap();
    harness.start(Q2).unwrap();
    harness.stop(Q1);
    assert!(harness.world.known_reference(FIRST).is_some());

    harness.stop(Q2);

    assert_eq!(created_keys(&harness), []);
}

#[test]
#[ignore = "F2: conditions run before the reference is registered, so the world facts do not know it"]
fn a_condition_on_the_created_reference_is_answered_for_the_reference_it_creates() {
    let record = with_conditions(creating(), 2, vec![is_id(STATIC)]);
    let mut harness = harness(vec![record]);

    harness.start(Q1).unwrap();

    assert_eq!(created_keys(&harness), [RefKey::new(FIRST)]);
}

#[test]
#[ignore = "F3: a deferred anchor reads as an empty source"]
fn a_create_anchored_on_a_deferred_alias_is_deferred_for_the_same_reason() {
    let record = with_alias(
        quest(Q1, 0),
        1,
        AliasKind::Reference,
        0,
        AliasFill::NearAlias {
            alias: 0,
            near_type: None,
        },
    );
    let record = with_alias(record, 2, AliasKind::Reference, 0, create_at(1));
    let mut harness = harness(vec![record]);

    assert_eq!(
        decisions(&mut harness, Q1)[&2],
        FillOutcome::Deferred(DeferredFill::NearAlias)
    );
}

#[test]
#[ignore = "F4: the closest search reads placed references only"]
fn a_closest_search_anchored_on_a_created_reference_takes_the_candidate_nearest_to_it() {
    let mut record = with_alias(
        creating(),
        3,
        AliasKind::Reference,
        MATCHING_REF_CLOSEST,
        AliasFill::Conditions,
    );
    record.aliases.get_mut(&3).unwrap().closest_to_alias = Some(2);
    let record = with_conditions(record, 3, vec![is_id(STATIC)]);
    let mut harness = harness_in(
        vec![record],
        vec![
            at(R1, OTHER_NPC, [10.0, 20.0, 30.0]),
            at(R2, STATIC, [1000.0, 0.0, 0.0]),
            at(R3, STATIC, [12.0, 20.0, 30.0]),
        ],
    );

    assert_eq!(
        decisions(&mut harness, Q1)[&3],
        FillOutcome::Filled(AliasContent::Ref(object_ref(R3)))
    );
}
