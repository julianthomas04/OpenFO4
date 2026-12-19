//! Attacks on the collection alias fill: search order and the cap, reservations across members
//! and aliases, a collection as the source of another alias, the collection natives after the
//! fill, the events of a start and a stop, and the targets of a collection objective.

use std::collections::HashMap;

use crate::assets::db::conditions::{Comparand, CompareOp, Condition, ConditionParam};
use crate::assets::db::globals::GlobalTable;
use crate::assets::db::quest_world::{LocationRow, NpcRow, PlacedReferenceRow, QuestWorldRows};
use crate::assets::db::quests::{
    AliasFill, LocationRefEntry, LocationRefList, ObjectiveTarget, Quest, QuestCatalog,
};
use crate::bethesda_space::position_to_engine;
use crate::conditions::test_support::{condition, record_param, with_params};
use crate::conditions::{HAS_KEYWORD, LOCATION_HAS_KEYWORD, PLAYER_BASE};
use crate::sim::globals::GlobalStore;
use crate::sim::pipboy::PipBoyAction;
use crate::sim::quests::ScriptContext;
use crate::sim::quests::errors::{AliasError, AliasFillCause, FillFailure, StartError};
use crate::sim::quests::events::{AliasTarget, QuestEvent};
use crate::sim::quests::facts::RefTypes;
use crate::sim::quests::fill::FillOutcome;
use crate::sim::quests::keys::{AliasKind, RefKey};
use crate::sim::quests::state::AliasContent;
use crate::sim::quests::test_support::*;
use crate::sim::quests::world_facts::WorldFacts;
use crate::sim::{EyeHeights, PlayerMovement, SimCommand, SimWorld, WorldClock};

use super::fill::{
    ALLOW_REUSE, M1, M2, MARKER_TYPE, NPC, OTHER_NPC, STATIC, actors, decisions, failed, is_id,
    placed, rows, with_conditions, world,
};

const R4: &str = "000904:Test.esm";
const KEYWORD: &str = "000C08:Test.esm";
const OTHER_KEYWORD: &str = "000C09:Test.esm";
const ACTORS_ONLY: u32 = 0x40000;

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

/// A conditions collection of the actors of `OTHER_NPC`.
fn other_npcs(quest: Quest, alias_id: u32, flags: u32, cap: Option<u32>) -> Quest {
    with_conditions(
        collection(quest, alias_id, flags, cap, AliasFill::Conditions),
        alias_id,
        vec![is_id(OTHER_NPC)],
    )
}

fn held(keys: &[&str]) -> FillOutcome {
    FillOutcome::Filled(AliasContent::Collection(
        keys.iter().map(|key| actor_ref(key)).collect(),
    ))
}

fn objects(keys: &[&str]) -> FillOutcome {
    FillOutcome::Filled(AliasContent::Collection(
        keys.iter().map(|key| object_ref(key)).collect(),
    ))
}

/// `R1` and `R3` of `OTHER_NPC` and `R2` of `NPC`.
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

fn decide(record: Quest, world: (WorldFacts, RefTypes), alias_id: u32) -> FillOutcome {
    let mut harness = Harness::with_data(vec![record], world.0, world.1);
    decisions(&mut harness, Q1).remove(&alias_id).unwrap()
}

fn filled(quest: &str, alias_id: u32, key: &str) -> QuestEvent {
    QuestEvent::AliasFilled {
        alias: ak(quest, alias_id),
        target: AliasTarget::Ref(actor_ref(key)),
    }
}

fn cleared(quest: &str, alias_id: u32, key: &str) -> QuestEvent {
    QuestEvent::AliasCleared {
        alias: ak(quest, alias_id),
        target: AliasTarget::Ref(actor_ref(key)),
    }
}

fn marker_entry(ord: u32, reference: &str) -> LocationRefEntry {
    LocationRefEntry {
        list: LocationRefList::Static,
        ord,
        is_actor: Some(false),
        reference: Some(reference.into()),
        ref_type: Some(MARKER_TYPE.into()),
        at_location: None,
        grid: None,
        actor_base: None,
    }
}

/// A quest whose collection 2 takes the markers of the location `L1` and below.
fn marker_collection(cap: Option<u32>) -> Quest {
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
}

