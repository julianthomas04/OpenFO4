//! Collection aliases filling at the start: every candidate the fill type yields, the cap of
//! `max_initial_fill`, the alias flags, the empty collection and the events of the fill.

use crate::assets::db::conditions::{Comparand, CompareOp};
use crate::assets::db::quest_world::PlacedReferenceRow;
use crate::assets::db::quests::{AliasFill, Quest};
use crate::conditions::test_support::condition;
use crate::sim::quests::errors::{AliasFillCause, DeferredFill, FillFailure, StartError};
use crate::sim::quests::events::{AliasTarget, QuestEvent};
use crate::sim::quests::facts::RefTypes;
use crate::sim::quests::fill::FillOutcome;
use crate::sim::quests::keys::{AliasKind, RefKey, ScriptRef};
use crate::sim::quests::state::AliasContent;
use crate::sim::quests::test_support::*;
use crate::sim::quests::world_facts::WorldFacts;

use super::fill::{
    ALLOW_DISABLED, ALLOW_RESERVED, ALLOW_REUSE, M1, M2, MARKER_TYPE, NPC, OTHER_NPC, STATIC,
    actors, decisions, failed, is_id, markers_in_child_location, placed, rows, with_conditions,
    world,
};

fn collection(
    quest: Quest,
    alias_id: u32,
    flags: u32,
    max_initial_fill: Option<u32>,
    fill: AliasFill,
) -> Quest {
    let mut quest = with_alias(quest, alias_id, AliasKind::Collection, flags, fill);
    quest.aliases.get_mut(&alias_id).unwrap().max_initial_fill = max_initial_fill;
    quest
}

fn held(key: &str) -> ScriptRef {
    actor_ref(key)
}

fn filled_collection(keys: &[&str]) -> FillOutcome {
    FillOutcome::Filled(AliasContent::Collection(
        keys.iter().map(|key| held(key)).collect(),
    ))
}

/// Three actors placed in the test cell: two `OTHER_NPC`, one `NPC`.
fn three_actors() -> (WorldFacts, RefTypes) {
    (
        world(vec![
            placed(R1, OTHER_NPC),
            placed(R2, NPC),
            placed(R3, OTHER_NPC),
        ]),
        actors(&[R1, R2, R3]),
    )
}

fn conditions_collection(flags: u32, max_initial_fill: Option<u32>) -> Quest {
    with_conditions(
        collection(
            quest(Q1, 0),
            1,
            flags,
            max_initial_fill,
            AliasFill::Conditions,
        ),
        1,
        vec![is_id(OTHER_NPC)],
    )
}

fn collection_decision(record: Quest, world: (WorldFacts, RefTypes)) -> FillOutcome {
    let mut harness = Harness::with_data(vec![record], world.0, world.1);
    decisions(&mut harness, Q1).remove(&1).unwrap()
}

#[test]
fn a_conditions_collection_takes_every_reference_that_passes_in_search_order() {
    let outcome = collection_decision(conditions_collection(0, None), three_actors());

    assert_eq!(outcome, filled_collection(&[R1, R3]));
}

#[test]
fn a_positive_max_initial_fill_caps_the_collection_and_zero_or_none_does_not() {
    let capped = collection_decision(conditions_collection(0, Some(1)), three_actors());
    let zero = collection_decision(conditions_collection(0, Some(0)), three_actors());
    let none = collection_decision(conditions_collection(0, None), three_actors());

    assert_eq!(capped, filled_collection(&[R1]));
    assert_eq!(zero, filled_collection(&[R1, R3]));
    assert_eq!(none, zero);
}

#[test]
fn a_collection_skips_references_its_flags_do_not_admit() {
    let hidden = PlacedReferenceRow {
        initially_hidden: true,
        ..placed(R3, OTHER_NPC)
    };
    let facts = || {
        (
            world(vec![placed(R1, OTHER_NPC), hidden.clone()]),
            actors(&[R1, R3]),
        )
    };

    let refused = collection_decision(conditions_collection(0, None), facts());
    let allowed = collection_decision(conditions_collection(ALLOW_DISABLED, None), facts());

    assert_eq!(refused, filled_collection(&[R1]));
    assert_eq!(allowed, filled_collection(&[R1, R3]));
}

/// Q2 reserves `R1` with a forced alias.
fn reserving_quest() -> Quest {
    with_alias(
        quest(Q2, 0),
        1,
        AliasKind::Reference,
        RESERVES,
        AliasFill::Forced {
            reference: R1.into(),
        },
    )
}

