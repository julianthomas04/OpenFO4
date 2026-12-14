//! The Story Manager dispatch on synthetic trees: which nodes the conditions pick, what a quest
//! node starts and how the node flags, limits and reset hours act.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::assets::db::conditions::{Comparand, CompareOp, Condition, ConditionParam};
use crate::assets::db::quests::Quest;
use crate::assets::db::story_manager::{NodeQuest, StoryManagerTree, StoryNode, StoryNodeKind};
use crate::conditions::GET_EVENT_DATA;
use crate::conditions::test_support::{condition, record_param, with_params};
use crate::sim::quests::errors::StartError;
use crate::sim::quests::events::{QuestEvent, StoryEvent, StoryEventCode};
use crate::sim::quests::keys::{LocationKey, QuestKey};
use crate::sim::quests::rules;
use crate::sim::quests::story::{BlockedBy, StoryError, StoryReport};
use crate::sim::quests::test_support::*;

const ROOT: &str = "SM_ROOT";
const SCPT: [u8; 4] = *b"SCPT";

const DO_ALL_BEFORE_REPEATING: u32 = 1;
const SHARES_EVENT: u32 = 2;
const NUM_QUESTS_TO_RUN: u32 = 4;
const RANDOM: u32 = 1;

const IS_FORM: u32 = 0;
const VALUE: u32 = 2;

fn node(key: &str, kind: StoryNodeKind) -> StoryNode {
    StoryNode {
        form_key: key.to_owned(),
        editor_id: None,
        kind,
        parent: None,
        previous_sibling: None,
        flags: 0,
        quest_flags: 0,
        max_concurrent_quests: 0,
        max_quests_to_run: 0,
        hours_until_reset: None,
        conditions: Vec::new(),
        quests: Vec::new(),
    }
}

fn branch(key: &str) -> StoryNode {
    node(key, StoryNodeKind::Branch)
}

fn quest_node(key: &str, quests: &[&str]) -> StoryNode {
    StoryNode {
        quests: quests
            .iter()
            .map(|quest| NodeQuest {
                quest: (*quest).to_owned(),
                flags: None,
                hours_until_reset: None,
            })
            .collect(),
        ..node(key, StoryNodeKind::Quest)
    }
}

impl StoryNode {
    fn when(mut self, condition: Condition) -> Self {
        self.conditions.push(condition);
        self
    }

    fn quest_flags(mut self, flags: u32) -> Self {
        self.quest_flags = flags;
        self
    }
}

/// Links `nodes` below `parent` in the order given.
fn under(parent: &str, nodes: Vec<StoryNode>) -> Vec<StoryNode> {
    let mut previous: Option<String> = None;
    nodes
        .into_iter()
        .map(|mut node| {
            node.parent = Some(parent.to_owned());
            node.previous_sibling = previous.replace(node.form_key.clone());
            node
        })
        .collect()
}

/// An event node of `SCPT` with `children` below it.
fn tree(children: Vec<StoryNode>) -> StoryManagerTree {
    let mut nodes = vec![node(ROOT, StoryNodeKind::Event(SCPT))];
    nodes.extend(under(ROOT, children));
    StoryManagerTree::new(nodes).unwrap()
}

fn event(code: [u8; 4]) -> StoryEvent {
    StoryEvent {
        code: StoryEventCode(code),
        r1: None,
        r2: None,
        l1: None,
        l2: None,
        k1: None,
        f1: None,
        v1: None,
        v2: None,
    }
}

fn keyword_event(keyword: &str) -> StoryEvent {
    StoryEvent {
        k1: Some(keyword.to_owned()),
        ..event(SCPT)
    }
}

/// `GetEventData function member record op value`, the way the installer stores it.
fn event_data(
    function: u32,
    member: [u8; 2],
    record: Option<&str>,
    op: CompareOp,
    value: f32,
) -> Condition {
    let packed = i64::from(function) | i64::from(member[0]) << 16 | i64::from(member[1]) << 24;
    with_params(
        condition(GET_EVENT_DATA, op, Comparand::Value(value)),
        ConditionParam {
            num: Some(packed),
            ..ConditionParam::default()
        },
        record.map_or_else(ConditionParam::default, record_param),
    )
}

