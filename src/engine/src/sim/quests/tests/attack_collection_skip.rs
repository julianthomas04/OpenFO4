//! Attacks on the skip of an unanswered candidate in a conditions-filled collection: a partly
//! answered list, the cap, an unknown that must not pass, the single fill that still stops, and
//! the one log line per fill. The skip is an engine choice for facts the simulation does not know,
//! not a vanilla measurement.

use crate::assets::db::conditions::{Comparand, CompareOp, Condition, ConditionParam};
use crate::assets::db::quest_world::NpcRow;
use crate::assets::db::quests::{AliasFill, Quest, QuestCatalog};
use crate::audio::test_support::SharedBuffer;
use crate::conditions::test_support::{condition, record_param, with_params};
use crate::conditions::{HAS_KEYWORD, PLAYER_BASE};
use crate::sim::quests::errors::FillFailure;
use crate::sim::quests::facts::RefTypes;
use crate::sim::quests::fill::FillOutcome;
use crate::sim::quests::keys::AliasKind;
use crate::sim::quests::state::AliasContent;
use crate::sim::quests::test_support::*;
use crate::sim::quests::world_facts::WorldFacts;

use super::fill::{
    NPC, OTHER_NPC, actors, decisions, failed, is_id, placed, rows, with_conditions,
};

const KEYWORD: &str = "000C08:Test.esm";
const ACTORS_ONLY: u32 = 0x40000;
const R4: &str = "000904:Test.esm";

/// `NPC` carries `KEYWORD`, so `HasKeyword(KEYWORD)` passes for it; `OTHER_NPC` carries no
/// keyword, so the same condition stays unanswered for it.
fn world_of(placements: &[(&str, &str)]) -> (WorldFacts, RefTypes) {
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

fn has_keyword() -> Condition {
    with_params(
        condition(HAS_KEYWORD, CompareOp::Equal, Comparand::Value(1.0)),
        record_param(KEYWORD),
        ConditionParam::default(),
    )
}

/// Answers the player, a candidate of every search, out of the scan.
fn not_the_player() -> Condition {
    Condition {
        comparand: Comparand::Value(0.0),
        ..is_id(PLAYER_BASE)
    }
}

fn or_with_next(condition: Condition) -> Condition {
    Condition {
        or_flag: true,
        ..condition
    }
}

fn alias_of(kind: AliasKind, cap: Option<u32>, conditions: Vec<Condition>) -> Quest {
    let mut record = with_alias(quest(Q1, 0), 1, kind, ACTORS_ONLY, AliasFill::Conditions);
    record.aliases.get_mut(&1).unwrap().max_initial_fill = cap;
    with_conditions(record, 1, conditions)
}

fn decide(record: Quest, world: (WorldFacts, RefTypes)) -> FillOutcome {
    let mut harness = Harness::with_data(vec![record], world.0, world.1);
    decisions(&mut harness, Q1).remove(&1).unwrap()
}

fn held(keys: &[&str]) -> FillOutcome {
    FillOutcome::Filled(AliasContent::Collection(
        keys.iter().map(|key| actor_ref(key)).collect(),
    ))
}

#[test]
fn an_or_block_with_one_passing_and_one_unanswered_branch_is_a_member() {
    let conditions = vec![
        or_with_next(has_keyword()),
        is_id(OTHER_NPC),
        not_the_player(),
    ];
    let world = world_of(&[(R1, OTHER_NPC), (R2, NPC), (R3, OTHER_NPC)]);

    assert_eq!(
        decide(alias_of(AliasKind::Collection, None, conditions), world),
        held(&[R1, R2, R3])
    );
}

#[test]
fn an_or_block_with_one_failing_and_one_unanswered_branch_is_not_a_member() {
    let conditions = vec![
        or_with_next(has_keyword()),
        is_id("000C7F:Test.esm"),
        not_the_player(),
    ];
    let world = world_of(&[(R1, NPC), (R2, OTHER_NPC)]);

    assert_eq!(
        decide(alias_of(AliasKind::Collection, None, conditions), world),
        held(&[R1])
    );
}

#[test]
fn an_unanswered_condition_beside_a_passing_one_in_an_and_list_never_makes_a_member() {
    let conditions = vec![has_keyword(), is_id(OTHER_NPC), not_the_player()];
    let world = world_of(&[(R1, NPC), (R2, OTHER_NPC)]);

    assert_eq!(
        decide(alias_of(AliasKind::Collection, None, conditions), world),
        held(&[])
    );
}

#[test]
fn a_skipped_candidate_does_not_count_against_the_cap() {
    let conditions = vec![has_keyword(), not_the_player()];
    let world = world_of(&[(R1, NPC), (R2, OTHER_NPC), (R3, NPC), (R4, NPC)]);

    assert_eq!(
        decide(alias_of(AliasKind::Collection, Some(2), conditions), world),
        held(&[R1, R3])
    );
}

#[test]
fn a_single_fill_that_finds_a_passing_candidate_before_an_unanswered_one_takes_it() {
    let conditions = vec![has_keyword(), not_the_player()];
    let world = world_of(&[(R1, NPC), (R2, OTHER_NPC)]);

    assert_eq!(
        decide(alias_of(AliasKind::Reference, None, conditions), world),
        FillOutcome::Filled(AliasContent::Ref(actor_ref(R1)))
    );
}

#[test]
fn a_single_fill_whose_unanswered_candidate_could_pass_through_an_or_branch_still_stops() {
    let conditions = vec![
        or_with_next(has_keyword()),
        is_id("000C7F:Test.esm"),
        not_the_player(),
    ];
    let world = world_of(&[(R1, OTHER_NPC), (R2, NPC)]);

    assert_eq!(
        decide(alias_of(AliasKind::Reference, None, conditions), world),
        failed(FillFailure::NotPassed {
            function: HAS_KEYWORD
        })
    );
}

#[test]
fn a_collection_fill_logs_the_skipped_count_once_and_a_clean_fill_logs_nothing() {
    let conditions = || vec![has_keyword(), not_the_player()];
    let log = SharedBuffer::default();
    let _capture = log.capture("debug");

    decide(
        alias_of(AliasKind::Collection, None, conditions()),
        world_of(&[(R1, OTHER_NPC), (R2, NPC), (R3, OTHER_NPC), (R4, OTHER_NPC)]),
    );
    let skipped = log.drain();
    decide(
        alias_of(AliasKind::Collection, None, conditions()),
        world_of(&[(R1, NPC), (R2, NPC)]),
    );
    let clean = log.drain();

    assert_eq!(
        skipped.matches("skipped candidates").count(),
        1,
        "{skipped}"
    );
    assert!(skipped.contains("unanswered=3"), "{skipped}");
    assert!(!clean.contains("skipped candidates"), "{clean}");
}