#[test]
fn a_collection_skips_references_another_quest_reserves_unless_it_allows_reserved() {
    let decide = |flags| {
        let (world, facts) = three_actors();
        let mut harness = Harness::with_data(
            vec![conditions_collection(flags, None), reserving_quest()],
            world,
            facts,
        );
        harness.start(Q2).unwrap();
        decisions(&mut harness, Q1).remove(&1).unwrap()
    };

    assert_eq!(decide(0), filled_collection(&[R3]));
    assert_eq!(decide(ALLOW_RESERVED), filled_collection(&[R1, R3]));
}

#[test]
fn a_collection_skips_references_an_earlier_alias_holds_unless_it_allows_reuse() {
    let decide = |flags| {
        let earlier = with_alias(
            quest(Q1, 0),
            1,
            AliasKind::Reference,
            0,
            AliasFill::Forced {
                reference: R3.into(),
            },
        );
        let record = with_conditions(
            collection(earlier, 2, flags, None, AliasFill::Conditions),
            2,
            vec![is_id(OTHER_NPC)],
        );
        let (world, facts) = three_actors();
        let mut harness = Harness::with_data(vec![record], world, facts);
        decisions(&mut harness, Q1).remove(&2).unwrap()
    };

    assert_eq!(decide(0), filled_collection(&[R1]));
    assert_eq!(decide(ALLOW_REUSE), filled_collection(&[R1, R3]));
}

#[test]
fn a_location_alias_reference_collection_takes_every_marker_of_the_type_up_to_its_cap() {
    let record = |cap| {
        let location = with_alias(
            quest(Q1, 0),
            1,
            AliasKind::Location,
            0,
            AliasFill::SpecificLocation {
                location: L1.into(),
            },
        );
        collection(
            location,
            2,
            0,
            cap,
            AliasFill::LocationAliasRef {
                location_alias: 1,
                keyword: None,
                ref_type: MARKER_TYPE.into(),
            },
        )
    };
    let decide = |cap| {
        let markers = WorldFacts::build(
            &rows(vec![placed(M1, STATIC), placed(M2, STATIC)]),
            &markers_in_child_location(),
        );
        let mut harness = Harness::with_data(vec![record(cap)], markers, RefTypes::default());
        decisions(&mut harness, Q1).remove(&2).unwrap()
    };
    let objects = |keys: &[&str]| {
        FillOutcome::Filled(AliasContent::Collection(
            keys.iter().map(|key| object_ref(key)).collect(),
        ))
    };

    assert_eq!(decide(None), objects(&[M1, M2]));
    assert_eq!(decide(Some(1)), objects(&[M1]));
}

#[test]
fn a_unique_actor_collection_takes_every_placement_of_the_actor() {
    let record = collection(
        quest(Q1, 0),
        1,
        0,
        None,
        AliasFill::UniqueActor { actor: NPC.into() },
    );
    let world = (
        world(vec![placed(R1, NPC), placed(R2, NPC)]),
        actors(&[R1, R2]),
    );

    assert_eq!(
        collection_decision(record, world),
        filled_collection(&[R1, R2])
    );
}

#[test]
fn an_external_collection_takes_every_reference_the_source_collection_holds() {
    let source = collection(
        quest(Q2, 0),
        5,
        0,
        None,
        AliasFill::UniqueActor { actor: NPC.into() },
    );
    let record = collection(
        quest(Q1, 0),
        1,
        0,
        Some(1),
        AliasFill::External {
            quest: Q2.into(),
            alias: 5,
        },
    );
    let mut harness = Harness::with_data(
        vec![record, source],
        world(vec![placed(R1, NPC), placed(R2, NPC)]),
        actors(&[R1, R2]),
    );

    let before = decisions(&mut harness, Q1).remove(&1).unwrap();
    harness.start(Q2).unwrap();
    let after = decisions(&mut harness, Q1).remove(&1).unwrap();

    assert_eq!(
        before,
        failed(FillFailure::SourceEmpty { alias: ak(Q2, 5) })
    );
    assert_eq!(after, filled_collection(&[R1]));
}

/// Changed by the engine decision of commit fb617df7: a collection skips a candidate whose
/// conditions cannot be answered. Evidence: vanilla filled the `Workshops` collection of
/// `WorkshopParent` with 37 references (job 20261215-0054-quests_core_rerun), while the old abort
/// let one unanswerable candidate, the player, empty the whole collection.
#[test]
fn a_collection_whose_condition_cannot_be_answered_for_any_candidate_fills_empty() {
    const GET_VALUE: u16 = 14;
    let record = with_conditions(
        collection(quest(Q1, 0), 1, 0, None, AliasFill::Conditions),
        1,
        vec![condition(
            GET_VALUE,
            CompareOp::Equal,
            Comparand::Value(1.0),
        )],
    );

    assert_eq!(
        collection_decision(record, three_actors()),
        filled_collection(&[])
    );
}