fn is_form(member: [u8; 2], record: &str) -> Condition {
    event_data(IS_FORM, member, Some(record), CompareOp::Equal, 1.0)
}

/// An event node with `branches` below it, each with its own children.
fn branched(branches: Vec<(StoryNode, Vec<StoryNode>)>) -> StoryManagerTree {
    let (heads, children): (Vec<_>, Vec<_>) = branches.into_iter().unzip();
    let parents: Vec<String> = heads.iter().map(|head| head.form_key.clone()).collect();
    let mut nodes = vec![node(ROOT, StoryNodeKind::Event(SCPT))];
    nodes.extend(under(ROOT, heads));
    for (parent, kids) in parents.iter().zip(children) {
        nodes.extend(under(parent, kids));
    }
    StoryManagerTree::new(nodes).unwrap()
}

fn harness_with(quests: Vec<Quest>, tree: StoryManagerTree) -> Harness {
    let mut harness = Harness::plain(quests);
    harness.system.install_story_manager(Arc::new(tree));
    harness
}

fn harness(quests: Vec<Quest>, children: Vec<StoryNode>) -> Harness {
    harness_with(quests, tree(children))
}

fn plain_quests(keys: &[&str]) -> Vec<Quest> {
    keys.iter().map(|key| quest(key, 0)).collect()
}

fn raise(harness: &mut Harness, event: &StoryEvent) -> StoryReport {
    harness
        .run(|system, world, scripts| system.raise_story_event(event, world, scripts))
        .unwrap()
}

fn started_keys(report: &StoryReport) -> Vec<&str> {
    report.started.iter().map(QuestKey::as_str).collect()
}

fn blocked_by(report: &StoryReport) -> Vec<&BlockedBy> {
    report.blocked.iter().map(|blocked| &blocked.by).collect()
}

#[test]
fn without_a_story_manager_the_event_is_refused() {
    let mut harness = Harness::plain(plain_quests(&[Q1]));

    let result = harness
        .run(|system, world, scripts| system.raise_story_event(&event(SCPT), world, scripts));

    assert_eq!(result, Err(StoryError::NoStoryManager));
}

#[test]
fn an_event_walks_only_the_tree_of_its_own_code() {
    let mut harness = harness(plain_quests(&[Q1]), vec![quest_node("N1", &[Q1])]);

    let report = raise(&mut harness, &event(*b"CLOC"));

    assert_eq!(report, StoryReport::default());
    assert!(!harness.state(Q1).is_running());
}

#[test]
fn a_started_quest_carries_the_event_that_started_it() {
    let mut harness = harness(plain_quests(&[Q1]), vec![quest_node("N1", &[Q1])]);
    let sent = StoryEvent {
        l1: Some(LocationKey::new(L1)),
        v1: Some(7),
        ..keyword_event("KW")
    };

    raise(&mut harness, &sent);

    assert!(harness.events().contains(&QuestEvent::Started {
        quest: qk(Q1),
        story: Some(sent.clone()),
    }));
    assert_eq!(
        harness.system.state_view(&qk(Q1)).unwrap().story,
        Some(&sent)
    );
}

#[test]
fn node_conditions_pick_the_branch_the_keyword_names() {
    let tree = branched(vec![
        (
            branch("B1").when(is_form(*b"K1", "KW1")),
            vec![quest_node("N1", &[Q1])],
        ),
        (
            branch("B2").when(is_form(*b"K1", "KW2")),
            vec![quest_node("N2", &[Q2])],
        ),
    ]);
    let mut harness = harness_with(plain_quests(&[Q1, Q2]), tree);

    let report = raise(&mut harness, &keyword_event("KW2"));

    assert_eq!(started_keys(&report), [Q2]);
    assert!(!harness.state(Q1).is_running());
}

#[test]
fn quest_nodes_are_tried_in_sibling_order_and_the_first_start_uses_up_the_event() {
    let mut harness = harness(
        plain_quests(&[Q1, Q2]),
        vec![quest_node("N2", &[Q2]), quest_node("N1", &[Q1])],
    );

    let report = raise(&mut harness, &event(SCPT));

    assert_eq!(started_keys(&report), [Q2]);
}

