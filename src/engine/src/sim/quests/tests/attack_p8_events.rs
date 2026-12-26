//! Attacks on the engine hooks that raise story events: a change of location, items joining and
//! leaving the player, and the `storyevent` debug command.

use std::collections::HashMap;
use std::sync::Arc;

use crate::assets::db::conditions::{Comparand, CompareOp, Condition, ConditionParam};
use crate::assets::db::quest_world::{CellRow, QuestWorldRows};
use crate::assets::db::story_manager::{NodeQuest, StoryManagerTree, StoryNode, StoryNodeKind};
use crate::audio::test_support::SharedBuffer;
use crate::conditions::test_support::{condition, record_param, with_params};
use crate::conditions::{GET_EVENT_DATA, GET_IN_CURRENT_LOCATION};
use crate::sim::inventory::{InventoryCategory, ItemDefinition, ItemDetails, ItemKind};
use crate::sim::pipboy::{MarkerDiscoveryStart, PipBoyCatalog};
use crate::sim::quests::debug_commands::{
    DebugCommandError, DebugQuestCommand, parse_debug_script,
};
use crate::sim::quests::events::QuestEvent;
use crate::sim::quests::script_vars::ScriptContext;
use crate::sim::quests::test_support::{
    Q1, Q2, Q3, TableVariables, catalog, qk, quest, quest_variable_is,
};
use crate::sim::quests::{RefTypes, WorldFacts};
use crate::sim::{
    EntityId, EyeHeights, InventoryEvent, PlayerMovement, PlayerPlace, SimWorld, WorldClock,
};

const WORLDSPACE: &str = "000A00:Test.esm";
const OLD_LOCATION: &str = "000C01:Test.esm";
const NEW_LOCATION: &str = "000C02:Test.esm";
const OLD_INTERIOR: &str = "000D01:Test.esm";
const NEW_EXTERIOR: &str = "000D03:Test.esm";
const NO_LOCATION_EXTERIOR: &str = "000D04:Test.esm";
const ITEM: &str = "000E01:Test.esm";
const UNLISTED_ITEM: &str = "000E02:Test.esm";

const IS_FORM: u32 = 0;
const VALUE: u32 = 2;

fn interior(cell: &str) -> PlayerPlace {
    PlayerPlace {
        worldspace: WORLDSPACE.to_owned(),
        interior_cell: Some(cell.to_owned()),
        grid: (0, 0),
    }
}

fn grid(x: i32, y: i32) -> PlayerPlace {
    PlayerPlace {
        worldspace: WORLDSPACE.to_owned(),
        interior_cell: None,
        grid: (x, y),
    }
}

fn old_place() -> PlayerPlace {
    interior(OLD_INTERIOR)
}

fn new_place() -> PlayerPlace {
    grid(1, 2)
}

fn place_without_location() -> PlayerPlace {
    grid(1, 3)
}

fn cell(form_key: &str, location: Option<&str>, grid: Option<(i32, i32)>) -> CellRow {
    CellRow {
        form_key: form_key.to_owned(),
        worldspace: grid.map(|_| WORLDSPACE.to_owned()),
        interior: grid.is_none(),
        location: location.map(str::to_owned),
        grid,
        persistent: false,
    }
}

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

/// One event node of `code` with a quest node below it for each `(quest, conditions)`.
fn event_tree(code: [u8; 4], children: Vec<(&str, Vec<Condition>)>) -> Vec<StoryNode> {
    let root = node("ROOT", StoryNodeKind::Event(code));
    let mut nodes = vec![root.clone()];
    let mut previous: Option<String> = None;
    for (index, (quest, conditions)) in children.into_iter().enumerate() {
        let key = format!("CHILD{index}");
        nodes.push(StoryNode {
            parent: Some(root.form_key.clone()),
            previous_sibling: previous.replace(key.clone()),
            conditions,
            quests: vec![NodeQuest {
                quest: quest.to_owned(),
                flags: None,
                hours_until_reset: None,
            }],
            ..node(&key, StoryNodeKind::Quest)
        });
    }
    nodes
}

fn event_data(function: u32, member: [u8; 2], record: Option<&str>, value: f32) -> Condition {
    let packed = i64::from(function) | i64::from(member[0]) << 16 | i64::from(member[1]) << 24;
    with_params(
        condition(GET_EVENT_DATA, CompareOp::Equal, Comparand::Value(value)),
        ConditionParam {
            num: Some(packed),
            ..ConditionParam::default()
        },
        record.map_or_else(ConditionParam::default, record_param),
    )
}

fn is_form(member: [u8; 2], record: &str) -> Condition {
    event_data(IS_FORM, member, Some(record), 1.0)
}

fn has_value(member: [u8; 2], value: i32) -> Condition {
    event_data(VALUE, member, None, value as f32)
}