fn marker_world(entries: Vec<(&str, Vec<LocationRefEntry>)>) -> (WorldFacts, RefTypes) {
    let catalog = QuestCatalog {
        location_entries: entries
            .into_iter()
            .map(|(location, list)| (location.to_owned(), list))
            .collect(),
        ..QuestCatalog::default()
    };
    (
        WorldFacts::build(
            &rows(vec![placed(M1, STATIC), placed(M2, STATIC)]),
            &catalog,
        ),
        RefTypes::default(),
    )
}

#[test]
fn the_members_follow_the_key_order_of_the_search_not_the_order_of_the_rows() {
    let reversed = (
        world(vec![
            placed(R3, OTHER_NPC),
            placed(R2, OTHER_NPC),
            placed(R1, OTHER_NPC),
        ]),
        actors(&[R1, R2, R3]),
    );

    let outcome = decide(other_npcs(quest(Q1, 0), 1, 0, None), reversed, 1);

    assert_eq!(outcome, held(&[R1, R2, R3]));
}

#[test]
fn the_cap_counts_the_members_taken_and_not_the_candidates_scanned() {
    let hidden = PlacedReferenceRow {
        initially_hidden: true,
        ..placed(R1, OTHER_NPC)
    };
    let world = || {
        (
            world(vec![
                hidden.clone(),
                placed(R2, OTHER_NPC),
                placed(R3, OTHER_NPC),
                placed(R4, OTHER_NPC),
            ]),
            actors(&[R1, R2, R3, R4]),
        )
    };

    let capped = decide(other_npcs(quest(Q1, 0), 1, 0, Some(2)), world(), 1);
    let beyond = decide(other_npcs(quest(Q1, 0), 1, 0, Some(u32::MAX)), world(), 1);

    assert_eq!(capped, held(&[R2, R3]));
    assert_eq!(beyond, held(&[R2, R3, R4]));
}

/// Placed actors in the given order, each with its base: `NPC` carries `KEYWORD`, `OTHER_NPC`
/// carries no keyword. `HasKeyword(KEYWORD)` passes for the first and stays unanswered for the
/// second, whose absence of the keyword no fact states.
fn keyword_world_of(placements: &[(&str, &str)]) -> (WorldFacts, RefTypes) {
    let npc = |form_key: &str, keywords: Vec<String>| NpcRow {
        form_key: form_key.into(),
        race: None,
        voice_type: None,
        flags: Some(0),
        template: None,
        template_flags: Some(0),
        keywords: Some(keywords),
    };
    let references = placements
        .iter()
        .map(|(reference, base)| placed(reference, base))
        .collect();
    let keys: Vec<&str> = placements.iter().map(|(reference, _)| *reference).collect();
    let mut data = rows(references);
    data.npcs = vec![npc(NPC, vec![KEYWORD.into()]), npc(OTHER_NPC, Vec::new())];
    (
        WorldFacts::build(&data, &QuestCatalog::default()),
        actors(&keys),
    )
}

/// `GetIsID player == 0`: the player, a candidate of every search whose keywords no fact answers,
/// is answered out of the scan, so the contrast between the actors stays the one under test.
fn not_the_player() -> Condition {
    Condition {
        comparand: Comparand::Value(0.0),
        ..is_id(PLAYER_BASE)
    }
}

fn has_keyword_collection(cap: Option<u32>) -> Quest {
    let has_keyword = with_params(
        condition(HAS_KEYWORD, CompareOp::Equal, Comparand::Value(1.0)),
        record_param(KEYWORD),
        ConditionParam::default(),
    );
    with_conditions(
        collection(quest(Q1, 0), 1, ACTORS_ONLY, cap, AliasFill::Conditions),
        1,
        vec![has_keyword, not_the_player()],
    )
}

/// Changed by the engine decision of commit fb617df7: a collection skips a candidate whose
/// conditions cannot be answered. Evidence: vanilla filled the `Workshops` collection of
/// `WorkshopParent` with 37 references (job 20261215-0054-quests_core_rerun), while the old abort
/// let one unanswerable candidate, the player, empty the whole collection.
#[test]
fn a_collection_skips_a_candidate_that_cannot_be_answered_and_goes_on() {
    let world = || keyword_world_of(&[(R1, NPC), (R2, OTHER_NPC), (R3, NPC)]);

    let uncapped = decide(has_keyword_collection(None), world(), 1);
    let capped = decide(has_keyword_collection(Some(1)), world(), 1);

    assert_eq!(uncapped, held(&[R1, R3]));
    assert_eq!(capped, held(&[R1]));
}