#[test]
fn a_node_that_shares_the_event_lets_the_next_node_start_too() {
    let mut harness = harness(
        plain_quests(&[Q1, Q2]),
        vec![
            quest_node("N1", &[Q1]).quest_flags(SHARES_EVENT),
            quest_node("N2", &[Q2]),
        ],
    );

    let report = raise(&mut harness, &event(SCPT));

    assert_eq!(started_keys(&report), [Q1, Q2]);
}

#[test]
fn a_node_with_a_quest_count_starts_that_many_quests_in_order() {
    let mut node = quest_node("N1", &[Q1, Q2, Q3]).quest_flags(NUM_QUESTS_TO_RUN);
    node.max_quests_to_run = 2;
    let mut harness = harness(plain_quests(&[Q1, Q2, Q3]), vec![node]);

    let report = raise(&mut harness, &event(SCPT));

    assert_eq!(started_keys(&report), [Q1, Q2]);
}

#[test]
fn a_quest_that_cannot_start_is_skipped_for_the_next_one_of_the_node() {
    let mut harness = harness(
        vec![quest(Q1, RUN_ONCE), quest(Q2, 0)],
        vec![quest_node("N1", &[Q1, Q2])],
    );
    harness.start(Q1).unwrap();
    harness.stop(Q1);

    let report = raise(&mut harness, &event(SCPT));

    assert_eq!(started_keys(&report), [Q2]);
    assert_eq!(
        blocked_by(&report),
        [&BlockedBy::StartFailed(StartError::RunOnceEnded(qk(Q1)))]
    );
}

#[test]
fn a_running_quest_is_not_started_again_by_an_event() {
    let mut harness = harness(plain_quests(&[Q1]), vec![quest_node("N1", &[Q1])]);
    harness.start(Q1).unwrap();
    harness.settle();

    let report = raise(&mut harness, &event(SCPT));

    assert_eq!(report.started, []);
    assert_eq!(blocked_by(&report), [&BlockedBy::AlreadyRunning]);
    assert_eq!(harness.events(), []);
}

#[test]
fn do_all_before_repeating_offers_every_quest_once_before_any_again() {
    let mut node = quest_node("N1", &[Q1, Q2]).quest_flags(DO_ALL_BEFORE_REPEATING);
    node.max_quests_to_run = 1;
    let mut harness = harness(plain_quests(&[Q1, Q2]), vec![node]);
    let mut rounds = Vec::new();

    for _ in 0..3 {
        let report = raise(&mut harness, &event(SCPT));
        rounds.push(started_keys(&report).join(","));
        for quest in &report.started {
            harness.stop(quest.as_str());
        }
    }

    assert_eq!(rounds, [Q1, Q2, Q1]);
}

#[test]
fn a_round_whose_remaining_quest_cannot_start_begins_again_with_the_started_ones() {
    let mut node = quest_node("N1", &[Q1, Q2]).quest_flags(DO_ALL_BEFORE_REPEATING);
    node.max_quests_to_run = 1;
    let mut never_starts = quest(Q2, 0);
    never_starts.event_conditions = vec![is_form(*b"L1", "000AAA:Test.esm")];
    let mut harness = harness(vec![quest(Q1, 0), never_starts], vec![node]);

    let first = raise(&mut harness, &event(SCPT));
    harness.stop(Q1);
    let second = raise(&mut harness, &event(SCPT));

    assert_eq!(started_keys(&first), [Q1]);
    assert_eq!(started_keys(&second), [Q1]);
}

#[test]
fn reset_hours_hold_a_quest_back_until_enough_game_time_has_passed() {
    let mut node = quest_node("N1", &[Q1]);
    node.hours_until_reset = Some(3.0);
    let mut harness = harness(plain_quests(&[Q1]), vec![node]);
    raise(&mut harness, &event(SCPT));
    harness.stop(Q1);
    let hour = harness.clock.hour();

    let too_early = raise(&mut harness, &event(SCPT));
    harness.clock.set_hour(hour + 2.0).unwrap();
    let still_early = raise(&mut harness, &event(SCPT));
    harness.clock.set_hour(hour + 3.0).unwrap();
    let ready = raise(&mut harness, &event(SCPT));

    assert_eq!(blocked_by(&too_early), [&BlockedBy::ResetPending]);
    assert_eq!(blocked_by(&still_early), [&BlockedBy::ResetPending]);
    assert_eq!(started_keys(&ready), [Q1]);
}

