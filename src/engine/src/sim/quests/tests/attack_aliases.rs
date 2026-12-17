//! Alias writes with duplicates, gaps, retyped references and stopped quests.

use crate::assets::db::quests::{AliasFill, Quest};
use crate::sim::quests::errors::AliasError;
use crate::sim::quests::events::{AliasTarget, QuestEvent};
use crate::sim::quests::keys::{AliasKind, RefKey, RefScriptType};
use crate::sim::quests::test_support::*;

const REFERENCE: u32 = 1;
const COLLECTION: u32 = 2;
const R4: &str = "000904:Test.esm";

fn aliased_quest(form_key: &str) -> Quest {
    with_alias(
        with_alias(
            quest(form_key, 0),
            REFERENCE,
            AliasKind::Reference,
            RESERVES,
            AliasFill::Conditions,
        ),
        COLLECTION,
        AliasKind::Collection,
        RESERVES,
        AliasFill::Conditions,
    )
}

fn running() -> Harness {
    let mut harness = Harness::plain(vec![aliased_quest(Q1), aliased_quest(Q2)]);
    harness.start(Q1).unwrap();
    harness.settle();
    harness
}

fn held_keys(harness: &Harness) -> Vec<String> {
    harness
        .system
        .collection(&ak(Q1, COLLECTION))
        .unwrap()
        .iter()
        .map(|reference| reference.key.as_str().to_owned())
        .collect()
}

#[test]
fn forcing_the_held_reference_with_another_type_hands_back_the_type_given_last() {
    let mut harness = running();
    let alias = ak(Q1, REFERENCE);
    harness
        .system
        .force_ref_to(&alias, &object_ref(R1))
        .unwrap();

    harness.system.force_ref_to(&alias, &actor_ref(R1)).unwrap();

    assert_eq!(harness.system.reference(&alias), Ok(Some(actor_ref(R1))));
}

#[test]
fn adding_a_held_reference_with_another_type_hands_back_the_type_given_last() {
    let mut harness = running();
    let alias = ak(Q1, COLLECTION);
    harness
        .system
        .collection_add(&alias, &object_ref(R1))
        .unwrap();

    harness
        .system
        .collection_add(&alias, &actor_ref(R1))
        .unwrap();

    assert_eq!(harness.system.collection_at(&alias, 0), Ok(actor_ref(R1)));
}

#[test]
fn a_reference_added_again_after_its_removal_goes_to_the_end_and_indices_follow() {
    let mut harness = running();
    let alias = ak(Q1, COLLECTION);
    for reference in [R1, R2, R3] {
        harness
            .system
            .collection_add(&alias, &object_ref(reference))
            .unwrap();
    }

    harness
        .system
        .collection_remove(&alias, &RefKey::new(R2))
        .unwrap();
    harness
        .system
        .collection_add(&alias, &object_ref(R2))
        .unwrap();
    harness
        .system
        .collection_add(&alias, &object_ref(R1))
        .unwrap();

    assert_eq!(held_keys(&harness), [R1, R3, R2]);
    assert_eq!(
        harness.system.collection_find(&alias, &RefKey::new(R2)),
        Ok(Some(2))
    );
    assert_eq!(
        harness.system.collection_find(&alias, &RefKey::new(R4)),
        Ok(None)
    );
}

#[test]
fn indices_outside_the_collection_are_errors_naming_the_count() {
    let mut harness = running();
    let alias = ak(Q1, COLLECTION);
    for reference in [R1, R2] {
        harness
            .system
            .collection_add(&alias, &object_ref(reference))
            .unwrap();
    }

    for index in [-1, 2, i32::MAX, i32::MIN] {
        assert_eq!(
            harness.system.collection_at(&alias, index),
            Err(AliasError::IndexOutOfRange {
                alias: alias.clone(),
                index,
                count: 2
            }),
            "index {index}"
        );
    }
}

