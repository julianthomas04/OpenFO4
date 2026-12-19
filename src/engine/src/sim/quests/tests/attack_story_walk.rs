//! Attacks on the Story Manager walk: sibling order for any stored chain, what a failed branch or
//! node leaves of the event, and how a start the engine cannot finish yet is reported.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::assets::db::conditions::{Comparand, CompareOp, Condition, ConditionParam};
use crate::assets::db::quests::{AliasFill, Quest};
use crate::assets::db::story_manager::{NodeQuest, StoryManagerTree, StoryNode, StoryNodeKind};
use crate::conditions::GET_EVENT_DATA;
use crate::conditions::test_support::{condition, record_param, with_params};
use crate::sim::quests::errors::{AliasFillCause, FillFailure, StartError};
use crate::sim::quests::events::{AliasEventMember, StoryEvent, StoryEventCode};
use crate::sim::quests::keys::{AliasKind, QuestKey};
use crate::sim::quests::story::{Blocked, BlockedBy, StoryReport};
use crate::sim::quests::test_support::*;
use crate::sim::quests::{RefTypes, WorldFacts};

const ROOT: &str = "SM_ROOT";
const SCPT: [u8; 4] = *b"SCPT";
const KEYWORD_A: &str = "000C01:Test.esm";
const KEYWORD_B: &str = "000C02:Test.esm";
const SHARES_EVENT: u32 = 2;
const IS_FORM: u32 = 0;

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

fn event_node() -> StoryNode {
    node(ROOT, StoryNodeKind::Event(SCPT))
}

fn event_with_keyword(keyword: &str) -> StoryEvent {
    StoryEvent {
        code: StoryEventCode(SCPT),
        r1: None,
        r2: None,
        l1: None,
        l2: None,
        k1: Some(keyword.to_owned()),
        f1: None,
        v1: None,
        v2: None,
    }
}

fn event_data(function: u32, member: [u8; 2], record: &str) -> Condition {
    let packed = i64::from(function) | i64::from(member[0]) << 16 | i64::from(member[1]) << 24;
    with_params(
        condition(GET_EVENT_DATA, CompareOp::Equal, Comparand::Value(1.0)),
        ConditionParam {
            num: Some(packed),
            ..ConditionParam::default()
        },
        record_param(record),
    )
}

fn keyword_is(keyword: &str) -> Condition {
    event_data(IS_FORM, *b"K1", keyword)
}

fn raise(harness: &mut Harness, event: &StoryEvent) -> StoryReport {
    harness
        .run(|system, world, scripts| system.raise_story_event(event, world, scripts))
        .unwrap()
}

fn story_harness(quests: Vec<Quest>, nodes: Vec<StoryNode>) -> Harness {
    let mut harness = Harness::plain(quests);
    harness
        .system
        .install_story_manager(Arc::new(StoryManagerTree::new(nodes).unwrap()));
    harness
}

fn plain_quests(keys: &[&str]) -> Vec<Quest> {
    keys.iter().map(|key| quest(key, 0)).collect()
}

fn started_keys(report: &StoryReport) -> Vec<&str> {
    report.started.iter().map(QuestKey::as_str).collect()
}

/// `ROOT > [B1 > [B1a > [N1], ...], B2 > [N2]]`: the quest of N1 sits two branches deep, the quest of
/// N2 one branch deep in the next branch of the event node.
fn two_branches(first: StoryNode) -> Vec<StoryNode> {
    let mut nodes = vec![event_node()];
    nodes.extend(under(ROOT, vec![branch("B1"), branch("B2")]));
    nodes.extend(under("B1", vec![branch("B1a")]));
    nodes.extend(under("B1a", vec![first]));
    nodes.extend(under("B2", vec![quest_node("N2", &[Q2])]));
    nodes
}

fn permutations(items: &[usize]) -> Vec<Vec<usize>> {
    if items.len() <= 1 {
        return vec![items.to_vec()];
    }
    (0..items.len())
        .flat_map(|at| {
            let mut rest = items.to_vec();
            let head = rest.remove(at);
            permutations(&rest).into_iter().map(move |mut tail| {
                tail.insert(0, head);
                tail
            })
        })
        .collect()
}

#[test]
fn a_clean_chain_keeps_its_order_whatever_the_form_keys_sort_like() {
    for order in permutations(&[0, 1, 2, 3]) {
        let keys: Vec<String> = order.iter().map(|index| format!("S{index}")).collect();
        let mut nodes = vec![event_node()];
        nodes.extend(under(ROOT, keys.iter().map(|key| branch(key)).collect()));

        let tree = StoryManagerTree::new(nodes).unwrap();

        let walked: Vec<&str> = tree
            .children_of(ROOT)
            .map(|child| child.form_key.as_str())
            .collect();
        assert_eq!(walked, keys, "stored chain {order:?}");
        assert!(tree.defects().is_empty(), "stored chain {order:?}");
    }
}