#[test]
fn a_collection_whose_every_candidate_is_unanswered_fills_empty() {
    let world = keyword_world_of(&[(R1, OTHER_NPC), (R2, OTHER_NPC)]);

    assert_eq!(decide(has_keyword_collection(None), world, 1), held(&[]));
}

#[test]
fn a_single_fill_still_ends_unanswered_on_an_unanswered_candidate_before_a_passing_one() {
    let has_keyword = with_params(
        condition(HAS_KEYWORD, CompareOp::Equal, Comparand::Value(1.0)),
        record_param(KEYWORD),
        ConditionParam::default(),
    );
    let record = with_conditions(
        with_alias(
            quest(Q1, 0),
            1,
            AliasKind::Reference,
            ACTORS_ONLY,
            AliasFill::Conditions,
        ),
        1,
        vec![has_keyword, not_the_player()],
    );
    let world = keyword_world_of(&[(R1, OTHER_NPC), (R2, NPC)]);

    assert_eq!(
        decide(record, world, 1),
        failed(FillFailure::NotPassed {
            function: HAS_KEYWORD
        })
    );
}

#[test]
fn a_location_collection_searches_the_location_before_its_children_and_the_cap_takes_the_first() {
    let entries = || {
        marker_world(vec![
            (L1, vec![marker_entry(0, M2)]),
            (L2, vec![marker_entry(0, M1)]),
        ])
    };

    let all = decide(marker_collection(None), entries(), 2);
    let first = decide(marker_collection(Some(1)), entries(), 2);

    assert_eq!(all, objects(&[M2, M1]));
    assert_eq!(first, objects(&[M2]));
}

/// The skip holds for every collection fill type, here a location alias reference: the same
/// engine decision of commit fb617df7, evidence as above.
#[test]
fn a_location_collection_skips_a_marker_whose_condition_cannot_be_answered() {
    const GET_VALUE: u16 = 14;
    let record = with_conditions(
        marker_collection(None),
        2,
        vec![condition(
            GET_VALUE,
            CompareOp::Equal,
            Comparand::Value(1.0),
        )],
    );
    let world = marker_world(vec![(L1, vec![marker_entry(0, M1), marker_entry(1, M2)])]);

    assert_eq!(decide(record, world, 2), objects(&[]));
}

#[test]
#[ignore = "finding F2: a reference listed twice by a location is held twice"]
fn a_reference_a_location_lists_twice_is_one_member() {
    let world = marker_world(vec![(
        L2,
        vec![
            marker_entry(0, M1),
            marker_entry(1, M1),
            marker_entry(2, M2),
        ],
    )]);

    assert_eq!(
        decide(marker_collection(None), world, 2),
        objects(&[M1, M2])
    );
}

#[test]
fn a_unique_actor_collection_obeys_the_cap() {
    let record = collection(
        quest(Q1, 0),
        1,
        0,
        Some(1),
        AliasFill::UniqueActor { actor: NPC.into() },
    );
    let world = (
        world(vec![placed(R1, NPC), placed(R2, NPC)]),
        actors(&[R1, R2]),
    );

    assert_eq!(decide(record, world, 1), held(&[R1]));
}

#[test]
fn a_collection_built_on_the_one_reference_of_another_quest_holds_that_reference() {
    let source = with_alias(
        quest(Q2, 0),
        5,
        AliasKind::Reference,
        0,
        AliasFill::Forced {
            reference: R1.into(),
        },
    );
    let record = collection(
        quest(Q1, 0),
        1,
        0,
        None,
        AliasFill::External {
            quest: Q2.into(),
            alias: 5,
        },
    );
    let mut harness = Harness::with_data(
        vec![record, source],
        world(vec![placed(R1, NPC)]),
        actors(&[R1]),
    );

    harness.start(Q2).unwrap();

    assert_eq!(decisions(&mut harness, Q1)[&1], held(&[R1]));
}

#[test]
fn a_reference_alias_built_on_a_collection_of_another_quest_finds_no_match() {
    let source = collection(
        quest(Q2, 0),
        5,
        0,
        None,
        AliasFill::UniqueActor { actor: NPC.into() },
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
        world(vec![placed(R1, NPC), placed(R2, NPC)]),
        actors(&[R1, R2]),
    );

    harness.start(Q2).unwrap();

    assert_eq!(
        decisions(&mut harness, Q1)[&1],
        failed(FillFailure::NoMatch)
    );
}

