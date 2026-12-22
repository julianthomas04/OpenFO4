//! The occurrences in the engine that raise story events: the player entering another location
//! (`CLOC`), an item joining the player (`AIPL`) and an item leaving the player (`REMP`).
//!
//! Which members each event carries is what the data reads of it: the Story Manager nodes and the
//! quests' own event conditions test `L1` and `L2` on `CLOC`, `F1`, `V1` and `V2` on `AIPL` and
//! `REMP`. A member's meaning that the data leaves open is a rule in `rules.rs`. The events go
//! through the same dispatch as a script's, with no script variables until a script machine
//! exists. One of before the new game is held and raised inside its begin, with the begin's
//! script variables.

use super::events::{StoryEvent, StoryEventCode};
use super::facts::PLAYER_REF;
use super::keys::{FormRef, LocationKey, RefKey, RefScriptType, ScriptRef};
use super::rules;
use super::script_vars::ScriptContext;
use super::story::StoryError;
use super::world_facts::{PlayerPlace, ReferenceLocation};
use crate::sim::inventory::ItemKind;
use crate::sim::{InventoryEvent, SimWorld};

const CHANGE_LOCATION: StoryEventCode = StoryEventCode(*b"CLOC");
const ADD_ITEM_TO_PLAYER: StoryEventCode = StoryEventCode(*b"AIPL");
const REMOVE_ITEM_FROM_PLAYER: StoryEventCode = StoryEventCode(*b"REMP");

/// The record type of a form no catalog entry describes.
const UNKNOWN_RECORD: [u8; 4] = *b"????";

impl SimWorld {
    /// Reports where the player stands. The caller reports each frame the world is shown, not
    /// while it loads. A change of the location raises `CLOC` (`L1` the old location, `L2` the new
    /// one, `R1` the player) once the new game began; the player's location is known to the quest
    /// conditions from the first report on.
    pub fn observe_player_place(&mut self, place: &PlayerPlace) {
        let location = self.world_facts.location_at(place);
        let previous = self.world_facts.player_location();
        if previous == location.map_or(ReferenceLocation::Nowhere, ReferenceLocation::At) {
            return;
        }
        let first_report = previous == ReferenceLocation::Unknown;
        let old = match previous {
            ReferenceLocation::At(location) => Some(LocationKey::new(location)),
            ReferenceLocation::Unknown | ReferenceLocation::Nowhere => None,
        };
        let new = location.map(LocationKey::new);
        self.world_facts
            .set_player_location(new.as_ref().map(LocationKey::as_str));
        if first_report && !rules::first_place_raises_change_location() {
            return;
        }
        self.raise_engine_story_event(|_| StoryEvent {
            r1: Some(player()),
            l1: old,
            l2: new,
            ..empty_event(CHANGE_LOCATION)
        });
    }

    /// Queues the event for the sound and the HUD. An added item, alone or in a take all, raises
    /// its story event at once; a dropped stack waits until the world took it
    /// ([`Self::confirm_item_drop`]), because the units return to the inventory when the world
    /// refuses the drop.
    pub(in crate::sim) fn record_inventory_event(&mut self, event: InventoryEvent) {
        match &event {
            InventoryEvent::Added { form_key, count }
            | InventoryEvent::TakenAll { form_key, count } => {
                self.raise_engine_story_event(|sim| {
                    sim.item_story_event(
                        ADD_ITEM_TO_PLAYER,
                        form_key,
                        *count,
                        rules::acquire_type_of_pickup(),
                    )
                });
            }
            // A drop raises its event in `confirm_item_drop`; the remove type of a store in a
            // container is unmeasured, so a store raises none yet.
            InventoryEvent::Dropped { .. } | InventoryEvent::Stored { .. } => {}
        }
        self.inventory_events.push(event);
    }

    /// Raises `REMP` for a stack the world took after the player dropped it.
    pub fn confirm_item_drop(&mut self, form_key: &str, count: u32) {
        self.raise_engine_story_event(|sim| {
            sim.item_story_event(
                REMOVE_ITEM_FROM_PLAYER,
                form_key,
                count,
                rules::remove_type_of_drop(),
            )
        });
    }

    fn item_story_event(
        &self,
        code: StoryEventCode,
        form_key: &str,
        count: u32,
        first_value: i32,
    ) -> StoryEvent {
        let record = self
            .pipboy
            .catalog
            .item(form_key)
            .map_or(UNKNOWN_RECORD, |item| record_type(item.kind));
        StoryEvent {
            r1: Some(player()),
            f1: Some(FormRef {
                key: form_key.to_owned(),
                record,
            }),
            v1: Some(first_value),
            v2: Some(rules::item_event_second_value(count)),
            ..empty_event(code)
        }
    }

