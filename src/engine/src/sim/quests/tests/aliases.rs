use crate::assets::db::quests::{AliasFill, Quest};
use crate::sim::quests::errors::AliasError;
use crate::sim::quests::events::{AliasTarget, QuestEvent};
use crate::sim::quests::keys::{AliasKey, AliasKind, LocationKey, RefKey};
use crate::sim::quests::test_support::*;

const REFERENCE: u32 = 1;
const LOCATION: u32 = 2;
const COLLECTION: u32 = 3;

fn aliased_quest(form_key: &str, reference_flags: u32) -> Quest {
    let quest = with_alias(
        quest(form_key, 0),
        REFERENCE,
        AliasKind::Reference,
        reference_flags,
        AliasFill::Conditions,
    );
    let quest = with_alias(
        quest,
        LOCATION,
        AliasKind::Location,
        0,
        AliasFill::Conditions,
    );
    with_alias(
        quest,
        COLLECTION,
        AliasKind::Collection,
        RESERVES,
        AliasFill::Conditions,
    )
}

fn running() -> Harness {
    let mut harness = Harness::plain(vec![
        aliased_quest(Q1, RESERVES),
        aliased_quest(Q2, RESERVES),
    ]);
    harness.start(Q1).unwrap();
    harness.start(Q2).unwrap();
    harness.settle();
    harness
}

fn filled(alias: AliasKey, reference: &str) -> QuestEvent {
    QuestEvent::AliasFilled {
        alias,
        target: AliasTarget::Ref(object_ref(reference)),
    }
}

fn cleared(alias: AliasKey, reference: &str) -> QuestEvent {
    QuestEvent::AliasCleared {
        alias,
        target: AliasTarget::Ref(object_ref(reference)),
    }
}

#[test]
fn every_alias_function_rejects_an_alias_of_another_kind_naming_both_kinds() {
    let mut harness = running();
    let wrong = |alias_id, expected, actual| {
        Err(AliasError::WrongKind {
            alias: ak(Q1, alias_id),
            expected,
            actual,
        })
    };
    let reference = AliasKind::Reference;
    let location = AliasKind::Location;
    let collection = AliasKind::Collection;
    let system = &mut harness.system;
    let loc = LocationKey::new(L1);
    let r1 = RefKey::new(R1);

    assert_eq!(
        system.reference(&ak(Q1, LOCATION)).map(|_| ()),
        wrong(LOCATION, reference, location)
    );
    assert_eq!(
        system.force_ref_to(&ak(Q1, COLLECTION), &object_ref(R1)),
        wrong(COLLECTION, reference, collection)
    );
    assert_eq!(
        system.clear_reference(&ak(Q1, LOCATION)),
        wrong(LOCATION, reference, location)
    );
    assert_eq!(
        system.apply_to_ref(&ak(Q1, LOCATION), &r1),
        wrong(LOCATION, reference, location)
    );
    assert_eq!(
        system.remove_from_ref(&ak(Q1, LOCATION), &r1),
        wrong(LOCATION, reference, location)
    );
    assert_eq!(
        system.location(&ak(Q1, REFERENCE)).map(|_| ()),
        wrong(REFERENCE, location, reference)
    );
    assert_eq!(
        system.force_location_to(&ak(Q1, COLLECTION), &loc),
        wrong(COLLECTION, location, collection)
    );
    assert_eq!(
        system.clear_location(&ak(Q1, REFERENCE)),
        wrong(REFERENCE, location, reference)
    );
    assert_eq!(
        system.collection(&ak(Q1, REFERENCE)).map(|_| ()),
        wrong(REFERENCE, collection, reference)
    );
    assert_eq!(
        system.collection_at(&ak(Q1, LOCATION), 0).map(|_| ()),
        wrong(LOCATION, collection, location)
    );
    assert_eq!(
        system.collection_find(&ak(Q1, REFERENCE), &r1).map(|_| ()),
        wrong(REFERENCE, collection, reference)
    );
    assert_eq!(
        system.collection_add(&ak(Q1, REFERENCE), &object_ref(R1)),
        wrong(REFERENCE, collection, reference)
    );
    assert_eq!(
        system.collection_remove(&ak(Q1, LOCATION), &r1),
        wrong(LOCATION, collection, location)
    );
    assert_eq!(
        system.collection_remove_all(&ak(Q1, REFERENCE)),
        wrong(REFERENCE, collection, reference)
    );
    assert_eq!(harness.events(), []);
}