#[test]
fn a_quests_own_reset_hours_replace_the_nodes() {
    let mut node = quest_node("N1", &[Q1]);
    node.hours_until_reset = Some(100.0);
    node.quests[0].hours_until_reset = Some(1.0);
    let mut harness = harness(plain_quests(&[Q1]), vec![node]);
    raise(&mut harness, &event(SCPT));
    harness.stop(Q1);
    harness.clock.set_hour(harness.clock.hour() + 1.0).unwrap();

    let report = raise(&mut harness, &event(SCPT));

    assert_eq!(started_keys(&report), [Q1]);
}

#[test]
fn a_branch_with_a_concurrent_limit_stops_while_that_many_of_its_quests_run() {
    let mut limited = branch("B1");
    limited.max_concurrent_quests = 1;
    let tree = branched(vec![(
        limited,
        vec![
            quest_node("N1", &[Q1]).quest_flags(SHARES_EVENT),
            quest_node("N2", &[Q2]),
        ],
    )]);
    let mut harness = harness_with(plain_quests(&[Q1, Q2]), tree);

    let first = raise(&mut harness, &event(SCPT));
    let while_running = raise(&mut harness, &event(SCPT));
    harness.stop(Q1);
    harness.stop(Q2);
    let after_stop = raise(&mut harness, &event(SCPT));

    assert_eq!(started_keys(&first), [Q1, Q2]);
    assert_eq!(blocked_by(&while_running), [&BlockedBy::ConcurrentLimit]);
    assert_eq!(started_keys(&after_stop), [Q1, Q2]);
}

#[test]
fn a_condition_the_engine_cannot_answer_blocks_the_node_and_names_its_function() {
    let unknown_function = event_data(9, *b"K1", Some("KW"), CompareOp::Equal, 1.0);
    let mut harness = harness(
        plain_quests(&[Q1]),
        vec![quest_node("N1", &[Q1]).when(unknown_function)],
    );

    let report = raise(&mut harness, &keyword_event("KW"));

    assert_eq!(report.started, []);
    assert_eq!(
        blocked_by(&report),
        [&BlockedBy::ConditionsUnanswered {
            function: GET_EVENT_DATA
        }]
    );
}

#[test]
fn a_member_the_event_does_not_carry_reads_as_nothing_so_is_not_conditions_pass() {
    let is_the_form = is_form(*b"L1", L1);
    let mut is_not_the_form = is_the_form.clone();
    is_not_the_form.comparand = Comparand::Value(0.0);
    let mut harness = harness(
        plain_quests(&[Q1, Q2]),
        vec![
            quest_node("N1", &[Q1]).when(is_the_form),
            quest_node("N2", &[Q2]).when(is_not_the_form),
        ],
    );

    let report = raise(&mut harness, &keyword_event("KW"));

    assert_eq!(started_keys(&report), [Q2]);
    assert_eq!(blocked_by(&report), [&BlockedBy::ConditionsFailed]);
}

#[test]
fn a_condition_that_answers_false_blocks_the_node_without_calling_it_unanswered() {
    let mut harness = harness(
        plain_quests(&[Q1]),
        vec![quest_node("N1", &[Q1]).when(is_form(*b"K1", "KW1"))],
    );

    let report = raise(&mut harness, &keyword_event("KW2"));

    assert_eq!(blocked_by(&report), [&BlockedBy::ConditionsFailed]);
}

