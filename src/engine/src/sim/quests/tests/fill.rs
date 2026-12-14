//! The data filler on synthetic world facts: each fill type, the state and reservation checks,
//! the order within a quest, and the fills still deferred.

use std::collections::{BTreeMap, HashMap};

use crate::assets::db::conditions::{Comparand, CompareOp, Condition, ConditionParam};
use crate::assets::db::quest_world::{
    CellRow, LocationRow, NpcRow, PlacedReferenceRow, QuestWorldRows,
};
use crate::assets::db::quests::{
    AliasFill, LocationRefEntry, LocationRefList, Quest, QuestCatalog,
};
use crate::conditions::test_support::{condition, record_param, with_params};
use crate::conditions::{GET_IS_ID, PLAYER_BASE, PLAYER_REF};
use crate::sim::quests::errors::{DeferredFill, FillFailure};
use crate::sim::quests::facts::RefTypes;
use crate::sim::quests::fill::{AliasFiller, DataFiller, FillOutcome, FillRequest};
use crate::sim::quests::keys::{AliasKind, LocationKey, RefKey};
use crate::sim::quests::state::AliasContent;
use crate::sim::quests::test_support::*;
use crate::sim::quests::world_facts::WorldFacts;

const NPC: &str = "000C01:Test.esm";
const OTHER_NPC: &str = "000C02:Test.esm";
const STATIC: &str = "000C03:Test.esm";
const MARKER_TYPE: &str = "000C04:Test.esm";
const CELL: &str = "000C05:Test.esm";
const WORLDSPACE: &str = "000C06:Test.esm";
const M1: &str = "000D01:Test.esm";
const M2: &str = "000D02:Test.esm";

const ALLOW_REUSE: u32 = 0x8;
const ALLOW_DEAD: u32 = 0x10;
const IN_LOADED_AREA: u32 = 0x20;
const ALLOW_DISABLED: u32 = 0x80;
const ALLOW_RESERVED: u32 = 0x200;
const STARTS_DEAD: u32 = 0x200;

/// A persistent reference in the test cell.
fn placed(key: &str, base: &str) -> PlacedReferenceRow {
    PlacedReferenceRow {
        form_key: key.into(),
        base: base.into(),
        cell: Some(CELL.into()),
        persistent: true,
        initially_hidden: false,
        record_flags: Some(0),
        position: [0.0; 3],
    }
}

fn npc(key: &str) -> NpcRow {
    NpcRow {
        form_key: key.into(),
        race: None,
        voice_type: None,
        flags: Some(0),
        template: None,
        template_flags: Some(0),
        keywords: Some(Vec::new()),
    }
}

/// `L1` with child `L2`; the test cell is in `L2`.
fn rows(references: Vec<PlacedReferenceRow>) -> QuestWorldRows {
    QuestWorldRows {
        references,
        cells: vec![CellRow {
            form_key: CELL.into(),
            worldspace: Some(WORLDSPACE.into()),
            interior: false,
            location: Some(L2.into()),
            grid: None,
        }],
        locations: vec![
            LocationRow {
                form_key: L1.into(),
                parent: None,
                keywords: Vec::new(),
            },
            LocationRow {
                form_key: L2.into(),
                parent: Some(L1.into()),
                keywords: Vec::new(),
            },
        ],
        npcs: vec![npc(NPC), npc(OTHER_NPC)],
        ..QuestWorldRows::default()
    }
}

/// Markers `M1` and `M2` of the marker type, listed by the child location `L2`.
fn markers_in_child_location() -> QuestCatalog {
    let marker = |ord, reference: &str| LocationRefEntry {
        list: LocationRefList::Static,
        ord,
        is_actor: Some(false),
        reference: Some(reference.into()),
        ref_type: Some(MARKER_TYPE.into()),
        at_location: Some(WORLDSPACE.into()),
        grid: Some((0, 0)),
        actor_base: None,
    };
    QuestCatalog {
        location_entries: HashMap::from([(L2.to_owned(), vec![marker(0, M1), marker(1, M2)])]),
        ..QuestCatalog::default()
    }
}

fn world(references: Vec<PlacedReferenceRow>) -> WorldFacts {
    WorldFacts::build(&rows(references), &QuestCatalog::default())
}

fn actors(keys: &[&str]) -> RefTypes {
    RefTypes::new(keys.iter().map(|key| RefKey::new(*key)))
}