#[test]
fn unknown_quests_and_aliases_are_named_in_the_error() {
    let harness = running();

    assert_eq!(
        harness.system.reference(&ak(Q3, REFERENCE)),
        Err(AliasError::UnknownQuest(qk(Q3)))
    );
    assert_eq!(
        harness.system.reference(&ak(Q1, 99)),
        Err(AliasError::UnknownAlias(ak(Q1, 99)))
    );
}

#[test]
fn forcing_a_reference_into_a_filled_alias_clears_the_old_one_first() {
    let mut harness = running();
    let alias = ak(Q1, REFERENCE);
    harness
        .system
        .force_ref_to(&alias, &object_ref(R1))
        .unwrap();

    harness.system.force_ref_to(&alias, &actor_ref(R2)).unwrap();

    assert_eq!(
        harness.events(),
        [
            filled(alias.clone(), R1),
            cleared(alias.clone(), R1),
            QuestEvent::AliasFilled {
                alias: alias.clone(),
                target: AliasTarget::Ref(actor_ref(R2))
            },
        ]
    );
    assert_eq!(harness.system.reference(&alias), Ok(Some(actor_ref(R2))));
}

#[test]
fn forcing_the_reference_the_alias_holds_changes_nothing() {
    let mut harness = running();
    let alias = ak(Q1, REFERENCE);
    harness
        .system
        .force_ref_to(&alias, &object_ref(R1))
        .unwrap();
    harness.settle();

    harness
        .system
        .force_ref_to(&alias, &object_ref(R1))
        .unwrap();

    assert_eq!(harness.events(), []);
}

#[test]
fn forcing_into_an_alias_of_a_stopped_quest_is_refused() {
    let mut harness = Harness::plain(vec![aliased_quest(Q1, 0)]);

    assert_eq!(
        harness
            .system
            .force_ref_to(&ak(Q1, REFERENCE), &object_ref(R1)),
        Err(AliasError::NotRunning(ak(Q1, REFERENCE)))
    );
    assert_eq!(
        harness
            .system
            .collection_add(&ak(Q1, COLLECTION), &object_ref(R1)),
        Err(AliasError::NotRunning(ak(Q1, COLLECTION)))
    );
}

#[test]
fn a_force_takes_over_another_quests_reservation_and_that_quest_keeps_its_fill() {
    let mut harness = running();
    harness
        .system
        .force_ref_to(&ak(Q1, REFERENCE), &object_ref(R1))
        .unwrap();

    harness
        .system
        .force_ref_to(&ak(Q2, REFERENCE), &object_ref(R1))
        .unwrap();

    assert_eq!(
        harness.system.reservations.holder(&RefKey::new(R1)),
        Some(&ak(Q2, REFERENCE))
    );
    assert_eq!(
        harness.system.reference(&ak(Q1, REFERENCE)),
        Ok(Some(object_ref(R1)))
    );
    harness.system.clear_reference(&ak(Q1, REFERENCE)).unwrap();
    assert_eq!(
        harness.system.reservations.holder(&RefKey::new(R1)),
        Some(&ak(Q2, REFERENCE)),
        "a clear releases only what the clearing alias reserved"
    );
}

#[test]
fn clearing_reports_the_held_reference_and_clearing_an_empty_alias_reports_nothing() {
    let mut harness = running();
    let alias = ak(Q1, REFERENCE);
    harness
        .system
        .force_ref_to(&alias, &object_ref(R1))
        .unwrap();
    harness.settle();

    harness.system.clear_reference(&alias).unwrap();
    harness.system.clear_reference(&alias).unwrap();

    assert_eq!(harness.events(), [cleared(alias.clone(), R1)]);
    assert_eq!(harness.system.reference(&alias), Ok(None));
}

