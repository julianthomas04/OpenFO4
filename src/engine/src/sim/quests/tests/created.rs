//! Create-reference aliases: where the reference stands, what it is typed as, when it exists
//! and when it is gone.

use super::fill::{NPC, STATIC, decisions, failed, placed, rows, with_conditions};
use crate::assets::db::quest_world::PlacedReferenceRow;
use crate::assets::db::quests::{AliasFill, Quest, QuestCatalog};
use crate::conditions::PLAYER_REF;
use crate::sim::quests::created::{CreatePlacement, CreatedReference};
use crate::sim::quests::errors::{AliasFillCause, DeferredFill, FillFailure, StartError};
use crate::sim::quests::events::{AliasTarget, QuestEvent};
use crate::sim::quests::facts::RefTypes;
use crate::sim::quests::fill::FillOutcome;
use crate::sim::quests::keys::{AliasKind, RefKey, RefScriptType};
use crate::sim::quests::state::AliasContent;
use crate::sim::quests::test_support::*;
use crate::sim::quests::world_facts::{ReferenceLocation, Space, WorldFacts};

const AT: u32 = 0;
const IN: u32 = 0x8000;
const FIRST: &str = "FF000001";
const SECOND: &str = "FF000002";
const CELL: &str = "000C05:Test.esm";
const WORLDSPACE: &str = "000C06:Test.esm";
const MARKER: &str = "000C04:Test.esm";

fn create(object: &str, anchor: u32, mode: u32, level: u32) -> AliasFill {
    AliasFill::Create {
        object: object.into(),
        alias: anchor,
        mode,
        level,
    }
}

/// `R1` is forced into alias 1; alias 2 creates `object` at or in it.
fn creating(object: &str, mode: u32) -> Quest {
    let record = with_alias(
        quest(Q1, 0),
        1,
        AliasKind::Reference,
        0,
        AliasFill::Forced {
            reference: R1.into(),
        },
    );
    with_alias(
        record,
        2,
        AliasKind::Reference,
        0,
        create(object, 1, mode, 0),
    )
}

/// `R1` stands in the test cell at (10, 20, 30).
fn anchor_world() -> WorldFacts {
    let anchor = PlacedReferenceRow {
        position: Some([10.0, 20.0, 30.0]),
        ..placed(R1, STATIC)
    };
    WorldFacts::build(&rows(vec![anchor]), &QuestCatalog::default())
}

fn harness(quests: Vec<Quest>) -> Harness {
    Harness::with_data(quests, anchor_world(), RefTypes::default())
}

fn created_reference(harness: &Harness, key: &str) -> CreatedReference {
    harness
        .world
        .created()
        .get(key)
        .unwrap_or_else(|| panic!("{key} is not registered"))
}

fn filled(quest: &str, alias_id: u32, reference: &str, script_type: RefScriptType) -> QuestEvent {
    QuestEvent::AliasFilled {
        alias: ak(quest, alias_id),
        target: AliasTarget::Ref(crate::sim::quests::keys::ScriptRef {
            key: RefKey::new(reference),
            script_type,
        }),
    }
}

#[test]
fn an_at_alias_creates_a_reference_in_the_anchors_cell_at_its_position() {
    let mut harness = harness(vec![creating(STATIC, AT)]);

    harness.start(Q1).unwrap();

    let created = created_reference(&harness, FIRST);
    assert_eq!(created.base, STATIC);
    assert_eq!(created.placement, CreatePlacement::At);
    assert_eq!(created.anchor, RefKey::new(R1));
    assert_eq!(created.owner, ak(Q1, 2));
    assert_eq!(created.cell.as_deref(), Some(CELL));
    assert_eq!(created.position, [10.0, 20.0, 30.0]);
    assert_eq!(
        harness.state(Q1).aliases.get(&2),
        Some(&AliasContent::Ref(object_ref(FIRST)))
    );
}

#[test]
fn a_created_reference_answers_the_world_questions_a_placed_one_answers() {
    let mut harness = harness(vec![creating(NPC, AT)]);
    harness.start(Q1).unwrap();

    let placed = harness.world.known_reference(FIRST).unwrap();

    assert_eq!(placed.base, NPC);
    assert_eq!(placed.space, Some(Space::Worldspace(WORLDSPACE.into())));
    assert_eq!(
        harness.world.reference_location(FIRST),
        ReferenceLocation::At(L2)
    );
    assert_eq!(harness.world.has_ref_type(FIRST, MARKER), Some(false));
    assert_eq!(harness.world.reference(FIRST), None);
    assert!(
        !harness
            .world
            .searchable_references()
            .contains(&RefKey::new(FIRST))
    );
}

#[test]
fn a_created_reference_has_the_type_of_its_base() {
    let record = with_alias(
        creating(STATIC, AT),
        3,
        AliasKind::Reference,
        0,
        create(NPC, 1, AT, 0),
    );
    let mut harness = harness(vec![record]);

    harness.start(Q1).unwrap();

    assert_eq!(
        harness.state(Q1).aliases.get(&2),
        Some(&AliasContent::Ref(object_ref(FIRST)))
    );
    assert_eq!(
        harness.state(Q1).aliases.get(&3),
        Some(&AliasContent::Ref(actor_ref(SECOND)))
    );
    assert_eq!(
        harness.world.known_reference(SECOND).unwrap().dead,
        Some(false)
    );
}

#[test]
fn the_start_reports_the_created_reference_as_a_fill_with_its_type() {
    let mut harness = harness(vec![creating(NPC, AT)]);

    harness.start(Q1).unwrap();

    assert!(
        harness
            .events()
            .contains(&filled(Q1, 2, FIRST, RefScriptType::Actor))
    );
}

