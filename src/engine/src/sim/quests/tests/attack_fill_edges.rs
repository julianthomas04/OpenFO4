//! Attacks on the data filler: what an unanswerable condition does to a search, the Allow flags
//! on searches, closest-first order, dependencies between aliases of one quest, optional and
//! required aliases at the start, and that every alias gets a decision.

use std::collections::BTreeMap;

use crate::assets::db::conditions::{Comparand, CompareOp, Condition, ConditionParam};
use crate::assets::db::quest_world::{
    CellRow, LocationRow, NpcRow, PlacedReferenceRow, QuestWorldRows,
};
use crate::assets::db::quests::{AliasFill, Quest, QuestCatalog};
use crate::conditions::test_support::{condition, record_param, with_params};
use crate::conditions::{GET_IN_CURRENT_LOCATION, GET_IS_ID, HAS_KEYWORD, PLAYER_BASE, PLAYER_REF};
use crate::sim::quests::errors::{AliasFillCause, DeferredFill, FillFailure, StartError};
use crate::sim::quests::facts::RefTypes;
use crate::sim::quests::fill::{AliasDecision, AliasFiller, DataFiller, FillOutcome, FillRequest};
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
const KEYWORD: &str = "000C08:Test.esm";
const UNRELATED_LOCATION: &str = "000A09:Test.esm";

const ALLOW_DEAD: u32 = 0x10;
const ALLOW_DISABLED: u32 = 0x80;
const ALLOW_RESERVED: u32 = 0x200;
const MATCHING_REF_CLOSEST: u32 = 0x2000;
const MATCHING_REF_ACTORS_ONLY: u32 = 0x40000;
const STARTS_DEAD: u32 = 0x200;

fn placed(key: &str, base: &str) -> PlacedReferenceRow {
    PlacedReferenceRow {
        form_key: key.into(),
        base: base.into(),
        cell: Some(CELL.into()),
        persistent: true,
        initially_hidden: false,
        record_flags: Some(0),
        position: Some([0.0; 3]),
    }
}