    /// Raises the event `build` makes with the members of this moment. Before the new game has
    /// begun it is held, and raised inside the begin ([`Self::begin_new_game`]).
    fn raise_engine_story_event(&mut self, build: impl FnOnce(&Self) -> StoryEvent) {
        let event = build(self);
        if !self.quests.engine_story_events_open() {
            tracing::debug!(
                "quests: engine event {} held until the new game begins",
                code_of(&event)
            );
            self.quests.hold_engine_story_event(event);
            return;
        }
        self.raise_engine_event(&event, &ScriptContext::without_scripts());
    }

    /// Raises an engine story event with `scripts` and logs what it started.
    pub(super) fn raise_engine_event(&mut self, event: &StoryEvent, scripts: &ScriptContext<'_>) {
        let code = code_of(event);
        match self.raise_story_event(event, scripts) {
            Ok(report) => {
                tracing::debug!("quests: engine event {code} started {:?}", report.started);
            }
            Err(error @ StoryError::NoStoryManager) => {
                tracing::debug!("quests: engine event {code} raised nothing: {error}");
            }
        }
    }
}

fn code_of(event: &StoryEvent) -> String {
    String::from_utf8_lossy(&event.code.0).into_owned()
}

fn player() -> ScriptRef {
    ScriptRef {
        key: RefKey::new(PLAYER_REF),
        script_type: RefScriptType::Actor,
    }
}