/// What the data filler decides for each alias of `quest` now, by alias id.
fn decisions(harness: &mut Harness, quest: &str) -> BTreeMap<u32, FillOutcome> {
    harness.run(|system, world, scripts| {
        let record = system.catalog().quest(quest).unwrap();
        let view = system.condition_view(world, scripts);
        DataFiller
            .fill(&FillRequest {
                quest: record,
                story: None,
                states: &system.states,
                reservations: &system.reservations,
                facts: world.facts,
                world: world.world,
                conditions: &view,
            })
            .into_iter()
            .map(|decision| (decision.alias_id, decision.outcome))
            .collect()
    })
}

fn decision(harness: &mut Harness, quest: &str, alias_id: u32) -> FillOutcome {
    decisions(harness, quest).remove(&alias_id).unwrap()
}

fn unique_actor(alias_id: u32, flags: u32, actor: &str) -> impl FnOnce(Quest) -> Quest {
    let actor = actor.to_owned();
    move |quest| {
        with_alias(
            quest,
            alias_id,
            AliasKind::Reference,
            flags,
            AliasFill::UniqueActor { actor },
        )
    }
}

fn filled_actor(key: &str) -> FillOutcome {
    FillOutcome::Filled(AliasContent::Ref(actor_ref(key)))
}

fn failed(failure: FillFailure) -> FillOutcome {
    FillOutcome::Failed(failure)
}

/// `GetIsID base == 1`, run on the candidate.
fn is_id(base: &str) -> Condition {
    with_params(
        condition(GET_IS_ID, CompareOp::Equal, Comparand::Value(1.0)),
        record_param(base),
        ConditionParam::default(),
    )
}

fn with_conditions(mut quest: Quest, alias_id: u32, conditions: Vec<Condition>) -> Quest {
    quest.aliases.get_mut(&alias_id).unwrap().conditions = conditions;
    quest
}

#[test]
fn a_unique_actor_fills_with_its_one_placed_actor_typed_as_an_actor() {
    let record = unique_actor(1, 0, NPC)(quest(Q1, 0));
    let mut harness = Harness::with_data(vec![record], world(vec![placed(R1, NPC)]), actors(&[R1]));

    assert_eq!(decision(&mut harness, Q1, 1), filled_actor(R1));
}

#[test]
fn a_unique_actor_placed_nowhere_or_twice_fails_by_its_count() {
    let record = unique_actor(2, 0, OTHER_NPC)(unique_actor(1, 0, NPC)(quest(Q1, 0)));
    let mut harness = Harness::with_data(
        vec![record],
        world(vec![placed(R1, NPC), placed(R2, NPC)]),
        actors(&[R1, R2]),
    );

    let outcomes = decisions(&mut harness, Q1);

    assert_eq!(outcomes[&1], failed(FillFailure::Ambiguous { matches: 2 }));
    assert_eq!(outcomes[&2], failed(FillFailure::NoMatch));
}

#[test]
fn the_player_base_fills_with_the_player() {
    let record = unique_actor(1, 0, PLAYER_BASE)(quest(Q1, 0));
    let mut harness = Harness::with_data(vec![record], world(Vec::new()), RefTypes::default());

    assert_eq!(decision(&mut harness, Q1, 1), filled_actor(PLAYER_REF));
}

#[test]
fn an_initially_disabled_reference_needs_allow_disabled() {
    let hidden = PlacedReferenceRow {
        initially_hidden: true,
        ..placed(R1, NPC)
    };
    let record = unique_actor(2, ALLOW_DISABLED, NPC)(unique_actor(1, 0, NPC)(quest(Q1, 0)));
    let mut harness = Harness::with_data(vec![record], world(vec![hidden]), actors(&[R1]));

    let outcomes = decisions(&mut harness, Q1);

    assert_eq!(outcomes[&1], failed(FillFailure::InitiallyDisabled));
    assert_eq!(outcomes[&2], filled_actor(R1));
}

#[test]
fn an_actor_that_starts_dead_needs_allow_dead() {
    let dead = PlacedReferenceRow {
        record_flags: Some(STARTS_DEAD),
        ..placed(R1, NPC)
    };
    let record = unique_actor(2, ALLOW_DEAD, NPC)(unique_actor(1, 0, NPC)(quest(Q1, 0)));
    let mut harness = Harness::with_data(vec![record], world(vec![dead]), actors(&[R1]));

    let outcomes = decisions(&mut harness, Q1);

    assert_eq!(outcomes[&1], failed(FillFailure::Dead));
    assert_eq!(outcomes[&2], filled_actor(R1));
}