#[test]
fn whatever_predecessors_are_stored_every_sibling_is_walked_exactly_once() {
    const SIBLINGS: usize = 4;
    // Each sibling names no predecessor, one of the four siblings (itself included) or a node
    // that is no sibling.
    let choices = SIBLINGS + 2;
    let wanted: BTreeSet<String> = (0..SIBLINGS).map(|index| format!("S{index}")).collect();
    for assignment in 0..choices.pow(SIBLINGS as u32) {
        let mut nodes = vec![event_node()];
        let mut rest = assignment;
        for index in 0..SIBLINGS {
            let choice = rest % choices;
            rest /= choices;
            let mut sibling = branch(&format!("S{index}"));
            sibling.parent = Some(ROOT.to_owned());
            sibling.previous_sibling = match choice {
                0 => None,
                1..=SIBLINGS => Some(format!("S{}", choice - 1)),
                _ => Some("ELSEWHERE".to_owned()),
            };
            nodes.push(sibling);
        }

        let tree = StoryManagerTree::new(nodes).unwrap();

        let walked: Vec<String> = tree
            .children_of(ROOT)
            .map(|child| child.form_key.clone())
            .collect();
        assert_eq!(
            walked.len(),
            SIBLINGS,
            "assignment {assignment}: {walked:?}"
        );
        assert_eq!(
            walked.iter().cloned().collect::<BTreeSet<_>>(),
            wanted,
            "assignment {assignment}"
        );
    }
}

#[test]
fn a_branch_whose_conditions_fail_hides_its_children_even_when_theirs_pass() {
    let mut nodes = vec![event_node()];
    nodes.extend(under(
        ROOT,
        vec![branch("G").guarded_by(keyword_is(KEYWORD_A))],
    ));
    nodes.extend(under("G", vec![quest_node("N1", &[Q1])]));
    let mut harness = story_harness(plain_quests(&[Q1]), nodes);

    let report = raise(&mut harness, &event_with_keyword(KEYWORD_B));

    assert_eq!(
        report,
        StoryReport {
            started: Vec::new(),
            blocked: vec![Blocked {
                node: "G".to_owned(),
                quest: None,
                by: BlockedBy::ConditionsFailed,
            }],
            ..StoryReport::default()
        }
    );
    assert!(!harness.state(Q1).is_running());
}

#[test]
fn a_start_deep_in_one_branch_uses_up_the_event_for_the_branches_after_it() {
    let mut harness = story_harness(
        plain_quests(&[Q1, Q2]),
        two_branches(quest_node("N1", &[Q1])),
    );

    let report = raise(&mut harness, &event_with_keyword(KEYWORD_A));

    assert_eq!(started_keys(&report), [Q1]);
    assert!(!harness.state(Q2).is_running());
}

#[test]
fn a_start_deep_in_one_branch_that_shares_the_event_lets_the_next_branch_start_too() {
    let mut harness = story_harness(
        plain_quests(&[Q1, Q2]),
        two_branches(quest_node("N1", &[Q1]).sharing_the_event(SHARES_EVENT)),
    );

    let report = raise(&mut harness, &event_with_keyword(KEYWORD_A));

    assert_eq!(started_keys(&report), [Q1, Q2]);
}

#[test]
fn a_node_that_starts_nothing_leaves_the_event_to_the_branches_after_it() {
    let mut harness = story_harness(
        plain_quests(&[Q1, Q2]),
        two_branches(quest_node("N1", &[Q1])),
    );
    harness.start(Q1).unwrap();

    let report = raise(&mut harness, &event_with_keyword(KEYWORD_A));

    assert_eq!(started_keys(&report), [Q2]);
    assert_eq!(
        report.blocked,
        vec![Blocked {
            node: "N1".to_owned(),
            quest: Some(qk(Q1)),
            by: BlockedBy::AlreadyRunning,
        }]
    );
}

