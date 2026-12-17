//! Attacks on the near-alias fill and the P9 fixes that came with it: the link keyword the alias
//! conditions name, candidates the world facts do not hold, the order of the linked references,
//! a near alias that is no plain reference, the deferral passed on along a chain, and a created
//! reference held across two quests.

use std::collections::HashMap;

use super::fill::{STATIC, decisions, failed, placed, rows};
use crate::assets::db::conditions::{Comparand, CompareOp, Condition, ConditionParam};
use crate::assets::db::quest_world::{LinkedRefRow, QuestWorldRows};
use crate::assets::db::quests::{AliasFill, Quest, QuestCatalog};
use crate::conditions::test_support::{condition, number_param, record_param, with_params};
use crate::conditions::{HAS_REF_TYPE, IS_LINKED_TO};
use crate::sim::quests::errors::{DeferredFill, FillFailure, ResetOutcome};
use crate::sim::quests::facts::RefTypes;
use crate::sim::quests::fill::FillOutcome;
use crate::sim::quests::keys::{AliasKind, RefKey};
use crate::sim::quests::state::AliasContent;
use crate::sim::quests::test_support::*;
use crate::sim::quests::world_facts::WorldFacts;

const R4: &str = "000904:Test.esm";
const WORKSHOP_KEYWORD: &str = "02E006:Test.esm";
const OTHER_KEYWORD: &str = "02FD66:Test.esm";
const MARKER_TYPE: &str = "24592E:Test.esm";
const LINKED_FROM: Option<u32> = Some(0);
const LINKED_REF: Option<u32> = Some(1);
const MATCHING_REF_CLOSEST: u32 = 0x2000;
const USES_ALIASES: u32 = 2;
const FIRST: &str = "FF000001";
const SECOND: &str = "FF000002";

fn link(reference: &str, keyword: Option<&str>, target: &str) -> LinkedRefRow {
    LinkedRefRow {
        reference: reference.into(),
        keyword: keyword.map(str::to_owned),
        target: target.into(),
    }
}

/// `IsLinkedTo alias 1 with keyword == 1`, run on the candidate: the condition 2,270 vanilla
/// near aliases carry.
fn linked_to_alias_1(keyword: &str) -> Condition {
    Condition {
        flags: USES_ALIASES,
        ..with_params(
            condition(IS_LINKED_TO, CompareOp::Equal, Comparand::Value(1.0)),
            number_param(1),
            record_param(keyword),
        )
    }
}

fn has_marker_type() -> Condition {
    with_params(
        condition(HAS_REF_TYPE, CompareOp::Equal, Comparand::Value(1.0)),
        record_param(MARKER_TYPE),
        ConditionParam::default(),
    )
}

fn world(references: &[&str], links: Vec<LinkedRefRow>, marker_typed: &[&str]) -> WorldFacts {
    let rows = QuestWorldRows {
        linked_refs: Some(links),
        ..rows(references.iter().map(|key| placed(key, STATIC)).collect())
    };
    let catalog = QuestCatalog {
        placed_ref_types: marker_typed
            .iter()
            .map(|key| ((*key).to_owned(), vec![MARKER_TYPE.to_owned()]))
            .collect::<HashMap<_, _>>(),
        ..QuestCatalog::default()
    };
    WorldFacts::build(&rows, &catalog)
}

fn forced_1(quest_key: &str) -> Quest {
    forced_1_with_flags(quest_key, 0)
}