#[test]
fn a_collection_without_a_fill_type_stays_empty_and_near_stays_deferred_and_create_needs_its_anchor()
 {
    let near = AliasFill::NearAlias {
        alias: 0,
        near_type: None,
    };
    let create = AliasFill::Create {
        object: STATIC.into(),
        alias: 0,
        mode: 0,
        level: 0,
    };
    let record = [(1, AliasFill::None), (2, near), (3, create)]
        .into_iter()
        .fold(quest(Q1, 0), |quest, (id, fill)| {
            collection(quest, id, 0, None, fill)
        });
    let mut harness = Harness::with_data(vec![record], world(Vec::new()), RefTypes::default());

    let outcomes: Vec<FillOutcome> = decisions(&mut harness, Q1).into_values().collect();

    assert_eq!(
        outcomes,
        [
            FillOutcome::Empty,
            FillOutcome::Deferred(DeferredFill::NearAlias),
            failed(FillFailure::SourceEmpty { alias: ak(Q1, 0) }),
        ]
    );
}

#[test]
fn a_required_collection_that_finds_nothing_is_a_valid_fill_that_starts_the_quest_empty() {
    let record = conditions_collection(0, None);
    let mut harness = Harness::with_data(vec![record], world(vec![placed(R1, NPC)]), actors(&[R1]));

    let outcome = decisions(&mut harness, Q1).remove(&1).unwrap();
    harness.start(Q1).unwrap();

    assert_eq!(outcome, filled_collection(&[]));
    assert!(harness.state(Q1).is_running());
    assert!(harness.state(Q1).aliases.is_empty());
    assert!(harness.state(Q1).unfilled_optional.is_empty());
    assert!(
        harness
            .events()
            .iter()
            .all(|event| !matches!(event, QuestEvent::AliasFilled { .. }))
    );
}

#[test]
fn a_collection_that_cannot_search_yet_blocks_a_required_start_by_its_reason() {
    let record = collection(
        quest(Q1, 0),
        1,
        0,
        None,
        AliasFill::LocationAliasRef {
            location_alias: 9,
            keyword: None,
            ref_type: MARKER_TYPE.into(),
        },
    );
    let mut harness = Harness::with_data(vec![record], world(Vec::new()), RefTypes::default());

    let error = harness.start(Q1).unwrap_err();

    assert_eq!(
        error,
        StartError::AliasNotFilled {
            alias: ak(Q1, 1),
            cause: AliasFillCause::Failed(FillFailure::SourceEmpty { alias: ak(Q1, 9) }),
        }
    );
}

#[test]
fn a_start_raises_one_alias_filled_per_element_in_order_and_reserves_each() {
    let record = conditions_collection(RESERVES, None);
    let (world, facts) = three_actors();
    let mut harness = Harness::with_data(vec![record], world, facts);

    harness.start(Q1).unwrap();
    let events = harness.events();

    let alias = ak(Q1, 1);
    let element = |key: &str| QuestEvent::AliasFilled {
        alias: alias.clone(),
        target: AliasTarget::Ref(held(key)),
    };
    assert_eq!(events[..2], [element(R1), element(R3)]);
    assert!(matches!(events[2], QuestEvent::Started { .. }));
    assert_eq!(
        harness.state(Q1).aliases[&1],
        AliasContent::Collection(vec![held(R1), held(R3)])
    );
    for key in [R1, R3] {
        assert_eq!(
            harness.system.reservations.holder(&RefKey::new(key)),
            Some(&alias)
        );
    }
}

#[test]
fn a_started_collection_stays_open_to_add_ref() {
    let record = conditions_collection(0, None);
    let (world, facts) = three_actors();
    let mut harness = Harness::with_data(vec![record], world, facts);
    harness.start(Q1).unwrap();

    harness
        .system
        .collection_add(&ak(Q1, 1), &actor_ref(R2))
        .unwrap();

    assert_eq!(
        harness.system.collection(&ak(Q1, 1)).unwrap().to_vec(),
        [held(R1), held(R3), held(R2)]
    );
}

#[test]
fn a_forced_collection_holds_its_one_reference_and_one_that_fails_its_conditions_leaves_it_empty() {
    let forced = |conditions| {
        with_conditions(
            collection(
                quest(Q1, 0),
                1,
                0,
                None,
                AliasFill::Forced {
                    reference: R1.into(),
                },
            ),
            1,
            conditions,
        )
    };

    let passing = collection_decision(forced(vec![is_id(OTHER_NPC)]), three_actors());
    let failing = collection_decision(forced(vec![is_id(NPC)]), three_actors());

    assert_eq!(passing, filled_collection(&[R1]));
    assert_eq!(failing, filled_collection(&[]));
}