#[test]
fn a_quest_held_back_by_reset_hours_leaves_the_event_to_the_next_node() {
    let mut held = quest_node("N1", &[Q1]);
    held.hours_until_reset = Some(10.0);
    let mut nodes = vec![event_node()];
    nodes.extend(under(ROOT, vec![held, quest_node("N2", &[Q2])]));
    let mut harness = story_harness(plain_quests(&[Q1, Q2]), nodes);
    let first = raise(&mut harness, &event_with_keyword(KEYWORD_A));
    assert_eq!(started_keys(&first), [Q1]);
    harness.stop(Q1);

    let second = raise(&mut harness, &event_with_keyword(KEYWORD_A));

    assert_eq!(started_keys(&second), [Q2]);
    assert_eq!(
        second.blocked,
        vec![Blocked {
            node: "N1".to_owned(),
            quest: Some(qk(Q1)),
            by: BlockedBy::ResetPending,
        }]
    );
}

fn from_event_alias(quest: Quest, flags: u32) -> Quest {
    with_alias(
        quest,
        1,
        AliasKind::Reference,
        flags,
        AliasFill::FromEvent {
            event: Some("SCPT".to_owned()),
            data: Some(b"R1\0\0".to_vec()),
        },
    )
}

fn data_harness(quests: Vec<Quest>, nodes: Vec<StoryNode>) -> Harness {
    let mut harness = Harness::with_data(quests, WorldFacts::default(), RefTypes::default());
    harness
        .system
        .install_story_manager(Arc::new(StoryManagerTree::new(nodes).unwrap()));
    harness
}

#[test]
fn a_required_fill_from_a_member_the_event_lacks_blocks_the_quest_and_the_next_quest_is_tried() {
    let mut nodes = vec![event_node()];
    nodes.extend(under(ROOT, vec![quest_node("N1", &[Q1, Q2])]));
    let quests = vec![from_event_alias(quest(Q1, 0), 0), quest(Q2, 0)];
    let mut harness = data_harness(quests, nodes);

    let report = raise(&mut harness, &event_with_keyword(KEYWORD_A));

    assert_eq!(started_keys(&report), [Q2]);
    assert!(!harness.state(Q1).is_running());
    assert_eq!(report.blocked.len(), 1, "{:?}", report.blocked);
    let blocked = &report.blocked[0];
    assert_eq!(
        (blocked.node.as_str(), blocked.quest.as_ref()),
        ("N1", Some(&qk(Q1)))
    );
    assert!(
        matches!(
            &blocked.by,
            BlockedBy::StartFailed(StartError::AliasNotFilled {
                cause: AliasFillCause::Failed(FillFailure::EventMemberMissing {
                    member: AliasEventMember::Ref1
                }),
                ..
            })
        ),
        "{:?}",
        blocked.by
    );
}

#[test]
fn an_optional_fill_from_a_member_the_event_lacks_starts_the_quest_and_keeps_the_reason_on_its_state()
 {
    let mut nodes = vec![event_node()];
    nodes.extend(under(ROOT, vec![quest_node("N1", &[Q1])]));
    let quests = vec![from_event_alias(quest(Q1, 0), OPTIONAL)];
    let mut harness = data_harness(quests, nodes);

    let report = raise(&mut harness, &event_with_keyword(KEYWORD_A));

    assert_eq!(started_keys(&report), [Q1]);
    assert!(report.blocked.is_empty(), "{:?}", report.blocked);
    assert_eq!(
        harness.state(Q1).unfilled_optional,
        BTreeMap::from([(
            1,
            AliasFillCause::Failed(FillFailure::EventMemberMissing {
                member: AliasEventMember::Ref1
            })
        )])
    );
}

#[test]
fn a_quests_own_event_condition_the_engine_cannot_answer_is_reported_against_the_quest() {
    let mut guarded = quest(Q1, 0);
    // Function 9 is none the engine knows for a keyword member.
    guarded.event_conditions = vec![event_data(9, *b"K1", KEYWORD_A)];
    let mut nodes = vec![event_node()];
    nodes.extend(under(ROOT, vec![quest_node("N1", &[Q1])]));
    let mut harness = story_harness(vec![guarded], nodes);

    let report = raise(&mut harness, &event_with_keyword(KEYWORD_A));

    assert_eq!(
        report,
        StoryReport {
            started: Vec::new(),
            blocked: vec![Blocked {
                node: "N1".to_owned(),
                quest: Some(qk(Q1)),
                by: BlockedBy::ConditionsUnanswered {
                    function: GET_EVENT_DATA
                },
            }],
            ..StoryReport::default()
        }
    );
}

trait NodeExt {
    fn guarded_by(self, condition: Condition) -> Self;
    fn sharing_the_event(self, flags: u32) -> Self;
}

impl NodeExt for StoryNode {
    fn guarded_by(mut self, condition: Condition) -> Self {
        self.conditions.push(condition);
        self
    }

    fn sharing_the_event(mut self, flags: u32) -> Self {
        self.quest_flags = flags;
        self
    }
}