fn forced_1_with_flags(quest_key: &str, flags: u32) -> Quest {
    with_alias(
        quest(quest_key, flags),
        1,
        AliasKind::Reference,
        0,
        AliasFill::Forced {
            reference: R1.into(),
        },
    )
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

fn conditioned(mut quest: Quest, alias_id: u32, conditions: Vec<Condition>) -> Quest {
    quest.aliases.get_mut(&alias_id).unwrap().conditions = conditions;
    quest
}

fn filled(key: &str) -> FillOutcome {
    FillOutcome::Filled(AliasContent::Ref(object_ref(key)))
}

fn harness(record: Quest, world: WorldFacts) -> Harness {
    Harness::with_data(vec![record], world, RefTypes::default())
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
fn the_keyword_the_condition_names_picks_among_links_of_other_keywords_and_none() {
    let links = vec![
        link(R2, Some(OTHER_KEYWORD), R1),
        link(R3, None, R1),
        link(R4, Some(WORKSHOP_KEYWORD), R1),
    ];
    let record = conditioned(
        near(forced_1(Q1), 2, 1, LINKED_FROM),
        2,
        vec![linked_to_alias_1(WORKSHOP_KEYWORD)],
    );
    let mut harness = harness(record, world(&[R1, R2, R3, R4], links, &[]));

    assert_eq!(decisions(&mut harness, Q1)[&2], filled(R4));
}

#[test]
fn a_linked_ref_alias_reads_the_links_of_every_keyword_in_link_order_and_the_condition_picks() {
    // The Workshop link comes first and is no marker; the patrol link behind it is.
    let links = vec![
        link(R1, Some(WORKSHOP_KEYWORD), R2),
        link(R1, Some(OTHER_KEYWORD), R3),
        link(R4, Some(OTHER_KEYWORD), R1),
    ];
    let record = conditioned(
        near(forced_1(Q1), 2, 1, LINKED_REF),
        2,
        vec![has_marker_type()],
    );
    let mut harness = harness(record, world(&[R1, R2, R3, R4], links, &[R3, R4]));

    assert_eq!(decisions(&mut harness, Q1)[&2], filled(R3));
}

#[test]
fn a_linker_the_facts_do_not_hold_ends_the_scan_unanswered_when_it_comes_first() {
    let links = vec![
        link(R2, Some(WORKSHOP_KEYWORD), R1),
        link(R3, Some(WORKSHOP_KEYWORD), R1),
    ];
    let record = conditioned(
        near(forced_1(Q1), 2, 1, LINKED_FROM),
        2,
        vec![has_marker_type()],
    );
    let mut harness = harness(record, world(&[R1, R3], links, &[R3]));

    assert_eq!(
        decisions(&mut harness, Q1)[&2],
        failed(FillFailure::NotPassed {
            function: HAS_REF_TYPE
        })
    );
}

#[test]
fn a_linker_the_facts_do_not_hold_behind_a_passing_one_is_never_asked() {
    let links = vec![
        link(R2, Some(WORKSHOP_KEYWORD), R1),
        link(R3, Some(WORKSHOP_KEYWORD), R1),
    ];
    let record = conditioned(
        near(forced_1(Q1), 2, 1, LINKED_FROM),
        2,
        vec![has_marker_type()],
    );
    let mut harness = harness(record, world(&[R1, R2], links, &[R2]));

    assert_eq!(decisions(&mut harness, Q1)[&2], filled(R2));
}

#[test]
fn the_order_of_the_link_rows_does_not_change_the_linked_from_pick() {
    let pick = |order: [&str; 3]| {
        let links = order.map(|source| link(source, None, R1)).to_vec();
        let mut harness = harness(
            near(forced_1(Q1), 2, 1, LINKED_FROM),
            world(&[R1, R2, R3, R4], links, &[]),
        );
        decisions(&mut harness, Q1).remove(&2).unwrap()
    };

    assert_eq!(pick([R4, R2, R3]), filled(R2));
    assert_eq!(pick([R3, R4, R2]), filled(R2));
    assert_eq!(pick([R2, R3, R4]), filled(R2));
}

#[test]
fn a_near_alias_on_a_collection_or_a_created_reference_finds_nothing_and_leaves_no_staged_reference()
 {
    let collection = with_alias(
        forced_1(Q1),
        2,
        AliasKind::Collection,
        0,
        AliasFill::Forced {
            reference: R2.into(),
        },
    );
    let on_collection = near(collection, 3, 2, LINKED_FROM);
    let created = with_alias(
        forced_1(Q1),
        2,
        AliasKind::Reference,
        0,
        AliasFill::Create {
            object: STATIC.into(),
            alias: 1,
            mode: 0,
            level: 0,
        },
    );
    let on_created = near(created, 3, 2, LINKED_FROM);
    let links = vec![link(R2, None, R1)];

    let mut collection_harness = harness(on_collection, world(&[R1, R2], links.clone(), &[]));
    let mut created_harness = harness(on_created, world(&[R1, R2], links, &[]));

    assert_eq!(
        decisions(&mut collection_harness, Q1)[&3],
        failed(FillFailure::NoMatch)
    );
    assert_eq!(
        decisions(&mut created_harness, Q1)[&3],
        failed(FillFailure::NoMatch)
    );
    assert_eq!(created_keys(&created_harness), []);
}

#[test]
fn a_near_alias_that_reads_itself_or_a_later_alias_names_the_empty_source() {
    let itself = near(forced_1(Q1), 2, 2, LINKED_FROM);
    let later = near(near(forced_1(Q1), 2, 3, LINKED_FROM), 3, 1, LINKED_FROM);
    let links = vec![link(R2, None, R1)];

    let mut itself_harness = harness(itself, world(&[R1, R2], links.clone(), &[]));
    let mut later_harness = harness(later, world(&[R1, R2], links, &[]));

    assert_eq!(
        decisions(&mut itself_harness, Q1)[&2],
        failed(FillFailure::SourceEmpty { alias: ak(Q1, 2) })
    );
    assert_eq!(
        decisions(&mut later_harness, Q1)[&2],
        failed(FillFailure::SourceEmpty { alias: ak(Q1, 3) })
    );
}

#[test]
fn the_deferral_of_an_unbuilt_near_alias_reaches_every_alias_that_reads_it() {
    let record = near(forced_1(Q1), 2, 1, None);
    let record = near(record, 3, 2, LINKED_REF);
    let record = with_alias(
        record,
        4,
        AliasKind::Reference,
        0,
        AliasFill::Create {
            object: STATIC.into(),
            alias: 3,
            mode: 0,
            level: 0,
        },
    );
    let mut harness = harness(record, world(&[R1, R2], vec![link(R1, None, R2)], &[]));

    let outcomes = decisions(&mut harness, Q1);

    assert_eq!(outcomes[&2], FillOutcome::Deferred(DeferredFill::NotBuilt));
    assert_eq!(outcomes[&3], FillOutcome::Deferred(DeferredFill::NotBuilt));
    assert_eq!(outcomes[&4], FillOutcome::Deferred(DeferredFill::NotBuilt));
}

#[test]
fn a_database_without_linked_references_defers_a_chain_of_near_aliases_by_the_table() {
    let record = near(near(forced_1(Q1), 2, 1, LINKED_FROM), 3, 2, LINKED_REF);
    let rows = rows(vec![placed(R1, STATIC)]);
    let mut harness = harness(record, WorldFacts::build(&rows, &QuestCatalog::default()));

    let outcomes = decisions(&mut harness, Q1);

    assert_eq!(outcomes[&2], FillOutcome::Deferred(DeferredFill::NearAlias));
    assert_eq!(outcomes[&3], FillOutcome::Deferred(DeferredFill::NearAlias));
}

#[test]
fn a_closest_search_reading_a_deferred_alias_is_deferred_for_the_same_reason() {
    let mut record = with_alias(
        near(forced_1(Q1), 2, 1, LINKED_FROM),
        3,
        AliasKind::Reference,
        MATCHING_REF_CLOSEST,
        AliasFill::Conditions,
    );
    record.aliases.get_mut(&3).unwrap().closest_to_alias = Some(2);
    let rows = rows(vec![placed(R1, STATIC)]);
    let mut harness = harness(record, WorldFacts::build(&rows, &QuestCatalog::default()));

    assert_eq!(
        decisions(&mut harness, Q1)[&3],
        FillOutcome::Deferred(DeferredFill::NearAlias)
    );
}

#[test]
fn a_create_anchored_on_a_created_reference_of_the_same_fill_takes_the_next_key() {
    let create = |anchor| AliasFill::Create {
        object: STATIC.into(),
        alias: anchor,
        mode: 0,
        level: 0,
    };
    let record = with_alias(forced_1(Q1), 2, AliasKind::Reference, 0, create(1));
    let record = with_alias(record, 3, AliasKind::Reference, 0, create(2));
    let mut harness = harness(record, world(&[R1], Vec::new(), &[]));

    let outcomes = decisions(&mut harness, Q1);

    let key_of = |alias_id: u32| match &outcomes[&alias_id] {
        FillOutcome::Created { reference, .. } => reference.key.clone(),
        other => panic!("alias {alias_id} was not created: {other:?}"),
    };
    assert_eq!(key_of(2), RefKey::new(FIRST));
    assert_eq!(key_of(3), RefKey::new(SECOND));
    assert_eq!(created_keys(&harness), []);
}

fn creating_with_holder() -> Vec<Quest> {
    let creating = with_alias(
        forced_1_with_flags(Q1, START_GAME_ENABLED),
        2,
        AliasKind::Reference,
        0,
        AliasFill::Create {
            object: STATIC.into(),
            alias: 1,
            mode: 0,
            level: 0,
        },
    );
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
    vec![creating, holder, quest(Q3, 0)]
}

#[test]
fn a_reference_held_across_a_reset_of_its_owner_is_deleted_with_its_last_holder_and_owner_stop() {
    let mut harness = Harness::with_data(
        creating_with_holder(),
        world(&[R1], Vec::new(), &[]),
        RefTypes::default(),
    );
    harness.start(Q1).unwrap();
    harness.start(Q2).unwrap();

    let outcome = harness
        .run(|system, world, scripts| system.reset(&qk(Q1), world, scripts))
        .unwrap();
    assert!(matches!(outcome, ResetOutcome::Restarted));
    assert_eq!(
        created_keys(&harness),
        [RefKey::new(FIRST), RefKey::new(SECOND)]
    );

    harness.stop(Q1);
    assert_eq!(created_keys(&harness), [RefKey::new(FIRST)]);

    harness.stop(Q2);
    assert_eq!(created_keys(&harness), []);
}

#[test]
fn a_created_reference_goes_when_its_last_holder_lets_go_after_the_owner_stopped() {
    let mut harness = Harness::with_data(
        creating_with_holder(),
        world(&[R1], Vec::new(), &[]),
        RefTypes::default(),
    );
    harness.start(Q1).unwrap();
    harness.start(Q2).unwrap();
    harness.stop(Q1);
    assert_eq!(created_keys(&harness), [RefKey::new(FIRST)]);

    harness.system.clear_reference(&ak(Q2, 1)).unwrap();
    harness.run(|system, world, _| system.sweep_created(world));

    assert_eq!(created_keys(&harness), []);
}

#[test]
fn stopping_an_unrelated_quest_keeps_the_references_of_a_running_owner() {
    let mut harness = Harness::with_data(
        creating_with_holder(),
        world(&[R1], Vec::new(), &[]),
        RefTypes::default(),
    );
    harness.start(Q1).unwrap();
    harness.start(Q3).unwrap();

    harness.stop(Q3);

    assert_eq!(created_keys(&harness), [RefKey::new(FIRST)]);
}
