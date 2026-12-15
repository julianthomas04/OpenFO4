//! The near-alias fill: the references that link to or from the near alias's reference, narrowed
//! by the alias conditions and flags, and what a database without linked references leaves.

use super::fill::{
    NPC, OTHER_NPC, STATIC, decisions, failed, is_id, placed, rows, with_conditions,
};
use crate::assets::db::quest_world::{LinkedRefRow, PlacedReferenceRow, QuestWorldRows};
use crate::assets::db::quests::{AliasFill, Quest, QuestCatalog};
use crate::sim::quests::errors::{AliasFillCause, DeferredFill, FillFailure, StartError};
use crate::sim::quests::facts::RefTypes;
use crate::sim::quests::fill::FillOutcome;
use crate::sim::quests::keys::AliasKind;
use crate::sim::quests::state::AliasContent;
use crate::sim::quests::test_support::*;
use crate::sim::quests::world_facts::WorldFacts;

const R3: &str = "000903:Test.esm";
const R4: &str = "000904:Test.esm";
const LINKED_FROM: Option<u32> = Some(0);
const LINKED_REF: Option<u32> = Some(1);

fn link(reference: &str, target: &str) -> LinkedRefRow {
    LinkedRefRow {
        reference: reference.into(),
        keyword: None,
        target: target.into(),
    }
}

fn references() -> Vec<PlacedReferenceRow> {
    [R1, R2, R3, R4]
        .into_iter()
        .map(|key| placed(key, STATIC))
        .collect()
}

fn world_with(links: Option<Vec<LinkedRefRow>>) -> WorldFacts {
    let rows = QuestWorldRows {
        linked_refs: links,
        ..rows(references())
    };
    WorldFacts::build(&rows, &QuestCatalog::default())
}

fn near(quest: Quest, alias_id: u32, near_alias: u32, near_type: Option<u32>) -> Quest {
    with_alias(
        quest,
        alias_id,
        AliasKind::Reference,
        0,
        AliasFill::NearAlias {
            alias: near_alias,
            near_type,
        },
    )
}

/// `R1` is forced into alias 1 and alias 2 is a near alias of it.
fn near_forced(near_type: Option<u32>) -> Quest {
    let record = with_alias(
        quest(Q1, 0),
        1,
        AliasKind::Reference,
        0,
        AliasFill::Forced {
            reference: R1.into(),
        },
    );
    near(record, 2, 1, near_type)
}

fn decide(record: Quest, links: Option<Vec<LinkedRefRow>>, alias_id: u32) -> FillOutcome {
    let mut harness = Harness::with_data(vec![record], world_with(links), RefTypes::default());
    decisions(&mut harness, Q1).remove(&alias_id).unwrap()
}

fn filled(key: &str) -> FillOutcome {
    FillOutcome::Filled(AliasContent::Ref(object_ref(key)))
}

#[test]
fn linked_from_takes_the_first_reference_in_form_key_order_that_links_to_the_near_reference() {
    let links = vec![link(R3, R1), link(R2, R1), link(R4, R2)];

    assert_eq!(decide(near_forced(LINKED_FROM), Some(links), 2), filled(R2));
}

#[test]
fn linked_ref_takes_the_first_link_target_of_the_near_reference_in_link_order() {
    let links = vec![link(R1, R3), link(R1, R2), link(R4, R1)];

    assert_eq!(decide(near_forced(LINKED_REF), Some(links), 2), filled(R3));
}

#[test]
fn each_type_ignores_the_links_of_the_other_direction() {
    let links = vec![link(R1, R2)];
    let from = decide(near_forced(LINKED_FROM), Some(links.clone()), 2);
    let target = decide(near_forced(LINKED_REF), Some(links), 2);

    assert_eq!((from, target), (failed(FillFailure::NoMatch), filled(R2)));
}

#[test]
fn the_alias_conditions_narrow_the_linked_candidates() {
    let mut references = references();
    references[2] = placed(R3, OTHER_NPC);
    let record = with_conditions(near_forced(LINKED_FROM), 2, vec![is_id(OTHER_NPC)]);
    let rows = QuestWorldRows {
        linked_refs: Some(vec![link(R2, R1), link(R3, R1)]),
        ..rows(references)
    };
    let world = WorldFacts::build(&rows, &QuestCatalog::default());
    let mut harness = Harness::with_data(vec![record], world, RefTypes::default());

    assert_eq!(decisions(&mut harness, Q1)[&2], filled(R3));
}

