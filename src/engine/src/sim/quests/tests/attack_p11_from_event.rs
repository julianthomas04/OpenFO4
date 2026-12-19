//! Attacks on the from-event alias fill: the any-member data code against dead and shared
//! references, reserved and dead event members, and the starts that carry no event or another one.

use crate::assets::db::quest_world::{CellRow, NpcRow, PlacedReferenceRow, QuestWorldRows};
use crate::assets::db::quests::{AliasFill, Quest, QuestCatalog};
use crate::sim::quests::errors::{
    AliasFillCause, FillFailure, ResetOutcome, StageError, StartError,
};
use crate::sim::quests::events::{StoryEvent, StoryEventCode};
use crate::sim::quests::facts::RefTypes;
use crate::sim::quests::fill::{AliasFiller, DataFiller, FillOutcome, FillRequest};
use crate::sim::quests::keys::{AliasKind, RefKey};
use crate::sim::quests::state::AliasContent;
use crate::sim::quests::test_support::*;
use crate::sim::quests::world_facts::WorldFacts;
use std::collections::BTreeMap;

use super::fill::{is_id, with_conditions};

const NPC: &str = "000C01:Test.esm";
const SECOND_NPC: &str = "000C02:Test.esm";
const THIRD_NPC: &str = "000C03:Test.esm";
const CELL: &str = "000C05:Test.esm";
const WORLDSPACE: &str = "000C06:Test.esm";

const ALLOW_DEAD: u32 = 0x10;
const ALLOW_RESERVED: u32 = 0x200;
const STARTS_DEAD: u32 = 0x200;

const SCPT: [u8; 4] = *b"SCPT";
const ADIA: [u8; 4] = *b"ADIA";

fn placed(key: &str, record_flags: u32) -> PlacedReferenceRow {
    placed_of(key, NPC, record_flags)
}

fn placed_of(key: &str, base: &str, record_flags: u32) -> PlacedReferenceRow {
    PlacedReferenceRow {
        form_key: key.into(),
        base: base.into(),
        cell: Some(CELL.into()),
        persistent: true,
        initially_hidden: false,
        record_flags: Some(record_flags),
        position: Some([0.0; 3]),
    }
}

fn world(references: Vec<PlacedReferenceRow>) -> WorldFacts {
    let rows = QuestWorldRows {
        references,
        cells: vec![CellRow {
            form_key: CELL.into(),
            worldspace: Some(WORLDSPACE.into()),
            interior: false,
            location: None,
            grid: None,
            persistent: false,
        }],
        npcs: vec![NpcRow {
            form_key: NPC.into(),
            race: None,
            voice_type: None,
            flags: Some(0),
            template: None,
            template_flags: Some(0),
            keywords: Some(Vec::new()),
        }],
        ..QuestWorldRows::default()
    };
    WorldFacts::build(&rows, &QuestCatalog::default())
}

fn actors(keys: &[&str]) -> RefTypes {
    RefTypes::new(keys.iter().map(|key| RefKey::new(*key)))
}

fn event(code: [u8; 4], r1: Option<&str>, r2: Option<&str>) -> StoryEvent {
    StoryEvent {
        code: StoryEventCode(code),
        r1: r1.map(actor_ref),
        r2: r2.map(actor_ref),
        l1: None,
        l2: None,
        k1: None,
        f1: None,
        v1: None,
        v2: None,
    }
}

fn from_event(
    alias_id: u32,
    kind: AliasKind,
    flags: u32,
    code: &str,
    data: &[u8],
) -> impl FnOnce(Quest) -> Quest {
    let fill = AliasFill::FromEvent {
        event: Some(code.to_owned()),
        data: Some(data.to_vec()),
    };
    move |quest| with_alias(quest, alias_id, kind, flags, fill)
}

fn any_data() -> Vec<u8> {
    0x7FFF_FFFF_u32.to_le_bytes().to_vec()
}