#[test]
fn a_reference_another_quest_reserves_needs_allow_reserved() {
    let reserving = with_alias(
        quest(Q2, 0),
        1,
        AliasKind::Reference,
        RESERVES,
        AliasFill::Forced {
            reference: R1.into(),
        },
    );
    let record = unique_actor(2, ALLOW_RESERVED, NPC)(unique_actor(1, 0, NPC)(quest(Q1, 0)));
    let mut harness = Harness::with_data(
        vec![record, reserving],
        world(vec![placed(R1, NPC)]),
        actors(&[R1]),
    );
    harness.start(Q2).unwrap();

    let outcomes = decisions(&mut harness, Q1);

    assert_eq!(outcomes[&1], failed(FillFailure::Reserved));
    assert_eq!(outcomes[&2], filled_actor(R1));
}

/// A specific location `L1` (alias 1), then three searches for the marker type in it.
fn marker_quest(third_flags: u32) -> Quest {
    let search = || AliasFill::LocationAliasRef {
        location_alias: 1,
        keyword: None,
        ref_type: MARKER_TYPE.into(),
    };
    let record = with_alias(
        quest(Q1, 0),
        1,
        AliasKind::Location,
        0,
        AliasFill::SpecificLocation {
            location: L1.into(),
        },
    );
    let record = with_alias(record, 2, AliasKind::Reference, 0, search());
    let record = with_alias(record, 3, AliasKind::Reference, 0, search());
    with_alias(record, 4, AliasKind::Reference, third_flags, search())
}

fn marker_harness(third_flags: u32) -> Harness {
    let world = WorldFacts::build(
        &rows(vec![placed(M1, STATIC), placed(M2, STATIC)]),
        &markers_in_child_location(),
    );
    Harness::with_data(vec![marker_quest(third_flags)], world, RefTypes::default())
}

#[test]
fn a_location_alias_reference_takes_markers_of_its_type_from_the_location_and_its_children() {
    let outcomes = decisions(&mut marker_harness(0), Q1);

    assert_eq!(
        outcomes[&1],
        FillOutcome::Filled(AliasContent::Location(LocationKey::new(L1)))
    );
    assert_eq!(outcomes[&2], filled_ref(M1));
    assert_eq!(outcomes[&3], filled_ref(M2));
}

#[test]
fn a_search_skips_references_the_quest_holds_unless_reuse_is_allowed() {
    let without_reuse = decisions(&mut marker_harness(0), Q1);
    let with_reuse = decisions(&mut marker_harness(ALLOW_REUSE), Q1);

    assert_eq!(without_reuse[&4], failed(FillFailure::NoMatch));
    assert_eq!(with_reuse[&4], filled_ref(M1));
}

#[test]
fn an_external_alias_takes_what_the_source_holds_and_fails_while_it_is_empty() {
    let source = with_alias(
        quest(Q2, 0),
        5,
        AliasKind::Reference,
        0,
        AliasFill::Forced {
            reference: R1.into(),
        },
    );
    let record = with_alias(
        quest(Q1, 0),
        1,
        AliasKind::Reference,
        0,
        AliasFill::External {
            quest: Q2.into(),
            alias: 5,
        },
    );
    let mut harness = Harness::with_data(
        vec![record, source],
        world(vec![placed(R1, STATIC)]),
        RefTypes::default(),
    );

    let before = decision(&mut harness, Q1, 1);
    harness.start(Q2).unwrap();
    let after = decision(&mut harness, Q1, 1);

    assert_eq!(
        before,
        failed(FillFailure::SourceEmpty { alias: ak(Q2, 5) })
    );
    assert_eq!(after, filled_ref(R1));
}

#[test]
fn an_alias_location_takes_the_location_of_the_reference_aliases_cell() {
    let record = with_alias(
        unique_actor(1, 0, NPC)(quest(Q1, 0)),
        2,
        AliasKind::Location,
        0,
        AliasFill::AliasLocation {
            reference_alias: 1,
            keyword: None,
        },
    );
    let mut harness = Harness::with_data(vec![record], world(vec![placed(R1, NPC)]), actors(&[R1]));

    assert_eq!(
        decision(&mut harness, Q1, 2),
        FillOutcome::Filled(AliasContent::Location(LocationKey::new(L2)))
    );
}