#[test]
#[ignore = "finding F1: an external collection reads a source collection that filled empty as an unfilled alias"]
fn a_collection_built_on_a_collection_that_filled_empty_starts_empty() {
    let source = other_npcs(quest(Q2, 0), 5, 0, None);
    let record = collection(
        quest(Q1, 0),
        1,
        0,
        None,
        AliasFill::External {
            quest: Q2.into(),
            alias: 5,
        },
    );
    let mut harness = Harness::with_data(
        vec![record, source],
        world(vec![placed(R1, NPC)]),
        actors(&[R1]),
    );

    harness.start(Q2).unwrap();

    assert!(harness.start(Q1).is_ok());
}

fn workshop_collection(conditions: Vec<Condition>) -> Quest {
    with_conditions(
        collection(quest(Q1, 0), 1, ALLOW_REUSE, Some(0), AliasFill::Conditions),
        1,
        conditions,
    )
}

fn location_keyword_condition() -> Condition {
    with_params(
        condition(
            LOCATION_HAS_KEYWORD,
            CompareOp::Equal,
            Comparand::Value(1.0),
        ),
        record_param(KEYWORD),
        ConditionParam::default(),
    )
}

/// The player, a candidate of every conditions search, stands in no location: a location keyword
/// is answered false for it, as the engine answers once it has reported where the player is.
fn without_player_location(mut facts: WorldFacts) -> WorldFacts {
    facts.set_player_location(None);
    facts
}

/// `R1` stands in `L1` and `R2` in `L2`; only `L1` has the keyword.
fn located_world() -> (WorldFacts, RefTypes) {
    let listed = |reference: &str| LocationRefEntry {
        list: LocationRefList::Persistent,
        reference: Some(reference.into()),
        ..marker_entry(0, reference)
    };
    let catalog = QuestCatalog {
        location_entries: HashMap::from([
            (L1.to_owned(), vec![listed(R1)]),
            (L2.to_owned(), vec![listed(R2)]),
        ]),
        ..QuestCatalog::default()
    };
    let mut data = rows(vec![placed(R1, STATIC), placed(R2, STATIC)]);
    data.locations = vec![
        LocationRow {
            form_key: L1.into(),
            parent: None,
            keywords: vec![KEYWORD.into()],
        },
        LocationRow {
            form_key: L2.into(),
            parent: None,
            keywords: Vec::new(),
        },
    ];
    let facts = WorldFacts::build(&data, &catalog);
    (without_player_location(facts), RefTypes::default())
}

#[test]
fn a_location_keyword_condition_on_a_reference_reads_the_location_the_reference_stands_in() {
    let record = workshop_collection(vec![location_keyword_condition()]);

    assert_eq!(decide(record, located_world(), 1), objects(&[R1]));
}

#[test]
fn a_reference_in_no_location_fails_a_location_keyword_condition_and_leaves_the_collection_empty() {
    let record = workshop_collection(vec![location_keyword_condition()]);
    let facts = without_player_location(world(vec![placed(R1, STATIC)]));

    assert_eq!(
        decide(record, (facts, RefTypes::default()), 1),
        objects(&[])
    );
}

/// Changed by the engine decision of commit fb617df7: a collection skips a candidate whose
/// conditions cannot be answered. Evidence: vanilla filled the `Workshops` collection of
/// `WorkshopParent` with 37 references (job 20261215-0054-quests_core_rerun), while the old abort
/// let one unanswerable candidate, the player, empty the whole collection.
#[test]
fn the_workshops_shape_skips_the_keyword_of_a_non_npc_base_it_cannot_answer() {
    let has_keyword = with_params(
        condition(HAS_KEYWORD, CompareOp::Equal, Comparand::Value(1.0)),
        record_param(OTHER_KEYWORD),
        ConditionParam::default(),
    );
    let record = workshop_collection(vec![location_keyword_condition(), has_keyword]);

    assert_eq!(decide(record, located_world(), 1), objects(&[]));
}

/// Alias 1 and alias 2 both take the `OTHER_NPC` actors, both reserve, alias 2 may reuse.
fn two_reserving_collections() -> Quest {
    other_npcs(
        other_npcs(quest(Q1, 0), 1, RESERVES, None),
        2,
        RESERVES | ALLOW_REUSE,
        None,
    )
}

