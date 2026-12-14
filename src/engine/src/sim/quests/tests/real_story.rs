//! The Story Manager tree of the converted installation: loaded and checked structurally, then one
//! script event with an empty payload sent to it. The data is rebuilt as the installer changes,
//! so no counts are asserted; what the event would start and what stops the rest is printed.
//!
//! Run with `cargo test --lib sim::quests::tests::real_story -- --ignored --nocapture`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use super::real_install::{DecisionLog, RealWorld, RecordingFiller, decisions_by_fill_type};
use crate::assets::db::quests::AliasFill;
use crate::assets::db::story_manager::{StoryManagerTree, StoryNodeKind};
use crate::assets::db::test_support::installed_database;
use crate::sim::quests::events::{StoryEvent, StoryEventCode};
use crate::sim::quests::fill::DataFiller;
use crate::sim::quests::keys::LocationKey;
use crate::sim::quests::story::BlockedBy;
use crate::sim::quests::{QuestSystem, ScriptContext};

fn load_tree() -> StoryManagerTree {
    installed_database()
        .get_story_manager_tree()
        .unwrap()
        .expect("the database has the Story Manager tables")
}

/// Every node reachable from the event nodes, with the depth it sits at.
fn reachable(tree: &StoryManagerTree) -> BTreeMap<String, usize> {
    let mut depths = BTreeMap::new();
    let mut pending: Vec<(String, usize)> = tree
        .roots()
        .map(|root| (root.form_key.clone(), 0))
        .collect();
    while let Some((key, depth)) = pending.pop() {
        assert!(
            depths.insert(key.clone(), depth).is_none(),
            "{key} is reached twice"
        );
        pending.extend(
            tree.children_of(&key)
                .map(|child| (child.form_key.clone(), depth + 1)),
        );
    }
    depths
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn the_installed_tree_is_one_forest_of_event_nodes_with_every_node_below_one() {
    let tree = load_tree();
    let real = RealWorld::load();

    let depths = reachable(&tree);

    assert_eq!(depths.len(), tree.len(), "nodes no event node reaches");
    let mut events: BTreeSet<[u8; 4]> = BTreeSet::new();
    for node in tree.nodes() {
        match node.kind {
            StoryNodeKind::Event(code) => {
                assert!(node.parent.is_none(), "{} has a parent", node.form_key);
                events.insert(code);
            }
            StoryNodeKind::Branch | StoryNodeKind::Quest => {
                let parent = node.parent.as_deref().expect("a node below an event node");
                assert!(
                    tree.node(parent).is_some(),
                    "{} names {parent}",
                    node.form_key
                );
            }
        }
        let declared = tree
            .nodes()
            .filter(|other| other.parent.as_deref() == Some(node.form_key.as_str()))
            .count();
        assert_eq!(
            tree.children_of(&node.form_key).count(),
            declared,
            "children of {}",
            node.form_key
        );
        for entry in &node.quests {
            assert!(
                real.catalog.quest(&entry.quest).is_some(),
                "{} names the unknown quest {}",
                node.form_key,
                entry.quest
            );
        }
    }
    println!(
        "{} nodes, {} event codes, deepest node at depth {}, {} chain defects:",
        tree.len(),
        events.len(),
        depths.values().max().unwrap_or(&0),
        tree.defects().len()
    );
    for defect in tree.defects() {
        println!("  {defect:?}");
    }
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn a_script_event_with_an_empty_payload_reports_what_starts_and_what_stops_the_rest() {
    let real = RealWorld::load();
    let mut system = QuestSystem::default();
    system.install(real.catalog.clone());
    system.install_story_manager(std::sync::Arc::new(load_tree()));
    let event = StoryEvent {
        code: StoryEventCode(*b"SCPT"),
        r1: None,
        r2: None,
        l1: None,
        l2: None,
        k1: None,
        f1: None,
        v1: None,
        v2: None,
    };

    let report = system
        .raise_story_event(&event, &real.inputs(), &ScriptContext::without_scripts())
        .unwrap();

    println!(
        "SCPT with an empty payload starts {} quests:",
        report.started.len()
    );
    for quest in &report.started {
        println!("  {quest}");
    }
    let mut stops: BTreeMap<String, usize> = BTreeMap::new();
    for blocked in &report.blocked {
        let label = match &blocked.by {
            BlockedBy::ConditionsUnanswered { function } => {
                format!("a condition of function {function} cannot be answered")
            }
            other => format!("{other:?}"),
        };
        *stops.entry(label).or_default() += 1;
    }
    println!("what stopped nodes and quests:");
    for (label, count) in stops {
        println!("  {count:5}  {label}");
    }
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn a_change_of_location_event_reports_its_from_event_fills_by_reason() {
    let real = RealWorld::load();
    let mut locations: BTreeSet<&str> = BTreeSet::new();
    for alias in real
        .catalog
        .quests
        .values()
        .flat_map(|quest| quest.aliases.values())
    {
        if let AliasFill::SpecificLocation { location } = &alias.fill {
            locations.insert(location);
        }
    }
    let mut locations = locations.into_iter();
    let (new, old) = (
        locations.next().expect("a location the aliases name"),
        locations.next().expect("a second location"),
    );
    let decisions = Arc::new(Mutex::new(DecisionLog::new()));
    let mut system = QuestSystem::with_filler(Box::new(RecordingFiller {
        inner: DataFiller,
        decisions: Arc::clone(&decisions),
    }));
    system.install(real.catalog.clone());
    system.install_story_manager(Arc::new(load_tree()));
    let event = StoryEvent {
        code: StoryEventCode(*b"CLOC"),
        r1: None,
        r2: None,
        l1: Some(LocationKey::new(old)),
        l2: Some(LocationKey::new(new)),
        k1: None,
        f1: None,
        v1: None,
        v2: None,
    };

    let report = system
        .raise_story_event(&event, &real.inputs(), &ScriptContext::without_scripts())
        .unwrap();

    let decisions = decisions.lock().unwrap();
    let from_event: DecisionLog = decisions
        .iter()
        .filter(|(fill, _)| *fill == "from event")
        .cloned()
        .collect();
    println!(
        "CLOC from {old} to {new} starts {} quests; from-event fill decisions by reason:",
        report.started.len()
    );
    for (outcome, count) in decisions_by_fill_type(&from_event) {
        println!("  {count:5}  {outcome}");
    }
}