fn empty_event(code: StoryEventCode) -> StoryEvent {
    StoryEvent {
        code,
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

fn record_type(kind: ItemKind) -> [u8; 4] {
    match kind {
        ItemKind::Weapon => *b"WEAP",
        ItemKind::Armor => *b"ARMO",
        ItemKind::Aid => *b"ALCH",
        ItemKind::Ammo => *b"AMMO",
        ItemKind::Misc => *b"MISC",
        ItemKind::Book => *b"BOOK",
        ItemKind::Holotape => *b"NOTE",
        ItemKind::Key => *b"KEYM",
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::assets::db::conditions::{Comparand, CompareOp, Condition, ConditionParam};
    use crate::assets::db::quest_world::{CellRow, QuestWorldRows};
    use crate::assets::db::story_manager::{NodeQuest, StoryManagerTree, StoryNode, StoryNodeKind};
    use crate::conditions::GET_EVENT_DATA;
    use crate::conditions::test_support::{condition, record_param, with_params};
    use crate::sim::inventory::{InventoryCategory, ItemDefinition, ItemDetails, ItemKind};
    use crate::sim::pipboy::{MarkerDiscoveryStart, PipBoyCatalog};
    use crate::sim::quests::facts::RefTypes;
    use crate::sim::quests::test_support::{Q1, Q2, Q3, catalog, qk, quest};
    use crate::sim::quests::world_facts::WorldFacts;
    use crate::sim::{EntityId, EyeHeights, PlayerMovement, WorldClock};

    const WORLDSPACE: &str = "000A00:Test.esm";
    const OLD_LOCATION: &str = "000C01:Test.esm";
    const NEW_LOCATION: &str = "000C02:Test.esm";
    const INTERIOR_OF_OLD: &str = "000D01:Test.esm";
    const OTHER_INTERIOR_OF_OLD: &str = "000D02:Test.esm";
    const EXTERIOR_OF_NEW: &str = "000D03:Test.esm";
    const EXTERIOR_WITHOUT_LOCATION: &str = "000D04:Test.esm";
    const ITEM: &str = "000E01:Test.esm";

    const IS_FORM: u32 = 0;
    const VALUE: u32 = 2;

    fn at_interior(cell: &str) -> PlayerPlace {
        PlayerPlace {
            worldspace: WORLDSPACE.to_owned(),
            interior_cell: Some(cell.to_owned()),
            grid: (0, 0),
        }
    }

    fn at_grid(x: i32, y: i32) -> PlayerPlace {
        PlayerPlace {
            worldspace: WORLDSPACE.to_owned(),
            interior_cell: None,
            grid: (x, y),
        }
    }

    fn old_place() -> PlayerPlace {
        at_interior(INTERIOR_OF_OLD)
    }

    fn new_place() -> PlayerPlace {
        at_grid(1, 2)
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

    /// A quest node below the event node of `code` that starts `quest` when `conditions` pass.
    fn quest_node(
        key: &str,
        code: [u8; 4],
        quest: &str,
        conditions: Vec<Condition>,
    ) -> [StoryNode; 2] {
        let root = node(&format!("{key}_ROOT"), StoryNodeKind::Event(code));
        let child = StoryNode {
            parent: Some(root.form_key.clone()),
            conditions,
            quests: vec![NodeQuest {
                quest: quest.to_owned(),
                flags: None,
                hours_until_reset: None,
            }],
            ..node(key, StoryNodeKind::Quest)
        };
        [root, child]
    }

    /// `GetEventData function member record op value`, the way the installer stores it.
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

    /// A sim whose quests Q1 to Q3 are stopped, with the given story nodes and a world of two
    /// interior cells of the old location, an exterior cell of the new location and an exterior
    /// cell without a location. The new game has not begun.
    fn sim_without_story_manager() -> SimWorld {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        let quests = catalog(vec![quest(Q1, 0), quest(Q2, 0), quest(Q3, 0)]);
        sim.install_quests(Arc::clone(&quests), RefTypes::default());
        let rows = QuestWorldRows {
            cells: vec![
                cell(INTERIOR_OF_OLD, Some(OLD_LOCATION), None),
                cell(OTHER_INTERIOR_OF_OLD, Some(OLD_LOCATION), None),
                cell(EXTERIOR_OF_NEW, Some(NEW_LOCATION), Some((1, 2))),
                cell(EXTERIOR_WITHOUT_LOCATION, None, Some((1, 3))),
            ],
            ..QuestWorldRows::default()
        };
        sim.install_world_facts(WorldFacts::build(&rows, &quests));
        sim.set_pipboy_catalog(
            Arc::new(PipBoyCatalog {
                items: vec![widget()],
                ..PipBoyCatalog::default()
            }),
            MarkerDiscoveryStart::All,
        );
        sim
    }

    fn sim_with(nodes: Vec<StoryNode>) -> SimWorld {
        let mut sim = sim_without_story_manager();
        sim.install_story_manager(Arc::new(StoryManagerTree::new(nodes).unwrap()));
        sim
    }

    fn begun(nodes: Vec<StoryNode>) -> SimWorld {
        let mut sim = sim_with(nodes);
        sim.begin_new_game(&ScriptContext::without_scripts());
        sim
    }

    fn running(sim: &SimWorld, quest: &str) -> bool {
        sim.quest_state(&qk(quest))
            .is_some_and(|state| state.running)
    }

    #[test]
    fn a_change_of_location_carries_the_old_and_the_new_location() {
        let [root, child] = quest_node(
            "N1",
            *b"CLOC",
            Q1,
            vec![is_form(*b"L1", OLD_LOCATION), is_form(*b"L2", NEW_LOCATION)],
        );
        let mut sim = begun(vec![root, child]);
        sim.observe_player_place(&old_place());
        assert!(!running(&sim, Q1), "the first place is no change");

        sim.observe_player_place(&new_place());

        assert!(running(&sim, Q1));
    }

    #[test]
    fn the_new_location_is_where_the_player_is_when_the_quests_conditions_run() {
        let [root, child] = quest_node(
            "N1",
            *b"CLOC",
            Q1,
            vec![with_params(
                condition(
                    crate::conditions::GET_IN_CURRENT_LOCATION,
                    CompareOp::Equal,
                    Comparand::Value(1.0),
                ),
                record_param(NEW_LOCATION),
                ConditionParam::default(),
            )],
        );
        let mut sim = begun(vec![root, child]);
        sim.observe_player_place(&old_place());

        sim.observe_player_place(&new_place());

        assert!(running(&sim, Q1));
    }

    #[test]
    fn the_first_place_after_the_new_game_raises_nothing() {
        let [root, child] = quest_node("N1", *b"CLOC", Q1, vec![]);
        let mut sim = begun(vec![root, child]);

        sim.observe_player_place(&old_place());

        assert!(!running(&sim, Q1));
    }

    #[test]
    fn another_cell_of_the_same_location_is_no_change() {
        let [root, child] = quest_node("N1", *b"CLOC", Q1, vec![]);
        let mut sim = begun(vec![root, child]);
        sim.observe_player_place(&old_place());

        sim.observe_player_place(&at_interior(OTHER_INTERIOR_OF_OLD));
        sim.observe_player_place(&old_place());

        assert!(!running(&sim, Q1));
    }

    #[test]
    fn leaving_for_a_place_without_a_location_raises_the_change_with_no_new_location() {
        let [root, child] = quest_node("N1", *b"CLOC", Q1, vec![is_form(*b"L1", NEW_LOCATION)]);
        let mut sim = begun(vec![root, child]);
        sim.observe_player_place(&new_place());

        sim.observe_player_place(&at_grid(1, 3));

        assert!(running(&sim, Q1));
    }

    #[test]
    fn a_cell_the_data_does_not_hold_counts_as_no_location() {
        let [root, child] = quest_node("N1", *b"CLOC", Q1, vec![is_form(*b"L1", OLD_LOCATION)]);
        let mut sim = begun(vec![root, child]);
        sim.observe_player_place(&old_place());

        sim.observe_player_place(&at_grid(40, 40));

        assert!(running(&sim, Q1));
    }

    #[test]
    fn no_change_of_location_raises_an_event_before_the_new_game_began() {
        let [root, child] = quest_node("N1", *b"CLOC", Q1, vec![]);
        let mut sim = sim_with(vec![root, child]);
        sim.observe_player_place(&old_place());
        sim.observe_player_place(&new_place());
        assert!(!running(&sim, Q1));

        sim.begin_new_game(&ScriptContext::without_scripts());
        sim.observe_player_place(&old_place());

        assert!(running(&sim, Q1), "the place seen before is the old one");
    }

    #[test]
    fn a_pickup_raises_the_item_and_the_count() {
        let [root, child] = quest_node(
            "N1",
            *b"AIPL",
            Q2,
            vec![
                is_form(*b"F1", ITEM),
                has_value(*b"V1", rules::acquire_type_of_pickup()),
                has_value(*b"V2", 3),
            ],
        );
        let mut sim = begun(vec![root, child]);

        sim.pick_up_item(EntityId(0xDEAD), ITEM, 3).unwrap();

        assert!(running(&sim, Q2));
        assert_eq!(sim.drain_inventory_events().len(), 1);
    }

    #[test]
    fn a_take_all_raises_the_story_event_of_an_added_item_with_the_same_data() {
        let [root, child] = quest_node(
            "N1",
            *b"AIPL",
            Q2,
            vec![
                is_form(*b"F1", ITEM),
                has_value(*b"V1", rules::acquire_type_of_pickup()),
                has_value(*b"V2", 3),
            ],
        );
        let mut sim = begun(vec![root, child]);

        sim.record_inventory_event(InventoryEvent::TakenAll {
            form_key: ITEM.to_owned(),
            count: 3,
        });

        assert!(running(&sim, Q2));
    }

    #[test]
    fn storing_in_a_container_raises_no_story_event() {
        for code in [*b"AIPL", *b"REMP"] {
            let [root, child] = quest_node("N1", code, Q2, vec![]);
            let mut sim = begun(vec![root, child]);

            sim.record_inventory_event(InventoryEvent::Stored {
                form_key: ITEM.to_owned(),
                count: 2,
            });

            assert!(!running(&sim, Q2), "{code:?} was raised by a store");
            assert_eq!(sim.drain_inventory_events().len(), 1);
        }
    }

    #[test]
    fn a_drop_raises_the_item_the_remove_type_and_the_count() {
        let [root, child] = quest_node(
            "N1",
            *b"REMP",
            Q3,
            vec![
                is_form(*b"F1", ITEM),
                has_value(*b"V1", rules::remove_type_of_drop()),
                has_value(*b"V2", 5),
            ],
        );
        let mut sim = begun(vec![root, child]);

        sim.record_inventory_event(InventoryEvent::Dropped {
            form_key: ITEM.to_owned(),
            count: 5,
        });
        assert!(!running(&sim, Q3), "the world has not taken the stack yet");
        sim.confirm_item_drop(ITEM, 5);

        assert!(running(&sim, Q3));
        assert_eq!(sim.drain_inventory_events().len(), 1);
    }

    #[test]
    fn a_pickup_before_the_new_game_began_raises_nothing_and_still_queues_its_event() {
        let [root, child] = quest_node("N1", *b"AIPL", Q2, vec![]);
        let mut sim = sim_with(vec![root, child]);

        sim.pick_up_item(EntityId(0xDEAD), ITEM, 1).unwrap();

        assert!(!running(&sim, Q2));
        assert_eq!(sim.drain_inventory_events().len(), 1);
    }

    #[test]
    fn without_a_story_manager_the_engine_events_raise_nothing_and_the_game_goes_on() {
        let mut sim = sim_without_story_manager();
        sim.begin_new_game(&ScriptContext::without_scripts());

        sim.observe_player_place(&old_place());
        sim.observe_player_place(&new_place());
        sim.pick_up_item(EntityId(0xDEAD), ITEM, 1).unwrap();

        assert_eq!(sim.drain_inventory_events().len(), 1);
    }
}