#[test]
fn a_start_reports_the_members_of_each_collection_in_alias_order_and_the_later_reservation_wins() {
    let (world, facts) = three_actors();
    let mut harness = Harness::with_data(vec![two_reserving_collections()], world, facts);

    harness.start(Q1).unwrap();
    let events = harness.events();

    assert_eq!(
        events[..4],
        [
            filled(Q1, 1, R1),
            filled(Q1, 1, R3),
            filled(Q1, 2, R1),
            filled(Q1, 2, R3),
        ]
    );
    assert!(matches!(events[4], QuestEvent::Started { .. }));
    for key in [R1, R3] {
        assert_eq!(
            harness.system.reservations.holder(&RefKey::new(key)),
            Some(&ak(Q1, 2))
        );
    }
}

#[test]
fn emptying_the_first_of_two_collections_that_share_a_member_keeps_the_reservation_of_the_second() {
    let (world, facts) = three_actors();
    let mut harness = Harness::with_data(vec![two_reserving_collections()], world, facts);
    harness.start(Q1).unwrap();
    harness.settle();

    harness.system.collection_remove_all(&ak(Q1, 1)).unwrap();

    assert_eq!(harness.events(), [cleared(Q1, 1, R1), cleared(Q1, 1, R3)]);
    assert_eq!(
        harness.system.reservations.holder(&RefKey::new(R1)),
        Some(&ak(Q1, 2))
    );
    assert_eq!(harness.system.collection(&ak(Q1, 2)).unwrap().len(), 2);
}

#[test]
fn a_second_collection_that_may_not_reuse_finds_everything_taken_and_starts_empty() {
    let (world, facts) = three_actors();
    let record = other_npcs(other_npcs(quest(Q1, 0), 1, 0, None), 2, 0, None);
    let mut harness = Harness::with_data(vec![record], world, facts);

    harness.start(Q1).unwrap();
    let events = harness.events();

    assert_eq!(events[..2], [filled(Q1, 1, R1), filled(Q1, 1, R3)]);
    assert!(matches!(events[2], QuestEvent::Started { .. }));
    assert!(!harness.state(Q1).aliases.contains_key(&2));
}

#[test]
fn a_start_that_a_later_alias_blocks_fills_and_reserves_nothing_of_the_collection() {
    let (world, facts) = three_actors();
    let later = with_conditions(
        with_alias(
            other_npcs(quest(Q1, 0), 1, RESERVES, None),
            2,
            AliasKind::Reference,
            0,
            AliasFill::Conditions,
        ),
        2,
        vec![is_id(STATIC)],
    );
    let mut harness = Harness::with_data(vec![later], world, facts);

    let error = harness.start(Q1).unwrap_err();

    assert_eq!(
        error,
        StartError::AliasNotFilled {
            alias: ak(Q1, 2),
            cause: AliasFillCause::Failed(FillFailure::NoMatch),
        }
    );
    assert_eq!(harness.events(), []);
    assert_eq!(harness.system.reservations.holder(&RefKey::new(R1)), None);
    assert!(harness.state(Q1).aliases.is_empty());
}

#[test]
fn the_natives_read_and_change_the_collection_the_start_filled() {
    let (world, facts) = three_actors();
    let mut harness = Harness::with_data(
        vec![other_npcs(quest(Q1, 0), 1, RESERVES, None)],
        world,
        facts,
    );
    harness.start(Q1).unwrap();
    harness.settle();
    let key = ak(Q1, 1);
    let system = &mut harness.system;

    assert_eq!(system.collection(&key).unwrap().len(), 2);
    assert_eq!(system.collection_at(&key, 0), Ok(actor_ref(R1)));
    assert_eq!(system.collection_at(&key, 1), Ok(actor_ref(R3)));
    assert_eq!(
        system.collection_at(&key, 2),
        Err(AliasError::IndexOutOfRange {
            alias: key.clone(),
            index: 2,
            count: 2
        })
    );
    assert_eq!(
        system.collection_at(&key, -1),
        Err(AliasError::IndexOutOfRange {
            alias: key.clone(),
            index: -1,
            count: 2
        })
    );
    assert_eq!(system.collection_find(&key, &RefKey::new(R3)), Ok(Some(1)));
    assert_eq!(system.collection_find(&key, &RefKey::new(R2)), Ok(None));

    system.collection_add(&key, &actor_ref(R1)).unwrap();
    assert_eq!(system.collection(&key).unwrap().len(), 2);

    system.collection_add(&key, &actor_ref(R2)).unwrap();
    assert_eq!(system.collection_at(&key, 2), Ok(actor_ref(R2)));
    assert_eq!(system.reservations.holder(&RefKey::new(R2)), Some(&key));

    system.collection_remove(&key, &RefKey::new(R1)).unwrap();
    assert_eq!(system.collection_find(&key, &RefKey::new(R3)), Ok(Some(0)));
    assert_eq!(system.collection_find(&key, &RefKey::new(R1)), Ok(None));
    assert_eq!(system.reservations.holder(&RefKey::new(R1)), None);

    assert_eq!(harness.events(), [filled(Q1, 1, R2), cleared(Q1, 1, R1)]);
}