#[test]
fn a_conditions_alias_takes_the_first_persistent_reference_that_passes() {
    let record = with_conditions(
        with_alias(
            quest(Q1, 0),
            1,
            AliasKind::Reference,
            0,
            AliasFill::Conditions,
        ),
        1,
        vec![is_id(OTHER_NPC)],
    );
    let mut harness = Harness::with_data(
        vec![record],
        world(vec![
            placed(R1, NPC),
            placed(R2, OTHER_NPC),
            placed(R3, OTHER_NPC),
        ]),
        actors(&[R1, R2, R3]),
    );

    assert_eq!(decision(&mut harness, Q1, 1), filled_actor(R2));
}

#[test]
fn a_candidate_whose_conditions_cannot_be_answered_ends_the_search_unanswered() {
    const GET_VALUE: u16 = 14;
    let unanswerable = condition(GET_VALUE, CompareOp::Equal, Comparand::Value(1.0));
    let record = with_conditions(
        with_alias(
            quest(Q1, 0),
            1,
            AliasKind::Reference,
            0,
            AliasFill::Conditions,
        ),
        1,
        vec![unanswerable],
    );
    let mut harness = Harness::with_data(vec![record], world(vec![placed(R1, NPC)]), actors(&[R1]));

    assert_eq!(
        decision(&mut harness, Q1, 1),
        failed(FillFailure::NotPassed {
            function: GET_VALUE
        })
    );
}

#[test]
fn a_search_of_the_loaded_area_waits_for_the_engine_to_hand_it_over() {
    let record = with_alias(
        quest(Q1, 0),
        1,
        AliasKind::Reference,
        IN_LOADED_AREA,
        AliasFill::Conditions,
    );
    let mut harness = Harness::with_data(vec![record], world(vec![placed(R1, NPC)]), actors(&[R1]));

    assert_eq!(
        decision(&mut harness, Q1, 1),
        FillOutcome::Deferred(DeferredFill::NotBuilt)
    );
}

#[test]
fn a_fill_condition_on_an_earlier_alias_reads_what_it_was_given() {
    const RUN_ON_QUEST_ALIAS: u8 = 5;
    let on_alias_one = |base: &str| Condition {
        run_on: RUN_ON_QUEST_ALIAS,
        param3: Some(1),
        ..is_id(base)
    };
    let record = unique_actor(1, 0, NPC)(quest(Q1, 0));
    let record = with_conditions(unique_actor(2, 0, NPC)(record), 2, vec![on_alias_one(NPC)]);
    let record = with_conditions(
        unique_actor(3, 0, NPC)(record),
        3,
        vec![on_alias_one(OTHER_NPC)],
    );
    let mut harness = Harness::with_data(vec![record], world(vec![placed(R1, NPC)]), actors(&[R1]));

    let outcomes = decisions(&mut harness, Q1);

    assert_eq!(outcomes[&2], filled_actor(R1));
    assert_eq!(outcomes[&3], failed(FillFailure::NoMatch));
}

#[test]
fn the_fills_of_later_packages_stay_deferred_by_type() {
    let fills = [
        (
            1,
            AliasKind::Reference,
            AliasFill::NearAlias {
                alias: 0,
                near_type: None,
            },
        ),
        (
            2,
            AliasKind::Reference,
            AliasFill::FromEvent {
                event: None,
                data: None,
            },
        ),
        (
            3,
            AliasKind::Reference,
            AliasFill::Create {
                object: STATIC.into(),
                alias: 0,
                mode: 0,
                level: 0,
            },
        ),
        (
            4,
            AliasKind::Collection,
            AliasFill::Forced {
                reference: R1.into(),
            },
        ),
    ];
    let record = fills
        .into_iter()
        .fold(quest(Q1, 0), |quest, (id, kind, fill)| {
            with_alias(quest, id, kind, 0, fill)
        });
    let mut harness = Harness::with_data(vec![record], world(Vec::new()), RefTypes::default());

    let outcomes: Vec<FillOutcome> = decisions(&mut harness, Q1).into_values().collect();

    assert_eq!(
        outcomes,
        [
            FillOutcome::Deferred(DeferredFill::NearAlias),
            FillOutcome::Deferred(DeferredFill::FromEvent),
            FillOutcome::Deferred(DeferredFill::Create),
            FillOutcome::Deferred(DeferredFill::CollectionMultiFill),
        ]
    );
}