#[test]
fn an_empty_collection_reads_as_empty_and_removing_from_it_reports_nothing() {
    let mut harness = running();
    let alias = ak(Q1, COLLECTION);

    harness.system.collection_remove_all(&alias).unwrap();
    harness
        .system
        .collection_remove(&alias, &RefKey::new(R1))
        .unwrap();

    assert_eq!(harness.system.collection(&alias).map(<[_]>::len), Ok(0));
    assert_eq!(
        harness.system.collection_at(&alias, 0),
        Err(AliasError::IndexOutOfRange {
            alias: alias.clone(),
            index: 0,
            count: 0
        })
    );
    assert_eq!(harness.events(), []);
}

#[test]
fn adding_to_a_collection_of_a_stopped_quest_is_refused_and_changes_nothing() {
    let mut harness = running();
    let alias = ak(Q2, COLLECTION);

    let result = harness.system.collection_add(&alias, &object_ref(R1));

    assert_eq!(result, Err(AliasError::NotRunning(alias.clone())));
    assert_eq!(harness.system.collection(&alias).map(<[_]>::len), Ok(0));
    assert_eq!(harness.events(), []);
}

#[test]
fn clearing_and_removing_on_a_stopped_quest_succeed_without_events() {
    let mut harness = running();

    harness.system.clear_reference(&ak(Q2, REFERENCE)).unwrap();
    harness
        .system
        .collection_remove(&ak(Q2, COLLECTION), &RefKey::new(R1))
        .unwrap();
    harness
        .system
        .collection_remove_all(&ak(Q2, COLLECTION))
        .unwrap();

    assert_eq!(harness.events(), []);
}

#[test]
fn a_reference_held_by_a_reference_alias_and_a_collection_is_listed_by_both() {
    let mut harness = running();
    harness
        .system
        .force_ref_to(&ak(Q1, REFERENCE), &object_ref(R1))
        .unwrap();
    harness
        .system
        .collection_add(&ak(Q1, COLLECTION), &object_ref(R1))
        .unwrap();

    assert_eq!(
        harness.system.aliases_holding(&RefKey::new(R1)),
        [
            (ak(Q1, REFERENCE), AliasKind::Reference),
            (ak(Q1, COLLECTION), AliasKind::Collection),
        ]
    );
}

#[test]
fn removing_one_reference_releases_only_its_reservation() {
    let mut harness = running();
    let alias = ak(Q1, COLLECTION);
    for reference in [R1, R2] {
        harness
            .system
            .collection_add(&alias, &object_ref(reference))
            .unwrap();
    }

    harness
        .system
        .collection_remove(&alias, &RefKey::new(R1))
        .unwrap();

    assert_eq!(harness.system.reservations.holder(&RefKey::new(R1)), None);
    assert_eq!(
        harness.system.reservations.holder(&RefKey::new(R2)),
        Some(&alias)
    );
    assert_eq!(
        harness.events(),
        [
            QuestEvent::AliasFilled {
                alias: alias.clone(),
                target: AliasTarget::Ref(object_ref(R1))
            },
            QuestEvent::AliasFilled {
                alias: alias.clone(),
                target: AliasTarget::Ref(object_ref(R2))
            },
            QuestEvent::AliasCleared {
                alias,
                target: AliasTarget::Ref(object_ref(R1))
            },
        ]
    );
}

#[test]
fn a_forced_reference_keeps_its_type_in_the_reference_type_lookup() {
    let mut harness = running();
    harness
        .system
        .force_ref_to(&ak(Q1, REFERENCE), &actor_ref(R4))
        .unwrap();

    assert_eq!(
        harness
            .system
            .ref_script_type(&RefKey::new(R4), &harness.facts),
        Some(RefScriptType::Actor)
    );
    harness.stop(Q1);
    assert_eq!(
        harness
            .system
            .ref_script_type(&RefKey::new(R4), &harness.facts),
        None
    );
}