fn widget() -> ItemDefinition {
    ItemDefinition {
        form_key: ITEM.to_owned(),
        kind: ItemKind::Misc,
        editor_id: None,
        name: "Widget".to_owned(),
        category: InventoryCategory::Misc,
        weight: 1.0,
        value: 1,
        details: ItemDetails::Misc,
    }
}

fn world_rows() -> QuestWorldRows {
    QuestWorldRows {
        cells: vec![
            cell(OLD_INTERIOR, Some(OLD_LOCATION), None),
            cell(NEW_EXTERIOR, Some(NEW_LOCATION), Some((1, 2))),
            cell(NO_LOCATION_EXTERIOR, None, Some((1, 3))),
        ],
        ..QuestWorldRows::default()
    }
}

fn sim_with(nodes: Vec<StoryNode>, rows: &QuestWorldRows) -> SimWorld {
    let mut sim = sim_without_story_manager(rows);
    sim.install_story_manager(Arc::new(StoryManagerTree::new(nodes).unwrap()));
    sim
}

fn sim_without_story_manager(rows: &QuestWorldRows) -> SimWorld {
    let mut sim = SimWorld::new(
        PlayerMovement::default(),
        EyeHeights::default(),
        WorldClock::fixture(),
    );
    let quests = catalog(vec![quest(Q1, 0), quest(Q2, 0), quest(Q3, 0)]);
    sim.install_quests(Arc::clone(&quests), RefTypes::default());
    sim.install_world_facts(WorldFacts::build(rows, &quests));
    sim.set_pipboy_catalog(
        Arc::new(PipBoyCatalog {
            items: vec![widget()],
            ..PipBoyCatalog::default()
        }),
        MarkerDiscoveryStart::All,
    );
    sim
}

fn begun(nodes: Vec<StoryNode>) -> SimWorld {
    let mut sim = sim_with(nodes, &world_rows());
    sim.begin_new_game(&ScriptContext::without_scripts());
    sim
}

fn running(sim: &SimWorld, quest: &str) -> bool {
    sim.quest_state(&qk(quest))
        .is_some_and(|state| state.running)
}

#[test]
fn a_round_trip_between_two_locations_raises_a_change_each_way() {
    let nodes = event_tree(
        *b"CLOC",
        vec![
            (
                Q1,
                vec![is_form(*b"L1", OLD_LOCATION), is_form(*b"L2", NEW_LOCATION)],
            ),
            (
                Q2,
                vec![is_form(*b"L1", NEW_LOCATION), is_form(*b"L2", OLD_LOCATION)],
            ),
        ],
    );
    let mut sim = begun(nodes);
    sim.observe_player_place(&old_place());
    sim.observe_player_place(&new_place());
    assert!(running(&sim, Q1));
    assert!(!running(&sim, Q2), "no way back yet");

    sim.observe_player_place(&old_place());

    assert!(running(&sim, Q2));
}

#[test]
fn the_same_place_reported_every_frame_raises_one_change_only() {
    let nodes = event_tree(*b"CLOC", vec![(Q1, vec![is_form(*b"L2", NEW_LOCATION)])]);
    let mut sim = begun(nodes);
    sim.observe_player_place(&old_place());
    sim.observe_player_place(&new_place());
    assert!(running(&sim, Q1));
    sim.run_quest_debug_script(&format!("stop {Q1}"));

    for _ in 0..3 {
        sim.observe_player_place(&new_place());
    }

    assert!(
        !running(&sim, Q1),
        "a repeat of the place started the quest again"
    );
}

#[test]
fn entering_a_location_from_a_place_without_one_carries_the_new_location() {
    let nodes = event_tree(*b"CLOC", vec![(Q1, vec![is_form(*b"L2", OLD_LOCATION)])]);
    let mut sim = begun(nodes);
    sim.observe_player_place(&place_without_location());
    assert!(!running(&sim, Q1), "the first place is no change");

    sim.observe_player_place(&old_place());

    assert!(running(&sim, Q1));
}

#[test]
fn a_player_in_no_location_is_not_in_any_location() {
    let not_in_new = with_params(
        condition(
            GET_IN_CURRENT_LOCATION,
            CompareOp::Equal,
            Comparand::Value(0.0),
        ),
        record_param(NEW_LOCATION),
        ConditionParam::default(),
    );
    let nodes = event_tree(*b"CLOC", vec![(Q1, vec![not_in_new])]);
    let mut sim = begun(nodes);
    sim.observe_player_place(&new_place());

    sim.observe_player_place(&place_without_location());

    assert!(running(&sim, Q1));
}

