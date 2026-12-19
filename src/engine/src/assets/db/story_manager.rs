//! The Story Manager tree (SMEN, SMBN, SMQN) as plain data: event nodes as roots, branch and quest
//! nodes below them in sibling order, with each node's conditions and quests. Flags stay raw
//! integers; the accessors name only the bits the dispatcher acts on. Dispatching an event belongs
//! to the simulation, not to this module.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rusqlite::Connection;

use crate::assets::db::conditions::{Condition, load_conditions};
use crate::assets::db::rows::{collect_rows, narrow, real32, required};

/// Node flag: the children are tried in random order.
const NODE_RANDOM: u32 = 0x1;
/// Node flag: the Creation Kit warns when no child quest started.
const NODE_WARN_IF_NO_CHILD_QUEST_STARTED: u32 = 0x2;
/// Quest node flag: every quest runs once before any runs again.
const QUEST_DO_ALL_BEFORE_REPEATING: u32 = 0x1;
/// Quest node flag: a quest started by the node does not use up the event.
const QUEST_SHARES_EVENT: u32 = 0x2;
/// Quest node flag: `max_quests_to_run` applies.
const QUEST_NUM_QUESTS_TO_RUN: u32 = 0x4;

/// The four-character code of a story event, e.g. `*b"SCPT"`.
pub type EventCode = [u8; 4];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoryNodeKind {
    /// A root: one per event code.
    Event(EventCode),
    Branch,
    Quest,
}

/// One quest of a quest node.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeQuest {
    pub quest: String,
    /// The per-quest flags; the data stores none.
    pub flags: Option<u32>,
    /// RNAM as stored, replacing the node's own value for this quest.
    pub hours_until_reset: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoryNode {
    pub form_key: String,
    pub editor_id: Option<String>,
    pub kind: StoryNodeKind,
    /// `None` for an event node.
    pub parent: Option<String>,
    /// The stored link, which may name a node of another parent.
    pub previous_sibling: Option<String>,
    /// Raw flags (random, warn if no child quest started).
    pub flags: u32,
    /// Raw quest node flags; 0 for the other kinds.
    pub quest_flags: u32,
    /// 0 sets none.
    pub max_concurrent_quests: u32,
    pub max_quests_to_run: u32,
    /// HNAM as stored.
    pub hours_until_reset: Option<f32>,
    pub conditions: Vec<Condition>,
    /// In record order; empty unless a quest node.
    pub quests: Vec<NodeQuest>,
}

impl StoryNode {
    pub fn random(&self) -> bool {
        self.flags & NODE_RANDOM != 0
    }

    pub fn warns_if_no_child_quest_started(&self) -> bool {
        self.flags & NODE_WARN_IF_NO_CHILD_QUEST_STARTED != 0
    }

    pub fn do_all_before_repeating(&self) -> bool {
        self.quest_flags & QUEST_DO_ALL_BEFORE_REPEATING != 0
    }

    pub fn shares_event(&self) -> bool {
        self.quest_flags & QUEST_SHARES_EVENT != 0
    }

    pub fn has_num_quests_to_run(&self) -> bool {
        self.quest_flags & QUEST_NUM_QUESTS_TO_RUN != 0
    }

    /// The name in messages: the editor id, else the form key.
    pub fn label(&self) -> &str {
        self.editor_id.as_deref().unwrap_or(&self.form_key)
    }
}

/// How a node's stored `previous_sibling` departs from one clean chain among its siblings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChainDefect {
    /// The predecessor is no sibling: a node of another parent, or none at all.
    ForeignPredecessor { node: String, predecessor: String },
    /// Two siblings name the same predecessor; `node` comes after `first`.
    SharedPredecessor {
        node: String,
        predecessor: String,
        first: String,
    },
    /// The sibling has no predecessor but another sibling has none either.
    ExtraHead { node: String, first: String },
    /// The chain loops back on itself; the node was taken as a head.
    Cycle { node: String },
}