fn at(key: &str, base: &str, position: [f64; 3]) -> PlacedReferenceRow {
    PlacedReferenceRow {
        position: Some(position),
        ..placed(key, base)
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

fn location(key: &str, parent: Option<&str>) -> LocationRow {
    LocationRow {
        form_key: key.into(),
        parent: parent.map(Into::into),
        keywords: Vec::new(),
    }
}

/// `L1` with child `L2`; the test cell is in `cell_location`.
fn rows(
    references: Vec<PlacedReferenceRow>,
    npcs: Vec<NpcRow>,
    locations: Vec<LocationRow>,
    cell_location: &str,
) -> QuestWorldRows {
    QuestWorldRows {
        references,
        cells: vec![CellRow {
            form_key: CELL.into(),
            worldspace: Some(WORLDSPACE.into()),
            interior: false,
            location: Some(cell_location.into()),
            grid: None,
            persistent: false,
        }],
        locations,
        npcs,
        ..QuestWorldRows::default()
    }
}

fn harness_on(quests: Vec<Quest>, rows: &QuestWorldRows, actors: &[&str]) -> Harness {
    Harness::with_data(
        quests,
        WorldFacts::build(rows, &QuestCatalog::default()),
        RefTypes::new(actors.iter().map(|key| RefKey::new(*key))),
    )
}

/// Two NPC bases, `L1` with child `L2`, the cell in `L2`.
fn harness_for(
    quests: Vec<Quest>,
    references: Vec<PlacedReferenceRow>,
    actors: &[&str],
) -> Harness {
    let world = rows(
        references,
        vec![npc(NPC), npc(OTHER_NPC)],
        vec![location(L1, None), location(L2, Some(L1))],
        L2,
    );
    harness_on(quests, &world, actors)
}

fn fill_all(harness: &mut Harness, quest: &str) -> Vec<AliasDecision> {
    harness.run(|system, world, scripts| {
        let record = system.catalog().quest(quest).unwrap();
        let view = system.condition_view(world, scripts);
        DataFiller.fill(&FillRequest {
            quest: record,
            story: None,
            states: &system.states,
            reservations: &system.reservations,
            facts: world.facts,
            world: world.world,
            conditions: &view,
        })
    })
}

fn decisions(harness: &mut Harness, quest: &str) -> BTreeMap<u32, FillOutcome> {
    fill_all(harness, quest)
        .into_iter()
        .map(|decision| (decision.alias_id, decision.outcome))
        .collect()
}

fn failed(failure: FillFailure) -> FillOutcome {
    FillOutcome::Failed(failure)
}

fn filled_actor(key: &str) -> FillOutcome {
    FillOutcome::Filled(AliasContent::Ref(actor_ref(key)))
}

fn filled_location(key: &str) -> FillOutcome {
    FillOutcome::Filled(AliasContent::Location(LocationKey::new(key)))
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

fn with_closest_anchor(mut quest: Quest, alias_id: u32, anchor: u32) -> Quest {
    quest.aliases.get_mut(&alias_id).unwrap().closest_to_alias = Some(anchor);
    quest
}

fn search(quest: Quest, alias_id: u32, flags: u32, conditions: Vec<Condition>) -> Quest {
    let quest = with_alias(
        quest,
        alias_id,
        AliasKind::Reference,
        flags,
        AliasFill::Conditions,
    );
    with_conditions(quest, alias_id, conditions)
}

fn unique_actor(quest: Quest, alias_id: u32, flags: u32, actor: &str) -> Quest {
    with_alias(
        quest,
        alias_id,
        AliasKind::Reference,
        flags,
        AliasFill::UniqueActor {
            actor: actor.to_owned(),
        },
    )
}

fn specific_location(quest: Quest, alias_id: u32, location: &str) -> Quest {
    with_alias(
        quest,
        alias_id,
        AliasKind::Location,
        0,
        AliasFill::SpecificLocation {
            location: location.to_owned(),
        },
    )
}

#[test]
fn a_candidate_an_answered_condition_rules_out_does_not_end_the_search_unanswered() {
    // R1 fails GetIsID for certain, and HasKeyword cannot be answered for it. The unanswered
    // condition cannot make R1 pass, so the search must go on to R2, which passes both.
    let has_keyword = with_params(
        condition(HAS_KEYWORD, CompareOp::Equal, Comparand::Value(1.0)),
        record_param(KEYWORD),
        ConditionParam::default(),
    );
    let record = search(quest(Q1, 0), 1, 0, vec![is_id(OTHER_NPC), has_keyword]);
    let world = rows(
        vec![placed(R1, NPC), placed(R2, OTHER_NPC)],
        vec![
            npc(NPC),
            NpcRow {
                keywords: Some(vec![KEYWORD.into()]),
                ..npc(OTHER_NPC)
            },
        ],
        vec![location(L1, None), location(L2, Some(L1))],
        L2,
    );
    let mut harness = harness_on(vec![record], &world, &[R1, R2]);

    assert_eq!(decisions(&mut harness, Q1)[&1], filled_actor(R2));
}

#[test]
fn an_initially_disabled_candidate_is_skipped_unless_the_alias_allows_it() {
    let hidden = PlacedReferenceRow {
        initially_hidden: true,
        ..placed(R1, NPC)
    };
    let pick = |flags| {
        let record = search(quest(Q1, 0), 1, flags, vec![is_id(NPC)]);
        let mut harness = harness_for(
            vec![record],
            vec![hidden.clone(), placed(R2, NPC)],
            &[R1, R2],
        );
        decisions(&mut harness, Q1).remove(&1).unwrap()
    };

    assert_eq!(pick(0), filled_actor(R2));
    assert_eq!(pick(ALLOW_DISABLED), filled_actor(R1));
}

#[test]
fn an_actor_that_starts_dead_is_skipped_unless_the_alias_allows_it() {
    let dead = PlacedReferenceRow {
        record_flags: Some(STARTS_DEAD),
        ..placed(R1, NPC)
    };
    let pick = |flags| {
        let record = search(quest(Q1, 0), 1, flags, vec![is_id(NPC)]);
        let mut harness = harness_for(vec![record], vec![dead.clone(), placed(R2, NPC)], &[R1, R2]);
        decisions(&mut harness, Q1).remove(&1).unwrap()
    };

    assert_eq!(pick(0), filled_actor(R2));
    assert_eq!(pick(ALLOW_DEAD), filled_actor(R1));
}

#[test]
fn a_reference_another_quest_reserves_is_skipped_by_a_search_unless_the_alias_allows_it() {
    let reserving = with_alias(
        quest(Q2, 0),
        1,
        AliasKind::Reference,
        RESERVES,
        AliasFill::Forced {
            reference: R1.into(),
        },
    );
    let pick = |flags| {
        let record = search(quest(Q1, 0), 1, flags, vec![is_id(NPC)]);
        let mut harness = harness_for(
            vec![record, reserving.clone()],
            vec![placed(R1, NPC), placed(R2, NPC)],
            &[R1, R2],
        );
        harness.start(Q2).unwrap();
        decisions(&mut harness, Q1).remove(&1).unwrap()
    };

    assert_eq!(pick(0), filled_actor(R2));
    assert_eq!(pick(ALLOW_RESERVED), filled_actor(R1));
}

#[test]
fn an_external_alias_may_take_the_reference_its_own_source_reserves() {
    // Contested: the filler treats the source quest's reservation as another quest's. The rules
    // file does not mark this as a reading to measure.
    let source = with_alias(
        quest(Q2, 0),
        1,
        AliasKind::Reference,
        RESERVES,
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
            alias: 1,
        },
    );
    let mut harness = harness_for(vec![record, source], vec![placed(R1, STATIC)], &[]);
    harness.start(Q2).unwrap();

    assert_eq!(decisions(&mut harness, Q1)[&1], filled_ref(R1));
}

#[test]
fn a_search_finds_persistent_references_only() {
    let loaded_only = PlacedReferenceRow {
        persistent: false,
        ..placed(R1, NPC)
    };
    let record = search(quest(Q1, 0), 1, 0, vec![is_id(NPC)]);
    let mut harness = harness_for(vec![record], vec![loaded_only, placed(R2, NPC)], &[R1, R2]);

    assert_eq!(decisions(&mut harness, Q1)[&1], filled_actor(R2));
}

#[test]
fn an_actors_only_search_skips_a_reference_the_facts_do_not_know_as_an_actor() {
    let record = search(quest(Q1, 0), 1, MATCHING_REF_ACTORS_ONLY, vec![is_id(NPC)]);
    let mut harness = harness_for(vec![record], vec![placed(R1, NPC), placed(R2, NPC)], &[R2]);

    assert_eq!(decisions(&mut harness, Q1)[&1], filled_actor(R2));
}

/// Anchor `R1` at the origin as alias 1, then a closest search as alias 2.
fn closest_quest() -> Quest {
    let anchored = with_alias(
        quest(Q1, 0),
        1,
        AliasKind::Reference,
        0,
        AliasFill::Forced {
            reference: R1.into(),
        },
    );
    let closest = search(anchored, 2, MATCHING_REF_CLOSEST, vec![is_id(STATIC)]);
    with_closest_anchor(closest, 2, 1)
}

#[test]
fn a_closest_search_takes_the_nearest_candidate_not_the_first_in_key_order() {
    let mut harness = harness_for(
        vec![closest_quest()],
        vec![
            at(R1, STATIC, [0.0, 0.0, 0.0]),
            at(R2, STATIC, [100.0, 0.0, 0.0]),
            at(R3, STATIC, [10.0, 0.0, 0.0]),
        ],
        &[],
    );

    assert_eq!(decisions(&mut harness, Q1)[&2], filled_ref(R3));
}

#[test]
fn a_closest_search_keeps_key_order_among_equally_distant_candidates() {
    let mut harness = harness_for(
        vec![closest_quest()],
        vec![
            at(R1, STATIC, [0.0, 0.0, 0.0]),
            at(R2, STATIC, [10.0, 0.0, 0.0]),
            at(R3, STATIC, [0.0, 10.0, 0.0]),
        ],
        &[],
    );

    assert_eq!(decisions(&mut harness, Q1)[&2], filled_ref(R2));
}

#[test]
fn a_closest_search_reads_an_empty_anchor_as_a_missing_source() {
    let anchored = unique_actor(quest(Q1, 0), 1, 0, NPC);
    let record = with_closest_anchor(
        search(anchored, 2, MATCHING_REF_CLOSEST, vec![is_id(STATIC)]),
        2,
        1,
    );
    let mut harness = harness_for(vec![record], vec![placed(R2, STATIC)], &[]);

    assert_eq!(
        decisions(&mut harness, Q1)[&2],
        failed(FillFailure::SourceEmpty { alias: ak(Q1, 1) })
    );
}

#[test]
fn a_closest_search_anchored_on_the_player_waits_for_the_player_s_position() {
    let anchored = unique_actor(quest(Q1, 0), 1, 0, PLAYER_BASE);
    let record = with_closest_anchor(
        search(anchored, 2, MATCHING_REF_CLOSEST, vec![is_id(STATIC)]),
        2,
        1,
    );
    let mut harness = harness_for(vec![record], vec![placed(R2, STATIC)], &[]);

    let outcomes = decisions(&mut harness, Q1);

    assert_eq!(outcomes[&1], filled_actor(PLAYER_REF));
    assert_eq!(outcomes[&2], FillOutcome::Deferred(DeferredFill::NotBuilt));
}

#[test]
fn a_closest_search_without_an_anchor_alias_stays_unbuilt() {
    let record = search(quest(Q1, 0), 1, MATCHING_REF_CLOSEST, vec![is_id(STATIC)]);
    let mut harness = harness_for(vec![record], vec![placed(R2, STATIC)], &[]);

    assert_eq!(
        decisions(&mut harness, Q1)[&1],
        FillOutcome::Deferred(DeferredFill::NotBuilt)
    );
}

#[test]
fn an_alias_that_reads_a_later_alias_fails_as_reading_an_empty_source() {
    let search_in_later = with_alias(
        quest(Q1, 0),
        1,
        AliasKind::Reference,
        0,
        AliasFill::LocationAliasRef {
            location_alias: 2,
            keyword: None,
            ref_type: MARKER_TYPE.into(),
        },
    );
    let record = specific_location(search_in_later, 2, L1);
    let mut harness = harness_for(vec![record], Vec::new(), &[]);

    let outcomes = decisions(&mut harness, Q1);

    assert_eq!(
        outcomes[&1],
        failed(FillFailure::SourceEmpty { alias: ak(Q1, 2) })
    );
    assert_eq!(outcomes[&2], filled_location(L1));
}

#[test]
fn an_empty_location_source_empties_every_alias_that_reads_it() {
    let external = with_alias(
        quest(Q1, 0),
        1,
        AliasKind::Location,
        0,
        AliasFill::External {
            quest: Q2.into(),
            alias: 5,
        },
    );
    let record = with_alias(
        external,
        2,
        AliasKind::Reference,
        0,
        AliasFill::LocationAliasRef {
            location_alias: 1,
            keyword: None,
            ref_type: MARKER_TYPE.into(),
        },
    );
    let mut harness = harness_for(vec![record], Vec::new(), &[]);

    let outcomes = decisions(&mut harness, Q1);

    assert_eq!(
        outcomes[&1],
        failed(FillFailure::SourceEmpty { alias: ak(Q2, 5) })
    );
    assert_eq!(
        outcomes[&2],
        failed(FillFailure::SourceEmpty { alias: ak(Q1, 1) })
    );
}

#[test]
fn an_external_alias_of_the_wrong_kind_for_what_the_source_holds_fails_by_no_match() {
    let source = specific_location(quest(Q2, 0), 5, L1);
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
    let mut harness = harness_for(vec![record, source], Vec::new(), &[]);
    harness.start(Q2).unwrap();

    assert_eq!(
        decisions(&mut harness, Q1)[&1],
        failed(FillFailure::NoMatch)
    );
}

#[test]
fn an_alias_location_of_a_reference_in_no_location_has_no_match_and_of_an_unknown_one_waits() {
    let nowhere = PlacedReferenceRow {
        cell: None,
        ..placed(R1, NPC)
    };
    let alias_location = |source: u32| AliasFill::AliasLocation {
        reference_alias: source,
        keyword: None,
    };
    let record = with_alias(
        quest(Q1, 0),
        1,
        AliasKind::Reference,
        0,
        AliasFill::Forced {
            reference: R1.into(),
        },
    );
    let record = with_alias(record, 2, AliasKind::Location, 0, alias_location(1));
    let record = with_alias(
        record,
        3,
        AliasKind::Reference,
        0,
        AliasFill::Forced {
            reference: R3.into(),
        },
    );
    let record = with_alias(record, 4, AliasKind::Location, 0, alias_location(3));
    let mut harness = harness_for(vec![record], vec![nowhere], &[R1]);

    let outcomes = decisions(&mut harness, Q1);

    assert_eq!(outcomes[&2], failed(FillFailure::NoMatch));
    assert_eq!(outcomes[&4], FillOutcome::Deferred(DeferredFill::NotBuilt));
}

/// Locations that are each other's parent, the cell in `L1`.
fn looping_locations() -> QuestWorldRows {
    rows(
        vec![placed(R1, NPC)],
        vec![npc(NPC)],
        vec![location(L1, Some(L2)), location(L2, Some(L1))],
        L1,
    )
}

fn in_location(location: &str) -> Condition {
    with_params(
        condition(
            GET_IN_CURRENT_LOCATION,
            CompareOp::Equal,
            Comparand::Value(1.0),
        ),
        record_param(location),
        ConditionParam::default(),
    )
}

#[test]
fn locations_that_are_each_other_s_parent_end_the_walk_up_the_chain() {
    let asked = |location| {
        let record = with_conditions(
            unique_actor(quest(Q1, 0), 1, 0, NPC),
            1,
            vec![in_location(location)],
        );
        let mut harness = harness_on(vec![record], &looping_locations(), &[R1]);
        decisions(&mut harness, Q1).remove(&1).unwrap()
    };

    assert_eq!(asked(L2), filled_actor(R1));
    assert_eq!(asked(UNRELATED_LOCATION), failed(FillFailure::NoMatch));
}

#[test]
fn locations_that_are_each_other_s_parent_end_the_search_for_a_marker_below_them() {
    let record = with_alias(
        specific_location(quest(Q1, 0), 1, L1),
        2,
        AliasKind::Reference,
        0,
        AliasFill::LocationAliasRef {
            location_alias: 1,
            keyword: None,
            ref_type: MARKER_TYPE.into(),
        },
    );
    let mut harness = harness_on(vec![record], &looping_locations(), &[]);

    assert_eq!(
        decisions(&mut harness, Q1)[&2],
        failed(FillFailure::NoMatch)
    );
}

#[test]
fn an_optional_alias_that_cannot_fill_lets_the_quest_start_and_keeps_its_reason() {
    let record = specific_location(unique_actor(quest(Q1, 0), 1, OPTIONAL, NPC), 2, L1);
    let mut harness = harness_for(vec![record], Vec::new(), &[]);

    harness.start(Q1).unwrap();

    assert!(harness.state(Q1).is_running());
    assert_eq!(
        harness.state(Q1).unfilled_optional,
        BTreeMap::from([(1, AliasFillCause::Failed(FillFailure::NoMatch))])
    );
    assert_eq!(
        harness.state(Q1).aliases.get(&2),
        Some(&AliasContent::Location(LocationKey::new(L1)))
    );
}

#[test]
fn an_optional_alias_with_a_fill_not_built_keeps_the_deferral_by_type() {
    let near = with_alias(
        quest(Q1, 0),
        1,
        AliasKind::Reference,
        OPTIONAL,
        AliasFill::NearAlias {
            alias: 0,
            near_type: None,
        },
    );
    let mut harness = harness_for(vec![near], Vec::new(), &[]);

    harness.start(Q1).unwrap();

    assert_eq!(
        harness.state(Q1).unfilled_optional,
        BTreeMap::from([(1, AliasFillCause::Deferred(DeferredFill::NearAlias))])
    );
}

#[test]
fn a_required_alias_that_cannot_fill_blocks_the_start_and_names_its_reason() {
    let record = unique_actor(quest(Q1, 0), 1, 0, NPC);
    let mut harness = harness_for(vec![record], Vec::new(), &[]);

    assert_eq!(
        harness.start(Q1),
        Err(StartError::AliasNotFilled {
            alias: ak(Q1, 1),
            cause: AliasFillCause::Failed(FillFailure::NoMatch),
        })
    );
    assert!(!harness.state(Q1).is_running());
    assert_eq!(harness.events(), Vec::new());
}

#[test]
fn every_alias_of_a_quest_gets_one_decision_in_record_order_whatever_its_fill() {
    let marker_search = AliasFill::LocationAliasRef {
        location_alias: 5,
        keyword: None,
        ref_type: MARKER_TYPE.into(),
    };
    let record = with_alias(quest(Q1, 0), 1, AliasKind::Reference, 0, AliasFill::None);
    let record = with_alias(
        record,
        2,
        AliasKind::Reference,
        0,
        AliasFill::Forced {
            reference: R1.into(),
        },
    );
    let record = unique_actor(record, 3, 0, NPC);
    let record = with_alias(
        record,
        4,
        AliasKind::Reference,
        0,
        AliasFill::External {
            quest: Q2.into(),
            alias: 9,
        },
    );
    let record = specific_location(record, 5, L1);
    let record = with_alias(
        record,
        6,
        AliasKind::Location,
        0,
        AliasFill::AliasLocation {
            reference_alias: 2,
            keyword: None,
        },
    );
    let record = with_alias(record, 7, AliasKind::Reference, 0, marker_search);
    let record = search(record, 8, 0, vec![is_id(NPC)]);
    let record = with_alias(record, 9, AliasKind::Location, 0, AliasFill::Conditions);
    let record = with_alias(
        record,
        10,
        AliasKind::Reference,
        0,
        AliasFill::NearAlias {
            alias: 0,
            near_type: None,
        },
    );
    let record = with_alias(
        record,
        11,
        AliasKind::Reference,
        0,
        AliasFill::Create {
            object: STATIC.into(),
            alias: 0,
            mode: 0,
            level: 0,
        },
    );
    let record = with_alias(
        record,
        12,
        AliasKind::Reference,
        0,
        AliasFill::FromEvent {
            event: None,
            data: None,
        },
    );
    let record = with_alias(record, 13, AliasKind::Collection, 0, AliasFill::Conditions);
    let mut harness = harness_for(vec![record], vec![placed(R1, NPC)], &[R1]);

    let ids: Vec<u32> = fill_all(&mut harness, Q1)
        .iter()
        .map(|decision| decision.alias_id)
        .collect();

    assert_eq!(ids, (1..=13).collect::<Vec<u32>>());
}