#[test]
fn a_location_alias_is_forced_read_and_cleared() {
    let mut harness = running();
    let alias = ak(Q1, LOCATION);

    harness
        .system
        .force_location_to(&alias, &LocationKey::new(L1))
        .unwrap();
    harness
        .system
        .force_location_to(&alias, &LocationKey::new(L2))
        .unwrap();
    assert_eq!(
        harness.system.location(&alias),
        Ok(Some(LocationKey::new(L2)))
    );
    harness.system.clear_location(&alias).unwrap();

    let target = |key| AliasTarget::Location(LocationKey::new(key));
    assert_eq!(
        harness.events(),
        [
            QuestEvent::AliasFilled {
                alias: alias.clone(),
                target: target(L1)
            },
            QuestEvent::AliasCleared {
                alias: alias.clone(),
                target: target(L1)
            },
            QuestEvent::AliasFilled {
                alias: alias.clone(),
                target: target(L2)
            },
            QuestEvent::AliasCleared {
                alias: alias.clone(),
                target: target(L2)
            },
        ]
    );
    assert_eq!(harness.system.location(&alias), Ok(None));
}

#[test]
fn a_collection_keeps_the_order_of_adding_ignores_duplicates_and_closes_gaps() {
    let mut harness = running();
    let alias = ak(Q1, COLLECTION);
    for reference in [
        object_ref(R1),
        actor_ref(R2),
        object_ref(R3),
        object_ref(R1),
    ] {
        harness.system.collection_add(&alias, &reference).unwrap();
    }

    assert_eq!(harness.system.collection(&alias).unwrap().len(), 3);
    harness
        .system
        .collection_remove(&alias, &RefKey::new(R1))
        .unwrap();

    assert_eq!(harness.system.collection_at(&alias, 0), Ok(actor_ref(R2)));
    assert_eq!(harness.system.collection_at(&alias, 1), Ok(object_ref(R3)));
    assert_eq!(
        harness.system.collection_find(&alias, &RefKey::new(R3)),
        Ok(Some(1))
    );
    assert_eq!(
        harness.system.collection_find(&alias, &RefKey::new(R1)),
        Ok(None)
    );
    assert_eq!(
        harness.system.collection_at(&alias, 2),
        Err(AliasError::IndexOutOfRange {
            alias: alias.clone(),
            index: 2,
            count: 2
        })
    );
    assert_eq!(
        harness.system.collection_at(&alias, -1),
        Err(AliasError::IndexOutOfRange {
            alias: alias.clone(),
            index: -1,
            count: 2
        })
    );
    assert_eq!(
        harness.events(),
        [
            filled(alias.clone(), R1),
            QuestEvent::AliasFilled {
                alias: alias.clone(),
                target: AliasTarget::Ref(actor_ref(R2))
            },
            filled(alias.clone(), R3),
            cleared(alias.clone(), R1),
        ]
    );
}

#[test]
fn removing_every_reference_reports_each_in_index_order_and_releases_them() {
    let mut harness = running();
    let alias = ak(Q1, COLLECTION);
    for reference in [R3, R1] {
        harness
            .system
            .collection_add(&alias, &object_ref(reference))
            .unwrap();
    }
    harness.settle();

    harness.system.collection_remove_all(&alias).unwrap();

    assert_eq!(
        harness.events(),
        [cleared(alias.clone(), R3), cleared(alias.clone(), R1)]
    );
    assert_eq!(harness.system.collection(&alias), Ok(&[][..]));
    assert_eq!(harness.system.reservations.holder(&RefKey::new(R3)), None);
}

#[test]
fn removing_a_reference_the_collection_lacks_reports_nothing() {
    let mut harness = running();

    harness
        .system
        .collection_remove(&ak(Q1, COLLECTION), &RefKey::new(R1))
        .unwrap();

    assert_eq!(harness.events(), []);
}

#[test]
fn effect_records_are_kept_without_filling_the_alias() {
    let mut harness = running();
    let alias = ak(Q1, REFERENCE);

    harness
        .system
        .apply_to_ref(&alias, &RefKey::new(R1))
        .unwrap();
    assert!(harness.system.effects.contains(&alias, &RefKey::new(R1)));
    assert_eq!(harness.system.reference(&alias), Ok(None));
    harness
        .system
        .remove_from_ref(&alias, &RefKey::new(R1))
        .unwrap();
    harness
        .system
        .remove_from_ref(&alias, &RefKey::new(R1))
        .unwrap();

    assert!(!harness.system.effects.contains(&alias, &RefKey::new(R1)));
    assert_eq!(harness.events(), []);
}