#[test]
fn the_place_seen_before_the_new_game_is_remembered() {
    let nodes = event_tree(*b"CLOC", vec![(Q1, vec![is_form(*b"L1", NEW_LOCATION)])]);
    let mut sim = sim_with(nodes, &world_rows());
    sim.observe_player_place(&new_place());
    sim.begin_new_game(&ScriptContext::without_scripts());
    assert!(!running(&sim, Q1), "the first place is no change");

    sim.observe_player_place(&old_place());

    assert!(running(&sim, Q1));
}

/// One event node per `(code, quest, conditions)`, each with its quest node below it.
fn event_trees(trees: Vec<([u8; 4], &str, Vec<Condition>)>) -> Vec<StoryNode> {
    trees
        .into_iter()
        .enumerate()
        .flat_map(|(index, (code, quest, conditions))| {
            let root = node(&format!("ROOT{index}"), StoryNodeKind::Event(code));
            let child = StoryNode {
                parent: Some(root.form_key.clone()),
                conditions,
                quests: vec![NodeQuest {
                    quest: quest.to_owned(),
                    flags: None,
                    hours_until_reset: None,
                }],
                ..node(&format!("CHILD{index}"), StoryNodeKind::Quest)
            };
            [root, child]
        })
        .collect()
}

fn started_quests(sim: &mut SimWorld) -> Vec<String> {
    sim.drain_quest_events()
        .into_iter()
        .filter_map(|record| match record.event {
            QuestEvent::Started { quest, .. } => Some(quest.as_str().to_owned()),
            _ => None,
        })
        .collect()
}

#[test]
fn held_engine_story_events_are_raised_at_the_begin_in_order_with_the_begins_script_context() {
    const READY: &str = "::ready_var";
    let nodes = event_trees(vec![
        (*b"AIPL", Q2, vec![]),
        (*b"CLOC", Q1, vec![quest_variable_is(Q1, READY, 1.0)]),
        (*b"REMP", Q3, vec![]),
    ]);
    let mut sim = sim_with(nodes, &world_rows());
    sim.set_quest_script_events(true);
    let variables = TableVariables(HashMap::from([((Q1.to_owned(), READY.to_owned()), 1.0)]));
    let logs = SharedBuffer::default();

    let before = {
        let _capture = logs.capture("debug");
        sim.observe_player_place(&new_place());
        sim.pick_up_item(EntityId(1), ITEM, 1).unwrap();
        sim.observe_player_place(&old_place());
        sim.record_inventory_event(InventoryEvent::Dropped {
            form_key: ITEM.to_owned(),
            count: 1,
        });
        sim.confirm_item_drop(ITEM, 1);
        started_quests(&mut sim)
    };
    let holds: Vec<String> = logs
        .drain()
        .lines()
        .filter(|line| line.contains("held until the new game begins"))
        .map(str::to_owned)
        .collect();
    let at_the_begin = {
        let _capture = logs.capture("debug");
        sim.begin_new_game(&ScriptContext {
            variables: &variables,
        });
        started_quests(&mut sim)
    };
    let raised: Vec<String> = logs
        .drain()
        .lines()
        .filter(|line| line.contains("engine event"))
        .map(str::to_owned)
        .collect();

    assert_eq!(before, Vec::<String>::new());
    assert_eq!(raised.len(), 3, "{raised:?}");
    assert!(
        raised[0].contains("AIPL started")
            && raised[1].contains("CLOC started")
            && raised[2].contains("REMP started"),
        "{raised:?}"
    );
    assert_eq!(holds.len(), 3, "{holds:?}");
    assert!(holds[0].contains("AIPL") && holds[1].contains("CLOC") && holds[2].contains("REMP"));
    assert_eq!(at_the_begin, [Q2, Q1, Q3]);
}

#[test]
fn an_engine_event_without_a_story_manager_is_logged_as_raising_nothing() {
    let mut sim = sim_without_story_manager(&world_rows());
    sim.begin_new_game(&ScriptContext::without_scripts());
    let logs = SharedBuffer::default();

    {
        let _capture = logs.capture("debug");
        sim.observe_player_place(&old_place());
        sim.observe_player_place(&new_place());
    }
    let raised: Vec<String> = logs
        .drain()
        .lines()
        .filter(|line| line.contains("engine event"))
        .map(str::to_owned)
        .collect();

    assert_eq!(raised.len(), 1, "{raised:?}");
    assert!(raised[0].contains("CLOC raised nothing"), "{raised:?}");
}

#[test]
fn a_pickup_of_an_unknown_item_raises_nothing_and_queues_nothing() {
    let nodes = event_tree(*b"AIPL", vec![(Q2, vec![])]);
    let mut sim = begun(nodes);

    let result = sim.pick_up_item(EntityId(1), UNLISTED_ITEM, 1);

    assert!(result.is_err());
    assert!(!running(&sim, Q2));
    assert_eq!(sim.drain_inventory_events(), []);
}