/// The tree: nodes by form key and each parent's children in sibling order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StoryManagerTree {
    nodes: BTreeMap<String, StoryNode>,
    /// Children by parent form key; `None` holds the event nodes.
    children: BTreeMap<Option<String>, Vec<String>>,
    defects: Vec<ChainDefect>,
}

impl StoryManagerTree {
    /// Loads everything once; errors when a row is malformed or names a parent that does not exist.
    /// Callers check `DbSchema::story_manager_tables_present` first.
    pub(crate) fn from_connection(conn: &Connection) -> anyhow::Result<Self> {
        let mut nodes = load_nodes(conn)?;
        attach_conditions(conn, &mut nodes)?;
        attach_quests(conn, &mut nodes)?;
        Self::new(nodes.into_values())
    }

    /// Orders the children of every parent. A chain that departs from one clean run (see
    /// [`ChainDefect`]) is read as stored, not repaired, and logged; no node is dropped.
    pub fn new(nodes: impl IntoIterator<Item = StoryNode>) -> anyhow::Result<Self> {
        let mut by_key = BTreeMap::new();
        for node in nodes {
            let key = node.form_key.clone();
            if by_key.insert(key.clone(), node).is_some() {
                anyhow::bail!("story manager node {key} appears twice");
            }
        }
        let mut groups: BTreeMap<Option<String>, Vec<&StoryNode>> = BTreeMap::new();
        for node in by_key.values() {
            check_parent(node, &by_key)?;
            groups.entry(node.parent.clone()).or_default().push(node);
        }
        let mut children = BTreeMap::new();
        let mut defects = Vec::new();
        for (parent, siblings) in groups {
            let (order, found) = sibling_order(&siblings);
            children.insert(parent, order);
            defects.extend(found);
        }
        for defect in &defects {
            tracing::info!("story manager: {defect:?}; the chain is read as stored");
        }
        Ok(Self {
            nodes: by_key,
            children,
            defects,
        })
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn node(&self, form_key: &str) -> Option<&StoryNode> {
        self.nodes.get(form_key)
    }

    /// Every node in form key order.
    pub fn nodes(&self) -> impl Iterator<Item = &StoryNode> {
        self.nodes.values()
    }

    /// The nodes below `parent` in sibling order.
    pub fn children_of(&self, parent: &str) -> impl Iterator<Item = &StoryNode> {
        self.ordered(Some(parent))
    }

    /// The event nodes with this code, in sibling order among the roots.
    pub fn event_nodes(&self, code: EventCode) -> impl Iterator<Item = &StoryNode> {
        self.ordered(None)
            .filter(move |node| node.kind == StoryNodeKind::Event(code))
    }

    /// Every event node in sibling order among the roots.
    pub fn roots(&self) -> impl Iterator<Item = &StoryNode> {
        self.ordered(None)
    }

    pub fn defects(&self) -> &[ChainDefect] {
        &self.defects
    }

    fn ordered(&self, parent: Option<&str>) -> impl Iterator<Item = &StoryNode> {
        self.children
            .get(&parent.map(str::to_owned))
            .into_iter()
            .flatten()
            .filter_map(|key| self.nodes.get(key))
    }
}

fn check_parent(node: &StoryNode, nodes: &BTreeMap<String, StoryNode>) -> anyhow::Result<()> {
    let name = &node.form_key;
    match (&node.kind, &node.parent) {
        (StoryNodeKind::Event(_), None) => Ok(()),
        (StoryNodeKind::Event(_), Some(parent)) => {
            anyhow::bail!("story manager event node {name} names parent {parent}")
        }
        (_, None) => anyhow::bail!("story manager node {name} has no parent"),
        (_, Some(parent)) => match nodes.get(parent).map(|parent| parent.kind) {
            Some(StoryNodeKind::Event(_) | StoryNodeKind::Branch) => Ok(()),
            Some(StoryNodeKind::Quest) => {
                anyhow::bail!("story manager node {name} sits below the quest node {parent}")
            }
            None => anyhow::bail!(
                "story manager node {name} names parent {parent}, which does not exist"
            ),
        },
    }
}

/// The siblings in chain order. Starts are the nodes with no predecessor, then the nodes whose
/// predecessor is no sibling, then whatever a cycle left, each in form key order; a start is
/// followed by the nodes that name it, depth first.
fn sibling_order(siblings: &[&StoryNode]) -> (Vec<String>, Vec<ChainDefect>) {
    let keys: BTreeSet<&str> = siblings.iter().map(|node| node.form_key.as_str()).collect();
    let mut defects = Vec::new();
    let mut successors: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut heads = Vec::new();
    let mut foreign = Vec::new();
    for node in siblings {
        match node.previous_sibling.as_deref() {
            None => heads.push(node.form_key.as_str()),
            Some(predecessor) if keys.contains(predecessor) => {
                let named = successors.entry(predecessor).or_default();
                if let Some(first) = named.first() {
                    defects.push(ChainDefect::SharedPredecessor {
                        node: node.form_key.clone(),
                        predecessor: predecessor.to_owned(),
                        first: (*first).to_owned(),
                    });
                }
                named.push(node.form_key.as_str());
            }
            Some(predecessor) => {
                defects.push(ChainDefect::ForeignPredecessor {
                    node: node.form_key.clone(),
                    predecessor: predecessor.to_owned(),
                });
                foreign.push(node.form_key.as_str());
            }
        }
    }
    if let Some((first, rest)) = heads.split_first() {
        defects.extend(rest.iter().map(|node| ChainDefect::ExtraHead {
            node: (*node).to_owned(),
            first: (*first).to_owned(),
        }));
    }
    let mut order: Vec<&str> = Vec::with_capacity(siblings.len());
    let mut placed: BTreeSet<&str> = BTreeSet::new();
    for start in heads.into_iter().chain(foreign) {
        place_from(start, &successors, &mut order, &mut placed);
    }
    for key in &keys {
        if !placed.contains(key) {
            defects.push(ChainDefect::Cycle {
                node: (*key).to_owned(),
            });
            place_from(key, &successors, &mut order, &mut placed);
        }
    }
    (order.into_iter().map(str::to_owned).collect(), defects)
}

fn place_from<'a>(
    start: &'a str,
    successors: &BTreeMap<&'a str, Vec<&'a str>>,
    order: &mut Vec<&'a str>,
    placed: &mut BTreeSet<&'a str>,
) {
    let mut stack = vec![start];
    while let Some(key) = stack.pop() {
        if !placed.insert(key) {
            continue;
        }
        order.push(key);
        if let Some(next) = successors.get(key) {
            stack.extend(next.iter().rev());
        }
    }
}