fn decisions_from(harness: &mut Harness, story: &StoryEvent) -> BTreeMap<u32, FillOutcome> {
    harness.run(|system, world, scripts| {
        let record = system.catalog().quest(Q1).unwrap();
        let view = system.condition_view(world, scripts);
        DataFiller
            .fill(&FillRequest {
                quest: record,
                story: Some(story),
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

fn failed(failure: FillFailure) -> FillOutcome {
    FillOutcome::Failed(failure)
}

fn filled_actor(key: &str) -> FillOutcome {
    FillOutcome::Filled(AliasContent::Ref(actor_ref(key)))
}

fn start_from(harness: &mut Harness, story: StoryEvent) -> Result<(), StartError> {
    harness
        .run(|system, world, scripts| system.start(&qk(Q1), Some(story), world, scripts))
        .map(|_| ())
}

#[test]
fn an_any_member_alias_skips_a_dead_first_participant_for_the_second() {
    let record = from_event(1, AliasKind::Reference, 0, "ADIA", &any_data())(quest(Q1, 0));
    let mut harness = Harness::with_data(
        vec![record],
        world(vec![placed(R1, STARTS_DEAD), placed(R2, 0)]),
        actors(&[R1, R2]),
    );

    let outcomes = decisions_from(&mut harness, &event(ADIA, Some(R1), Some(R2)));

    assert_eq!(outcomes[&1], filled_actor(R2));
}

#[test]
fn an_any_member_alias_whose_participants_are_all_dead_fails_as_dead() {
    let record = from_event(1, AliasKind::Reference, 0, "ADIA", &any_data())(quest(Q1, 0));
    let mut harness = Harness::with_data(
        vec![record],
        world(vec![placed(R1, STARTS_DEAD), placed(R2, STARTS_DEAD)]),
        actors(&[R1, R2]),
    );

    let outcomes = decisions_from(&mut harness, &event(ADIA, Some(R1), Some(R2)));

    assert_eq!(outcomes[&1], failed(FillFailure::Dead));
}

/// Real data: quests `1690AB`, `1690B9` and `1690BE` hold three required any-member aliases
/// (value `0x7FFFFFFF`), each narrowed to one named actor by `GetIsID`, under a dialogue event
/// (`ADIA`) that carries two actors. The two participants fill the aliases they match; the third
/// actor is no participant, so the world search by the conditions finds it (rule
/// `any_event_member_falls_back_to_search`, commit `c6203384`).
#[test]
fn a_third_any_member_alias_is_filled_by_the_world_search_when_no_participant_matches() {
    let any = |alias_id, base| {
        move |quest| {
            let quest = from_event(alias_id, AliasKind::Reference, 0, "ADIA", &any_data())(quest);
            with_conditions(quest, alias_id, vec![is_id(base)])
        }
    };
    let record = any(3, THIRD_NPC)(any(2, SECOND_NPC)(any(1, NPC)(quest(Q1, 0))));
    let references = vec![
        placed_of(R1, NPC, 0),
        placed_of(R2, SECOND_NPC, 0),
        placed_of(R3, THIRD_NPC, 0),
    ];
    let mut harness = Harness::with_data(vec![record], world(references), actors(&[R1, R2, R3]));

    let outcomes = decisions_from(&mut harness, &event(ADIA, Some(R1), Some(R2)));

    assert_eq!(outcomes[&1], filled_actor(R1));
    assert_eq!(outcomes[&2], filled_actor(R2));
    assert_eq!(outcomes[&3], filled_actor(R3));
}

/// Both participants are one reference and alias 1 holds it: the conditions of alias 2 match no
/// other reference, so it finds none. The conditions are the real shape (every any-member alias
/// in the data carries 1 to 4, see `rules::any_event_member_candidates`); without them the world
/// search would take the player.
#[test]
fn an_event_whose_two_participants_are_one_reference_fills_one_any_member_alias() {
    let any = |alias_id| {
        move |quest| {
            let quest = from_event(alias_id, AliasKind::Reference, 0, "ADIA", &any_data())(quest);
            with_conditions(quest, alias_id, vec![is_id(NPC)])
        }
    };
    let record = any(2)(any(1)(quest(Q1, 0)));
    let mut harness = Harness::with_data(vec![record], world(vec![placed(R1, 0)]), actors(&[R1]));

    let outcomes = decisions_from(&mut harness, &event(ADIA, Some(R1), Some(R1)));

    assert_eq!(outcomes[&1], filled_actor(R1));
    assert_eq!(outcomes[&2], failed(FillFailure::NoMatch));
}

#[test]
fn an_event_reference_another_quest_reserves_needs_allow_reserved() {
    let reserving = with_alias(
        quest(Q2, 0),
        1,
        AliasKind::Reference,
        RESERVES,
        AliasFill::Forced {
            reference: R1.into(),
        },
    );
    let record = from_event(1, AliasKind::Reference, 0, "SCPT", b"R1\0\0")(quest(Q1, 0));
    let record = from_event(2, AliasKind::Reference, ALLOW_RESERVED, "SCPT", b"R1\0\0")(record);
    let mut harness = Harness::with_data(
        vec![record, reserving],
        world(vec![placed(R1, 0)]),
        actors(&[R1]),
    );
    harness.start(Q2).unwrap();

    let outcomes = decisions_from(&mut harness, &event(SCPT, Some(R1), None));

    assert_eq!(outcomes[&1], failed(FillFailure::Reserved));
    assert_eq!(outcomes[&2], filled_actor(R1));
}

#[test]
fn an_event_reference_that_starts_dead_needs_allow_dead() {
    let record = from_event(1, AliasKind::Reference, 0, "SCPT", b"R1\0\0")(quest(Q1, 0));
    let record = from_event(2, AliasKind::Reference, ALLOW_DEAD, "SCPT", b"R1\0\0")(record);
    let mut harness = Harness::with_data(
        vec![record],
        world(vec![placed(R1, STARTS_DEAD)]),
        actors(&[R1]),
    );

    let outcomes = decisions_from(&mut harness, &event(SCPT, Some(R1), None));

    assert_eq!(outcomes[&1], failed(FillFailure::Dead));
    assert_eq!(outcomes[&2], filled_actor(R1));
}

#[test]
fn another_event_code_is_named_before_a_member_the_event_lacks() {
    let record = from_event(1, AliasKind::Reference, 0, "ADIA", b"R2\0\0")(quest(Q1, 0));
    let mut harness = Harness::with_data(vec![record], world(Vec::new()), RefTypes::default());

    let outcomes = decisions_from(&mut harness, &event(SCPT, None, None));

    assert_eq!(
        outcomes[&1],
        failed(FillFailure::EventCodeMismatch {
            alias_event: "ADIA".to_owned(),
            raised: "SCPT".to_owned(),
        })
    );
}

#[test]
fn an_alias_without_an_event_code_takes_nothing_from_any_event() {
    let record = with_alias(
        quest(Q1, 0),
        1,
        AliasKind::Reference,
        0,
        AliasFill::FromEvent {
            event: None,
            data: Some(b"R1\0\0".to_vec()),
        },
    );
    let mut harness = Harness::with_data(vec![record], world(Vec::new()), RefTypes::default());

    let outcomes = decisions_from(&mut harness, &event(SCPT, Some(R1), None));

    assert_eq!(outcomes[&1], failed(FillFailure::EventMemberNotFillable));
}

#[test]
fn an_optional_alias_for_a_dead_event_member_is_reported_and_the_quest_starts() {
    let record = from_event(1, AliasKind::Reference, OPTIONAL, "SCPT", b"R1\0\0")(quest(Q1, 0));
    let mut harness = Harness::with_data(
        vec![record],
        world(vec![placed(R1, STARTS_DEAD)]),
        actors(&[R1]),
    );

    start_from(&mut harness, event(SCPT, Some(R1), None)).unwrap();

    assert_eq!(
        harness.state(Q1).unfilled_optional,
        BTreeMap::from([(1, AliasFillCause::Failed(FillFailure::Dead))])
    );
}

#[test]
fn a_stage_set_on_a_stopped_quest_with_a_required_from_event_alias_cannot_start_it() {
    let record = from_event(1, AliasKind::Reference, 0, "SCPT", b"R1\0\0")(quest(Q1, 0));
    let record = with_stage(record, 10, 0, Vec::new());
    let mut harness = Harness::with_data(vec![record], world(Vec::new()), RefTypes::default());

    assert_eq!(
        harness.set_stage(Q1, 10),
        Err(StageError::StartFailed(StartError::AliasNotFilled {
            alias: ak(Q1, 1),
            cause: AliasFillCause::Failed(FillFailure::NoEvent),
        }))
    );
}

#[test]
fn a_quest_started_again_by_another_event_after_a_stop_takes_that_events_members() {
    let record = from_event(1, AliasKind::Reference, RESERVES, "SCPT", b"R1\0\0")(quest(Q1, 0));
    let mut harness = Harness::with_data(vec![record], world(Vec::new()), RefTypes::default());

    start_from(&mut harness, event(SCPT, Some(R1), None)).unwrap();
    harness.stop(Q1);
    start_from(&mut harness, event(SCPT, Some(R2), None)).unwrap();

    assert_eq!(
        harness.state(Q1).aliases.get(&1),
        Some(&AliasContent::Ref(actor_ref(R2)))
    );
    assert_eq!(
        harness.system.reservations.holder(&RefKey::new(R1)),
        None,
        "the first run's reservation is released"
    );
}

#[test]
fn a_second_event_does_not_refill_a_quest_that_is_running() {
    let record = from_event(1, AliasKind::Reference, 0, "SCPT", b"R1\0\0")(quest(Q1, 0));
    let mut harness = Harness::with_data(vec![record], world(Vec::new()), RefTypes::default());

    start_from(&mut harness, event(SCPT, Some(R1), None)).unwrap();
    start_from(&mut harness, event(SCPT, Some(R2), None)).unwrap();

    assert_eq!(
        harness.state(Q1).aliases.get(&1),
        Some(&AliasContent::Ref(actor_ref(R1)))
    );
}

/// `reset` stops the quest, which drops the event it started from, and starts it with none: a
/// quest with a required from-event alias cannot come back. Expected red until the reset reads
/// the story before the stop.
#[test]
fn a_reset_quest_restarts_from_the_event_it_started_from() {
    let record =
        from_event(1, AliasKind::Reference, 0, "SCPT", b"R1\0\0")(quest(Q1, START_GAME_ENABLED));
    let mut harness = Harness::with_data(vec![record], world(Vec::new()), RefTypes::default());
    start_from(&mut harness, event(SCPT, Some(R1), None)).unwrap();

    let outcome = harness
        .run(|system, world, scripts| system.reset(&qk(Q1), world, scripts))
        .unwrap();

    assert_eq!(outcome, ResetOutcome::Restarted);
    assert_eq!(
        harness.state(Q1).aliases.get(&1),
        Some(&AliasContent::Ref(actor_ref(R1)))
    );
}