#[test]
fn each_pickup_raises_an_event_with_its_own_count() {
    let nodes = event_tree(
        *b"AIPL",
        vec![
            (Q2, vec![has_value(*b"V2", 1)]),
            (Q3, vec![has_value(*b"V2", 4)]),
        ],
    );
    let mut sim = begun(nodes);

    sim.pick_up_item(EntityId(1), ITEM, 1).unwrap();
    assert!(running(&sim, Q2));
    assert!(!running(&sim, Q3));
    sim.pick_up_item(EntityId(2), ITEM, 4).unwrap();

    assert!(running(&sim, Q3));
}

#[test]
fn a_count_beyond_the_range_of_an_event_value_saturates_without_a_panic() {
    let nodes = event_tree(*b"REMP", vec![(Q3, vec![has_value(*b"V2", i32::MAX)])]);
    let mut sim = begun(nodes);

    sim.record_inventory_event(InventoryEvent::Dropped {
        form_key: ITEM.to_owned(),
        count: u32::MAX,
    });
    sim.confirm_item_drop(ITEM, u32::MAX);

    assert!(running(&sim, Q3));
}

#[test]
fn an_item_event_for_an_unlisted_item_still_carries_its_key() {
    let nodes = event_tree(*b"AIPL", vec![(Q2, vec![is_form(*b"F1", UNLISTED_ITEM)])]);
    let mut sim = begun(nodes);

    sim.record_inventory_event(InventoryEvent::Added {
        form_key: UNLISTED_ITEM.to_owned(),
        count: 1,
    });

    assert!(running(&sim, Q2));
}

#[test]
fn a_story_event_typed_as_a_debug_command_starts_the_quest_without_a_new_game() {
    let nodes = event_tree(
        *b"AIPL",
        vec![(Q2, vec![is_form(*b"F1", ITEM), has_value(*b"V2", 7)])],
    );
    let mut sim = sim_with(nodes, &world_rows());

    sim.run_quest_debug_script(&format!("storyevent aipl f1=misc/{ITEM} v2=7"));

    assert!(running(&sim, Q2));
}

#[test]
fn a_typed_story_event_without_a_story_manager_is_refused() {
    let mut sim = SimWorld::new(
        PlayerMovement::default(),
        EyeHeights::default(),
        WorldClock::fixture(),
    );
    let command = parse_debug_script("storyevent CLOC").remove(0).unwrap();

    let result = sim.run_quest_debug(&command);

    assert!(matches!(result, Err(DebugCommandError::Refused(_))));
}

#[test]
fn a_story_event_value_outside_32_bits_or_with_a_fraction_is_refused() {
    for text in ["2147483648", "3.5", "", "0x10"] {
        let script = format!("storyevent AIPL V1={text}");
        assert!(
            matches!(
                parse_debug_script(&script).remove(0),
                Err(DebugCommandError::NotANumber { .. })
            ),
            "{script}"
        );
    }
    assert!(matches!(
        parse_debug_script("storyevent AIPL V1=+3 V2=-2147483648")
            .remove(0)
            .unwrap(),
        DebugQuestCommand::StoryEvent(event) if event.v1 == Some(3) && event.v2 == Some(i32::MIN)
    ));
}

/// Finding P8-F3: an empty member value parses and raises an event with a location named "".
#[test]
fn a_story_event_member_without_a_value_is_refused() {
    for member in ["L1", "L2", "K1", "R1", "R2"] {
        let script = format!("storyevent CLOC {member}=");
        assert!(parse_debug_script(&script).remove(0).is_err(), "{script}");
    }
}

/// Finding P8-F3: the record of `F1` is not checked to be letters.
#[test]
fn a_story_event_form_with_a_record_that_is_no_record_type_is_refused() {
    assert!(matches!(
        parse_debug_script("storyevent AIPL F1=1234/000E01:Test.esm").remove(0),
        Err(DebugCommandError::BadForm(_))
    ));
}

/// Finding P8-F4: a worldspace's persistent cell shares grid (0, 0) with the real cell; it must
/// not hide the real cell whatever order the rows list them in.
#[test]
fn a_persistent_cell_does_not_hide_the_cell_at_its_grid_position() {
    let persistent = CellRow {
        persistent: true,
        ..cell(NO_LOCATION_EXTERIOR, None, Some((0, 0)))
    };
    let real = cell(NEW_EXTERIOR, Some(NEW_LOCATION), Some((0, 0)));
    for cells in [
        vec![real.clone(), persistent.clone()],
        vec![persistent, real],
    ] {
        let rows = QuestWorldRows {
            cells,
            ..QuestWorldRows::default()
        };
        let facts = WorldFacts::build(&rows, &catalog(vec![quest(Q1, 0)]));

        assert_eq!(facts.location_at(&grid(0, 0)), Some(NEW_LOCATION));
    }
}