struct NodeRow {
    form_key: String,
    editor_id: Option<String>,
    kind: String,
    parent: Option<String>,
    previous_sibling: Option<String>,
    flags: i64,
    quest_flags: Option<i64>,
    max_concurrent_quests: Option<i64>,
    max_quests_to_run: Option<i64>,
    hours_until_reset: Option<f64>,
    event: Option<String>,
}

fn load_nodes(conn: &Connection) -> anyhow::Result<BTreeMap<String, StoryNode>> {
    let rows = collect_rows(
        conn,
        "SELECT form_key, editor_id, kind, parent, previous_sibling, flags, quest_flags, \
         max_concurrent_quests, max_quests_to_run, hours_until_reset, event \
         FROM story_manager_nodes ORDER BY form_key",
        |row| {
            Ok(NodeRow {
                form_key: row.get(0)?,
                editor_id: row.get(1)?,
                kind: row.get(2)?,
                parent: row.get(3)?,
                previous_sibling: row.get(4)?,
                flags: row.get(5)?,
                quest_flags: row.get(6)?,
                max_concurrent_quests: row.get(7)?,
                max_quests_to_run: row.get(8)?,
                hours_until_reset: row.get(9)?,
                event: row.get(10)?,
            })
        },
    )?;
    rows.into_iter()
        .map(|row| {
            let node = node_from_row(row)?;
            Ok((node.form_key.clone(), node))
        })
        .collect()
}