#[test]
fn a_stop_reports_each_member_in_index_order_frees_the_reservations_and_a_restart_fills_again() {
    let (world, facts) = three_actors();
    let mut harness = Harness::with_data(
        vec![other_npcs(quest(Q1, 0), 1, RESERVES, None)],
        world,
        facts,
    );
    harness.start(Q1).unwrap();
    harness.settle();

    harness.stop(Q1);
    let events = harness.events();

    assert_eq!(events[..2], [cleared(Q1, 1, R1), cleared(Q1, 1, R3)]);
    assert!(matches!(events[2], QuestEvent::Stopped { .. }));
    assert_eq!(harness.system.reservations.holder(&RefKey::new(R1)), None);

    harness.start(Q1).unwrap();

    assert_eq!(
        harness.system.collection(&ak(Q1, 1)).unwrap().to_vec(),
        [actor_ref(R1), actor_ref(R3)]
    );
}

fn view_quest() -> Quest {
    let mut record = with_alias(
        with_objectives(quest(Q1, 0), &[1]),
        1,
        AliasKind::Collection,
        0,
        AliasFill::Conditions,
    );
    record.aliases.get_mut(&1).unwrap().conditions = vec![is_id(VIEW_BASE)];
    record.name = Some("Named".into());
    let objective = record.objectives.get_mut(&1).unwrap();
    objective.text = Some("Search".into());
    objective.targets.push(ObjectiveTarget {
        row_id: 1,
        alias: 1,
        flags: 0,
        keyword: None,
        conditions: Vec::new(),
    });
    record
}

const VIEW_BASE: &str = "000C01:Test.esm";
const POSITION_R1: [f64; 3] = [100.0, 200.0, 300.0];
const POSITION_R2: [f64; 3] = [-50.0, 60.0, 70.0];

fn view_row(form_key: &str, position: [f64; 3]) -> PlacedReferenceRow {
    PlacedReferenceRow {
        form_key: form_key.into(),
        base: VIEW_BASE.into(),
        cell: None,
        persistent: true,
        initially_hidden: false,
        record_flags: Some(0),
        position: Some(position),
    }
}

fn view_sim() -> SimWorld {
    let mut sim = SimWorld::new(
        PlayerMovement::default(),
        EyeHeights::default(),
        WorldClock::fixture(),
    );
    let catalog = catalog(vec![view_quest()]);
    let data = QuestWorldRows {
        references: vec![view_row(R1, POSITION_R1), view_row(R2, POSITION_R2)],
        ..QuestWorldRows::default()
    };
    sim.install_globals(GlobalStore::new(GlobalTable {
        values: HashMap::from([(COUNTER.to_owned(), 0.0)]),
        form_keys: HashMap::from([("TestCounter".to_owned(), COUNTER.to_owned())]),
        ..GlobalTable::default()
    }));
    sim.install_world_facts(WorldFacts::build(&data, &catalog));
    sim.install_quests(catalog, RefTypes::default());
    sim
}

#[test]
fn a_collection_objective_marks_every_member_and_the_pip_boy_shows_the_first() {
    let mut sim = view_sim();
    let scripts = ScriptContext::without_scripts();
    sim.quest_start(&qk(Q1), &scripts).unwrap();
    sim.quest_set_objective_displayed(&qk(Q1), 1, true, false)
        .unwrap();

    let marked: Vec<RefKey> = sim
        .quest_targets()
        .into_iter()
        .map(|target| target.reference)
        .collect();
    sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
    let shown = sim.pipboy_snapshot().model.quests[0].objectives[0].target;

    assert_eq!(marked, [RefKey::new(R1), RefKey::new(R2)]);
    assert_eq!(shown, Some(position_to_engine(100.0, 200.0, 300.0)));
}