#[test]
fn event_values_and_locations_are_read_from_the_payload() {
    let at_least_three = event_data(VALUE, *b"V1", None, CompareOp::GreaterOrEqual, 3.0);
    let mut harness = harness(
        plain_quests(&[Q1, Q2]),
        vec![
            quest_node("N1", &[Q1])
                .when(at_least_three)
                .when(is_form(*b"L1", L1)),
            quest_node("N2", &[Q2]),
        ],
    );
    let payload = |value: i32, location: &str| StoryEvent {
        v1: Some(value),
        l1: Some(LocationKey::new(location)),
        ..event(SCPT)
    };

    let wrong_location = raise(&mut harness, &payload(5, L2));
    harness.stop(Q2);
    let small_value = raise(&mut harness, &payload(2, L1));
    harness.stop(Q2);
    let both = raise(&mut harness, &payload(3, L1));

    assert_eq!(started_keys(&wrong_location), [Q2]);
    assert_eq!(started_keys(&small_value), [Q2]);
    assert_eq!(started_keys(&both), [Q1]);
}

#[test]
fn a_quests_own_event_conditions_must_pass_too() {
    let mut gated = quest(Q1, 0);
    gated.event_conditions = vec![event_data(VALUE, *b"V1", None, CompareOp::Equal, 1.0)];
    let mut harness = harness(vec![gated, quest(Q2, 0)], vec![quest_node("N1", &[Q1, Q2])]);

    let without = raise(
        &mut harness,
        &StoryEvent {
            v1: Some(0),
            ..event(SCPT)
        },
    );

    assert_eq!(started_keys(&without), [Q2]);
    assert_eq!(blocked_by(&without), [&BlockedBy::ConditionsFailed]);
    assert_eq!(without.blocked[0].quest, Some(qk(Q1)));
}

#[test]
fn a_run_on_the_event_reads_the_reference_the_event_carries_and_is_unanswered_without_one() {
    let mut on_first_reference = condition(71, CompareOp::Equal, Comparand::Value(1.0));
    on_first_reference.run_on = 7;
    on_first_reference.param3 = Some(i64::from(u16::from_le_bytes(*b"R1")));
    on_first_reference.param1 = record_param("FACTION");
    let mut harness = harness(
        plain_quests(&[Q1]),
        vec![quest_node("N1", &[Q1]).when(on_first_reference)],
    );

    let report = raise(&mut harness, &event(SCPT));

    assert_eq!(
        blocked_by(&report),
        [&BlockedBy::ConditionsUnanswered { function: 71 }]
    );
}

#[test]
fn a_random_node_starts_one_of_its_candidates_and_the_same_one_on_every_run() {
    let build = || {
        let mut random = quest_node("N1", &[Q1, Q2, Q3]);
        random.flags = RANDOM;
        random.quest_flags = NUM_QUESTS_TO_RUN;
        random.max_quests_to_run = 1;
        harness(plain_quests(&[Q1, Q2, Q3]), vec![random])
    };

    let first = raise(&mut build(), &event(SCPT));
    let again = raise(&mut build(), &event(SCPT));

    assert_eq!(first.started.len(), 1);
    assert_eq!(first, again);
}

#[test]
fn random_order_is_a_permutation_and_leaves_the_order_alone_without_the_flag() {
    let mut calls = 0;
    let mut roll = |bound: usize| {
        calls += 1;
        calls % bound
    };
    let mut shuffled = [1, 2, 3, 4, 5];
    rules::random_order(true, &mut shuffled, &mut roll);
    let mut untouched = [1, 2, 3];
    rules::random_order(false, &mut untouched, |_| panic!("rolled without the flag"));

    assert_eq!(
        shuffled.iter().copied().collect::<BTreeSet<_>>(),
        BTreeSet::from([1, 2, 3, 4, 5])
    );
    assert_eq!(untouched, [1, 2, 3]);
}

#[test]
fn reset_hours_count_from_the_last_start_and_never_hold_back_a_first_start_or_a_node_without_them()
{
    assert!(rules::reset_elapsed(None, Some(5.0), None, 0.0));
    assert!(rules::reset_elapsed(Some(10.0), None, None, 10.0));
    assert!(!rules::reset_elapsed(Some(10.0), Some(5.0), None, 14.9));
    assert!(rules::reset_elapsed(Some(10.0), Some(5.0), None, 15.0));
    assert!(rules::reset_elapsed(
        Some(10.0),
        Some(1.0),
        Some(100.0),
        11.0
    ));
}