#[test]
fn a_chained_near_alias_follows_the_reference_the_earlier_alias_took_and_skips_what_the_quest_holds()
 {
    let record = near(near_forced(LINKED_FROM), 3, 2, LINKED_REF);
    let links = vec![link(R2, R1), link(R2, R3), link(R2, R1)];

    let mut harness =
        Harness::with_data(vec![record], world_with(Some(links)), RefTypes::default());
    let outcomes = decisions(&mut harness, Q1);

    assert_eq!(outcomes[&2], filled(R2));
    assert_eq!(outcomes[&3], filled(R3));
}

#[test]
fn a_collection_takes_every_linked_reference() {
    let record = with_alias(
        quest(Q1, 0),
        1,
        AliasKind::Reference,
        0,
        AliasFill::Forced {
            reference: R1.into(),
        },
    );
    let record = with_alias(
        record,
        2,
        AliasKind::Collection,
        0,
        AliasFill::NearAlias {
            alias: 1,
            near_type: LINKED_FROM,
        },
    );
    let links = vec![link(R3, R1), link(R2, R1), link(R4, R3)];

    assert_eq!(
        decide(record, Some(links), 2),
        FillOutcome::Filled(AliasContent::Collection(vec![
            object_ref(R2),
            object_ref(R3)
        ]))
    );
}

#[test]
fn a_database_without_linked_references_defers_every_near_alias_by_type() {
    let outcome = decide(near_forced(LINKED_FROM), None, 2);

    assert_eq!(outcome, FillOutcome::Deferred(DeferredFill::NearAlias));
    assert!(
        DeferredFill::NearAlias
            .to_string()
            .contains("placed_linked_refs")
    );
}

#[test]
fn a_required_near_alias_without_linked_references_blocks_the_start_by_type() {
    let mut harness = Harness::with_data(
        vec![near_forced(LINKED_FROM)],
        world_with(None),
        RefTypes::default(),
    );

    assert_eq!(
        harness.start(Q1),
        Err(StartError::AliasNotFilled {
            alias: ak(Q1, 2),
            cause: AliasFillCause::Deferred(DeferredFill::NearAlias),
        })
    );
}

#[test]
fn a_type_the_data_does_not_name_stays_unbuilt() {
    let unknown = decide(near_forced(Some(7)), Some(vec![link(R2, R1)]), 2);
    let missing = decide(near_forced(None), Some(vec![link(R2, R1)]), 2);

    assert_eq!(unknown, FillOutcome::Deferred(DeferredFill::NotBuilt));
    assert_eq!(missing, FillOutcome::Deferred(DeferredFill::NotBuilt));
}

#[test]
fn a_near_alias_that_reads_an_empty_alias_names_it_and_a_deferred_one_passes_its_deferral_on() {
    let empty = decide(near(quest(Q1, 0), 2, 9, LINKED_FROM), Some(Vec::new()), 2);
    let deferred_source = with_alias(
        quest(Q1, 0),
        1,
        AliasKind::Reference,
        0x20,
        AliasFill::Conditions,
    );
    let deferred = decide(
        near(deferred_source, 2, 1, LINKED_FROM),
        Some(Vec::new()),
        2,
    );

    assert_eq!(empty, failed(FillFailure::SourceEmpty { alias: ak(Q1, 9) }));
    assert_eq!(deferred, FillOutcome::Deferred(DeferredFill::NotBuilt));
}

#[test]
fn an_actors_only_alias_skips_linked_references_that_are_no_actors() {
    const ACTORS_ONLY: u32 = 0x40000;
    let mut record = near_forced(LINKED_FROM);
    record.aliases.get_mut(&2).unwrap().flags = Some(ACTORS_ONLY);
    let rows = QuestWorldRows {
        linked_refs: Some(vec![link(R2, R1), link(R3, R1)]),
        ..rows(vec![
            placed(R1, STATIC),
            placed(R2, STATIC),
            placed(R3, NPC),
        ])
    };
    let world = WorldFacts::build(&rows, &QuestCatalog::default());
    let facts = super::fill::actors(&[R3]);
    let mut harness = Harness::with_data(vec![record], world, facts);

    assert_eq!(
        decisions(&mut harness, Q1)[&2],
        FillOutcome::Filled(AliasContent::Ref(actor_ref(R3)))
    );
}