fn node_from_row(row: NodeRow) -> anyhow::Result<StoryNode> {
    let name = format!("story manager node {}", row.form_key);
    let kind = match row.kind.as_str() {
        "event" => StoryNodeKind::Event(event_code(row.event.as_deref(), &name)?),
        "branch" => StoryNodeKind::Branch,
        "quest" => StoryNodeKind::Quest,
        other => anyhow::bail!("{name}: unknown kind {other}"),
    };
    let optional = |value: Option<i64>, column: &str| {
        value.map_or(Ok(0), |value| narrow(value, column, &name))
    };
    Ok(StoryNode {
        flags: narrow(row.flags, "flags", &name)?,
        quest_flags: optional(row.quest_flags, "quest_flags")?,
        max_concurrent_quests: optional(row.max_concurrent_quests, "max_concurrent_quests")?,
        max_quests_to_run: optional(row.max_quests_to_run, "max_quests_to_run")?,
        hours_until_reset: row.hours_until_reset.map(real32),
        form_key: row.form_key,
        editor_id: row.editor_id,
        kind,
        parent: row.parent,
        previous_sibling: row.previous_sibling,
        conditions: Vec::new(),
        quests: Vec::new(),
    })
}

fn event_code(event: Option<&str>, row: &str) -> anyhow::Result<EventCode> {
    let event = required(event, "event", row)?;
    <EventCode>::try_from(event.as_bytes())
        .map_err(|_| anyhow::anyhow!("{row}: event {event:?} is not four characters"))
}

fn attach_conditions(
    conn: &Connection,
    nodes: &mut BTreeMap<String, StoryNode>,
) -> anyhow::Result<()> {
    let mut conditions = load_conditions::<String>(
        conn,
        "story_manager_node_conditions",
        "node",
        "story manager node",
    )?;
    for (key, node) in nodes.iter_mut() {
        node.conditions = conditions.remove(key).unwrap_or_default();
    }
    reject_unclaimed(&conditions, "story manager node conditions")
}

fn attach_quests(conn: &Connection, nodes: &mut BTreeMap<String, StoryNode>) -> anyhow::Result<()> {
    let rows = collect_rows(
        conn,
        "SELECT node, ord, quest, flags, hours_until_reset FROM story_manager_node_quests \
         ORDER BY node, ord",
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, Option<f64>>(4)?,
            ))
        },
    )?;
    let mut by_node: HashMap<String, Vec<NodeQuest>> = HashMap::new();
    for (node, quest, flags, hours) in rows {
        let name = format!("story manager node {node} quest {quest}");
        by_node.entry(node).or_default().push(NodeQuest {
            flags: flags
                .map(|flags| narrow(flags, "flags", &name))
                .transpose()?,
            hours_until_reset: hours.map(real32),
            quest,
        });
    }
    for (key, node) in nodes.iter_mut() {
        node.quests = by_node.remove(key).unwrap_or_default();
    }
    reject_unclaimed(&by_node, "story manager node quests")
}