#[test]
fn an_in_alias_creates_a_reference_for_an_anchor_the_facts_do_not_place() {
    let record = with_alias(
        with_alias(
            quest(Q1, 0),
            1,
            AliasKind::Reference,
            0,
            AliasFill::Forced {
                reference: PLAYER_REF.into(),
            },
        ),
        2,
        AliasKind::Reference,
        0,
        create(STATIC, 1, IN, 0),
    );
    let mut harness = harness(vec![record]);

    harness.start(Q1).unwrap();

    let created = created_reference(&harness, FIRST);
    assert_eq!(created.placement, CreatePlacement::In);
    assert_eq!(created.anchor, RefKey::new(PLAYER_REF));
    assert_eq!(created.cell, None);
}

#[test]
fn an_at_alias_in_the_player_waits_for_the_players_place() {
    let record = with_alias(
        with_alias(
            quest(Q1, 0),
            1,
            AliasKind::Reference,
            0,
            AliasFill::Forced {
                reference: PLAYER_REF.into(),
            },
        ),
        2,
        AliasKind::Reference,
        0,
        create(STATIC, 1, AT, 0),
    );
    let mut harness = harness(vec![record]);

    assert_eq!(
        harness.start(Q1),
        Err(StartError::AliasNotFilled {
            alias: ak(Q1, 2),
            cause: AliasFillCause::Deferred(DeferredFill::NotBuilt),
        })
    );
    assert_eq!(harness.world.created().all(), []);
}

#[test]
fn a_mode_the_data_never_uses_stays_unbuilt() {
    let mut harness = harness(vec![creating(STATIC, 0x4000)]);

    assert_eq!(
        decisions(&mut harness, Q1)[&2],
        FillOutcome::Deferred(DeferredFill::NotBuilt)
    );
}

#[test]
fn an_anchor_that_stays_empty_fails_the_create_for_that_reason() {
    let record = with_alias(
        with_alias(quest(Q1, 0), 1, AliasKind::Reference, 0, AliasFill::None),
        2,
        AliasKind::Reference,
        0,
        create(STATIC, 1, AT, 0),
    );
    let mut harness = harness(vec![record]);

    assert_eq!(
        decisions(&mut harness, Q1)[&2],
        failed(FillFailure::SourceEmpty { alias: ak(Q1, 1) })
    );
}

#[test]
fn a_create_anchored_on_a_created_reference_stands_where_that_one_stands() {
    let record = with_alias(
        creating(STATIC, AT),
        3,
        AliasKind::Reference,
        0,
        create(NPC, 2, AT, 0),
    );
    let mut harness = harness(vec![record]);

    harness.start(Q1).unwrap();

    let second = created_reference(&harness, SECOND);
    assert_eq!(second.anchor, RefKey::new(FIRST));
    assert_eq!(second.cell.as_deref(), Some(CELL));
    assert_eq!(second.position, [10.0, 20.0, 30.0]);
}

#[test]
fn a_collection_alias_holds_the_one_reference_it_creates() {
    let record = with_alias(
        creating(STATIC, AT),
        3,
        AliasKind::Collection,
        0,
        create(NPC, 1, AT, 0),
    );
    let mut harness = harness(vec![record]);

    harness.start(Q1).unwrap();

    assert_eq!(
        harness.state(Q1).aliases.get(&3),
        Some(&AliasContent::Collection(vec![actor_ref(SECOND)]))
    );
}

#[test]
fn an_alias_whose_conditions_fail_creates_nothing() {
    let record = with_conditions(creating(STATIC, AT), 2, vec![global_is(COUNTER, 1.0)]);
    let mut harness = harness(vec![record]);

    assert_eq!(
        harness.start(Q1),
        Err(StartError::AliasNotFilled {
            alias: ak(Q1, 2),
            cause: AliasFillCause::Failed(FillFailure::NoMatch),
        })
    );
    assert_eq!(harness.world.created().all(), []);
}

#[test]
fn a_start_that_fails_after_a_create_registers_nothing_and_wastes_no_key() {
    let blocked = with_alias(
        creating(STATIC, AT),
        3,
        AliasKind::Reference,
        0,
        AliasFill::UniqueActor { actor: NPC.into() },
    );
    let mut harness = harness(vec![blocked]);

    assert!(harness.start(Q1).is_err());
    assert_eq!(harness.world.created().all(), []);
    assert_eq!(
        harness.world.created().upcoming_key(0),
        Some(RefKey::new(FIRST))
    );
}

#[test]
fn a_quest_that_stops_deletes_what_its_aliases_created_and_a_restart_makes_new_ones() {
    let mut harness = harness(vec![creating(STATIC, AT)]);
    harness.start(Q1).unwrap();

    harness.stop(Q1);

    assert_eq!(harness.world.known_reference(FIRST), None);
    assert_eq!(harness.world.created().all(), []);
    harness.start(Q1).unwrap();
    assert_eq!(
        harness.state(Q1).aliases.get(&2),
        Some(&AliasContent::Ref(object_ref(SECOND)))
    );
}

#[test]
fn a_created_reference_another_alias_still_holds_outlives_its_quest() {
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
    let mut harness = harness(vec![creating(STATIC, AT), holder]);
    harness.start(Q1).unwrap();
    harness.start(Q2).unwrap();

    harness.stop(Q1);

    assert!(harness.world.known_reference(FIRST).is_some());
    assert_eq!(
        harness.state(Q2).aliases.get(&1),
        Some(&AliasContent::Ref(object_ref(FIRST)))
    );
}