/// Fails on rows whose node was not loaded, which a dangling owner column causes.
fn reject_unclaimed<V>(leftover: &HashMap<String, V>, table: &str) -> anyhow::Result<()> {
    match leftover.keys().min() {
        None => Ok(()),
        Some(first) => anyhow::bail!("{table} name node {first}, which does not exist"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::test_support::database_with;

    const CONDITION_COLUMNS: &str =
        "ord, function, compare_op, or_flag, flags, compare_value, run_on";

    fn tree(statements: &str) -> anyhow::Result<StoryManagerTree> {
        let db = database_with(statements);
        Ok(db
            .get_story_manager_tree()?
            .expect("the schema has the tables"))
    }

    fn node(key: &str, kind: &str, parent: &str, previous: &str, extra: &str) -> String {
        let text = |value: &str| {
            if value.is_empty() {
                "NULL".to_owned()
            } else {
                format!("'{value}'")
            }
        };
        let event = if kind == "event" { "'SCPT'" } else { "NULL" };
        format!(
            "INSERT INTO story_manager_nodes (form_key, kind, parent, previous_sibling, flags, \
             quest_flags, max_concurrent_quests, max_quests_to_run, hours_until_reset, event) \
             VALUES ('{key}', '{kind}', {}, {}, {extra}, {event});",
            text(parent),
            text(previous)
        )
    }

    /// The columns after the sibling link: flags, quest flags, max concurrent, max to run, hours.
    const PLAIN: &str = "0, 0, 0, 0, NULL";

    fn order(tree: &StoryManagerTree, parent: &str) -> Vec<String> {
        tree.children_of(parent)
            .map(|node| node.form_key.clone())
            .collect()
    }

    #[test]
    fn children_are_listed_in_chain_order_whatever_their_keys() {
        let statements = [
            node("E", "event", "", "", PLAIN),
            node("C", "branch", "E", "", PLAIN),
            node("A", "branch", "E", "C", PLAIN),
            node("B", "quest", "E", "A", PLAIN),
        ]
        .concat();

        let tree = tree(&statements).unwrap();

        assert_eq!(order(&tree, "E"), ["C", "A", "B"]);
        assert_eq!(tree.defects(), []);
    }

    #[test]
    fn a_predecessor_of_another_parent_leaves_the_node_a_start_after_the_clean_chain() {
        let statements = [
            node("E", "event", "", "", PLAIN),
            node("P", "branch", "E", "", PLAIN),
            node("Q", "branch", "E", "P", PLAIN),
            node("X", "quest", "P", "Q", PLAIN),
            node("Y", "quest", "P", "X", PLAIN),
        ]
        .concat();

        let tree = tree(&statements).unwrap();

        assert_eq!(order(&tree, "P"), ["X", "Y"]);
        assert_eq!(
            tree.defects(),
            [ChainDefect::ForeignPredecessor {
                node: "X".into(),
                predecessor: "Q".into()
            }]
        );
    }

    #[test]
    fn two_nodes_naming_one_predecessor_both_stay_and_the_one_with_the_smaller_key_goes_first() {
        let statements = [
            node("E", "event", "", "", PLAIN),
            node("A", "quest", "E", "", PLAIN),
            node("C", "quest", "E", "A", PLAIN),
            node("B", "quest", "E", "A", PLAIN),
        ]
        .concat();

        let tree = tree(&statements).unwrap();

        assert_eq!(order(&tree, "E"), ["A", "B", "C"]);
        assert_eq!(
            tree.defects(),
            [ChainDefect::SharedPredecessor {
                node: "C".into(),
                predecessor: "A".into(),
                first: "B".into()
            }]
        );
    }

    #[test]
    fn a_chain_that_loops_is_still_listed_once_per_node() {
        let statements = [
            node("E", "event", "", "", PLAIN),
            node("A", "quest", "E", "B", PLAIN),
            node("B", "quest", "E", "A", PLAIN),
        ]
        .concat();

        let tree = tree(&statements).unwrap();

        assert_eq!(order(&tree, "E"), ["A", "B"]);
        assert_eq!(tree.defects(), [ChainDefect::Cycle { node: "A".into() }]);
    }

    #[test]
    fn event_nodes_are_found_by_code_and_flags_read_their_named_bits() {
        let statements = [
            node("E", "event", "", "", PLAIN),
            node("Q", "quest", "E", "", "3, 7, 2, 4, 12.5"),
        ]
        .concat();

        let tree = tree(&statements).unwrap();

        let events: Vec<&str> = tree
            .event_nodes(*b"SCPT")
            .map(|node| node.form_key.as_str())
            .collect();
        assert_eq!(events, ["E"]);
        assert_eq!(tree.event_nodes(*b"CLOC").count(), 0);
        let quest = tree.node("Q").unwrap();
        assert!(quest.random() && quest.warns_if_no_child_quest_started());
        assert!(quest.do_all_before_repeating() && quest.shares_event());
        assert!(quest.has_num_quests_to_run());
        assert_eq!(
            (
                quest.max_concurrent_quests,
                quest.max_quests_to_run,
                quest.hours_until_reset
            ),
            (2, 4, Some(12.5))
        );
    }

    #[test]
    fn node_quests_keep_their_record_order_and_their_own_reset_hours() {
        let statements = format!(
            "{}{}INSERT INTO story_manager_node_quests (node, ord, quest, flags, hours_until_reset) \
             VALUES ('Q', 0, 'Z', NULL, 576.0), ('Q', 1, 'A', NULL, NULL);",
            node("E", "event", "", "", PLAIN),
            node("Q", "quest", "E", "", PLAIN)
        );

        let tree = tree(&statements).unwrap();

        let quests: Vec<(&str, Option<f32>)> = tree
            .node("Q")
            .unwrap()
            .quests
            .iter()
            .map(|quest| (quest.quest.as_str(), quest.hours_until_reset))
            .collect();
        assert_eq!(quests, [("Z", Some(576.0)), ("A", None)]);
    }

    #[test]
    fn a_node_condition_is_attached_to_its_node() {
        let statements = format!(
            "{}{}INSERT INTO story_manager_node_conditions (node, {CONDITION_COLUMNS}) \
             VALUES ('Q', 0, 576, 0, 0, 0, 1.0, 0);",
            node("E", "event", "", "", PLAIN),
            node("Q", "quest", "E", "", PLAIN)
        );

        let tree = tree(&statements).unwrap();

        assert_eq!(tree.node("Q").unwrap().conditions.len(), 1);
        assert_eq!(tree.node("E").unwrap().conditions.len(), 0);
    }

    #[test]
    fn rows_that_name_a_missing_parent_or_a_quest_parent_are_refused() {
        let missing_parent = [node("Q", "quest", "GONE", "", PLAIN)].concat();
        let below_quest = [
            node("E", "event", "", "", PLAIN),
            node("Q", "quest", "E", "", PLAIN),
            node("R", "quest", "Q", "", PLAIN),
        ]
        .concat();
        let event_with_parent = [node("E", "event", "X", "", PLAIN)].concat();

        for (statements, expected) in [
            (missing_parent, "does not exist"),
            (below_quest, "below the quest node"),
            (event_with_parent, "names parent"),
        ] {
            let error = tree(&statements).unwrap_err();
            assert!(format!("{error:#}").contains(expected), "{error:#}");
        }
    }

    #[test]
    fn a_condition_row_of_an_unknown_node_is_refused() {
        let statements = format!(
            "{}INSERT INTO story_manager_node_conditions (node, {CONDITION_COLUMNS}) \
             VALUES ('NOPE', 0, 576, 0, 0, 0, 1.0, 0);",
            node("E", "event", "", "", PLAIN)
        );

        let error = tree(&statements).unwrap_err();

        assert!(format!("{error:#}").contains("NOPE"), "{error:#}");
    }

    #[test]
    fn a_database_without_the_tables_has_no_tree() {
        let db = database_with(
            "DROP TABLE story_manager_node_conditions; DROP TABLE story_manager_node_quests; \
             DROP TABLE story_manager_nodes;",
        );

        assert!(db.get_story_manager_tree().unwrap().is_none());
    }
}
