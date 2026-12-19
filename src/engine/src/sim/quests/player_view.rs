//! What the player can see of the quests: which quests count, their text, the Pip-Boy entries
//! and the places the objectives point at.

use std::collections::{BTreeMap, HashSet};

use glam::Vec3;

use super::events::ObjectiveFlags;
use super::facts::PLAYER_REF;
use super::keys::{QuestKey, RefKey};
use super::seam::QuestStateView;
use super::state::{AliasContent, QuestState};
use super::text::{ResolvedText, TokenValues, format_global, resolve_tokens};
use crate::assets::db::quests::Quest;
use crate::bethesda_space::position_to_engine;
use crate::sim::SimWorld;
use crate::sim::pipboy::quests::{
    Quest as PipBoyQuest, QuestId, QuestObjective, QuestStatus as PipBoyQuestStatus,
};
use crate::utils::warn_once;

/// What the quest record says about the kind of quest, as stored: the HUD and the Pip-Boy sort and
/// announce by it. The flags are the raw record flags and the type the record's type name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestClass {
    pub quest_type: Option<String>,
    pub flags: u32,
    pub priority: u8,
}

/// A displayed, unfinished objective of a running quest, with a place the engine knows for it.
#[derive(Clone, Debug, PartialEq)]
pub struct QuestTarget {
    pub quest: QuestKey,
    pub objective: u16,
    pub reference: RefKey,
    /// Engine space.
    pub position: Vec3,
    /// The quest's tracked flag, for a consumer that marks tracked quests only.
    pub tracked: bool,
}

/// Whether the quest has a name and shows at least one of its objectives.
fn has_player_text(quest: &Quest, objectives: &BTreeMap<u16, ObjectiveFlags>) -> bool {
    let named = quest
        .name
        .as_deref()
        .is_some_and(|name| !name.trim().is_empty());
    named
        && objectives
            .iter()
            .any(|(index, flags)| flags.displayed && quest.objectives.contains_key(index))
}

/// Whether the player can see the quest: the HUD announces it and the Pip-Boy lists it. It has a
/// name, shows at least one objective, and is running or ended. To measure: vanilla's rule for
/// announcing and listing a quest; check against quests with a name and no displayed objective
/// (start-game quests), quests whose displayed objective has no text, a stopped quest that
/// completed or failed (listed here), and a failed quest (listed as completed).
fn visible_to_player(quest: &Quest, view: &QuestStateView<'_>) -> bool {
    (view.running || view.completed || view.failed) && has_player_text(quest, view.objectives)
}

/// The text of the latest log entry shown. To measure: "latest" is the highest stage with a
/// shown entry, not the one set last.
fn latest_log_text<'a>(quest: &'a Quest, view: &QuestStateView<'_>) -> Option<&'a str> {
    view.shown_entries
        .iter()
        .rev()
        .find_map(|(stage, index)| log_entry_text(quest, *stage, *index))
}

/// The text of a log entry; `None` for an entry that is missing or has none (most entries have
/// none, see `QuestNotice::LogUpdated`).
fn log_entry_text(quest: &Quest, stage: u16, entry: u32) -> Option<&str> {
    quest
        .stages
        .get(&stage)?
        .log_entries
        .iter()
        .find(|log_entry| log_entry.index == entry)?
        .text
        .as_deref()
        .filter(|text| !text.trim().is_empty())
}

struct TokenSource<'a> {
    world: &'a SimWorld,
    quest: &'a Quest,
    state: Option<&'a QuestState>,
}

impl TokenValues for TokenSource<'_> {
    /// The value the quest snapshotted for its text, else the live one. The token names the
    /// global by editor id, the stores by form key.
    fn global(&self, name: &str) -> Option<String> {
        let form_key = self.world.globals.lookup_key(name)?;
        let snapshot = self
            .state
            .and_then(|state| state.instance_globals.get(form_key).copied());
        snapshot
            .or_else(|| self.world.global_value(form_key).ok())
            .map(format_global)
    }

    /// The text of the alias: its display name message where the data gives one, else the name
    /// of the location or reference it holds. To measure: that vanilla puts the display name
    /// before the held name, and what a collection alias shows (here: nothing).
    fn alias(&self, name: &str) -> Option<String> {
        let alias = self.quest.aliases.values().find(|alias| {
            alias
                .name
                .as_deref()
                .is_some_and(|alias_name| alias_name.eq_ignore_ascii_case(name))
        })?;
        alias
            .display_text
            .clone()
            .or_else(|| self.held_name(alias.alias_id))
    }
}

impl TokenSource<'_> {
    fn held_name(&self, alias_id: u32) -> Option<String> {
        let facts = &self.world.world_facts;
        let name = match self.state?.aliases.get(&alias_id)? {
            AliasContent::Location(location) => facts.location_name(location.as_str()),
            AliasContent::Ref(reference) => facts.reference_name(reference.key.as_str()),
            AliasContent::Collection(_) => None,
        };
        name.map(str::to_owned)
    }
}

impl SimWorld {
    /// The text with its tokens resolved from the quest's state and the globals; a token the
    /// state cannot answer stays in the text and is logged once.
    pub fn quest_text(&self, quest: &QuestKey, text: &str) -> String {
        let Some(record) = self.quests.catalog().quest(quest.as_str()) else {
            return text.to_owned();
        };
        let source = TokenSource {
            world: self,
            quest: record,
            state: self.quests.known(quest).map(|(_, state)| state),
        };
        let ResolvedText { text, unresolved } = resolve_tokens(text, &source);
        for token in unresolved {
            warn_once(&format!("quest text {quest} {token}"), || {
                format!("quests: text of {} keeps the token {token}", record.label())
            });
        }
        text
    }

    /// Whether the player can see the quest: see [`visible_to_player`].
    pub fn quest_visible_to_player(&self, quest: &QuestKey) -> bool {
        self.quests
            .state_view(quest)
            .zip(self.quests.catalog().quest(quest.as_str()))
            .is_some_and(|(view, record)| visible_to_player(record, &view))
    }

    /// The type, flags and priority of the quest record; None for an unknown quest.
    pub fn quest_class(&self, quest: &QuestKey) -> Option<QuestClass> {
        let record = self.quests.catalog().quest(quest.as_str())?;
        Some(QuestClass {
            quest_type: record.quest_type.clone(),
            flags: record.flags,
            priority: record.priority,
        })
    }

    /// The quest's name for the player, tokens resolved; `None` for a quest without one.
    pub fn quest_display_name(&self, quest: &QuestKey) -> Option<String> {
        let name = self
            .quests
            .catalog()
            .quest(quest.as_str())?
            .name
            .as_deref()
            .filter(|name| !name.trim().is_empty())?;
        Some(self.quest_text(quest, name))
    }

    /// The text of the quest's objective for the player, tokens resolved.
    pub fn quest_objective_text(&self, quest: &QuestKey, objective: u16) -> Option<String> {
        let text = self
            .quests
            .catalog()
            .quest(quest.as_str())?
            .objectives
            .get(&objective)?
            .text
            .as_deref()
            .filter(|text| !text.trim().is_empty())?;
        Some(self.quest_text(quest, text))
    }

    /// The text of a log entry, tokens resolved like the other quest texts; `None` for an entry
    /// without text or one the quest does not have.
    pub fn quest_log_text(&self, quest: &QuestKey, stage: u16, entry: u32) -> Option<String> {
        let text = log_entry_text(self.quests.catalog().quest(quest.as_str())?, stage, entry)?;
        Some(self.quest_text(quest, text))
    }

    /// The marks for the compass: one per reference an alias holds that a displayed, unfinished
    /// objective of a running quest that has not completed or failed points at, where the world facts know its position. The
    /// conditions of an objective target are not evaluated yet (to measure), a location alias
    /// and the player have no mark, and a mark in another cell than the player's is not told
    /// apart from one in the same cell.
    pub fn quest_targets(&self) -> Vec<QuestTarget> {
        let mut targets = Vec::new();
        for record in self.quests.catalog().quests.values() {
            let key = QuestKey::new(record.form_key.as_str());
            let Some(view) = self.quests.state_view(&key) else {
                continue;
            };
            let ended = view.completed || view.failed;
            if !view.running || ended || !visible_to_player(record, &view) {
                continue;
            }
            for (&objective, flags) in view.objectives {
                if !flags.displayed || flags.completed || flags.failed {
                    continue;
                }
                targets.extend(
                    self.objective_places(record, &view, objective)
                        .into_iter()
                        .map(|(reference, position)| QuestTarget {
                            quest: key.clone(),
                            objective,
                            reference,
                            position,
                            tracked: view.active,
                        }),
                );
            }
        }
        targets
    }

    fn objective_places(
        &self,
        record: &Quest,
        view: &QuestStateView<'_>,
        objective: u16,
    ) -> Vec<(RefKey, Vec3)> {
        let Some(objective) = record.objectives.get(&objective) else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        objective
            .targets
            .iter()
            .filter_map(|target| {
                view.aliases
                    .iter()
                    .find(|(alias_id, _)| *alias_id == target.alias)
                    .map(|(_, content)| content)
            })
            .flat_map(|content| content.references())
            .filter(|reference| reference.key.as_str() != PLAYER_REF)
            .filter(|reference| seen.insert(reference.key.clone()))
            .filter_map(|reference| {
                let [x, y, z] = self
                    .world_facts
                    .known_reference(reference.key.as_str())?
                    .position?;
                Some((
                    reference.key.clone(),
                    position_to_engine(x as f32, y as f32, z as f32),
                ))
            })
            .collect()
    }

    /// Rebuilds the Pip-Boy's quest list from the quest state.
    pub(crate) fn refresh_pipboy_quests(&mut self) {
        self.pipboy.quests = self.pipboy_quests();
    }

    /// The quest of the Pip-Boy list that was tracked or untracked there, to the quest's
    /// active flag.
    pub(crate) fn route_pipboy_tracking(&mut self, id: &QuestId) {
        let Some(tracked) = self
            .pipboy
            .quests
            .iter()
            .find(|quest| &quest.id == id)
            .map(|quest| quest.tracked)
        else {
            return;
        };
        if let Err(error) = self.quest_set_active(&QuestKey::new(id.0.as_str()), tracked) {
            tracing::warn!("sim: tracking {id:?} not applied: {error}");
        }
    }

    fn pipboy_quests(&self) -> Vec<PipBoyQuest> {
        self.quests
            .catalog()
            .quests
            .values()
            .filter_map(|record| {
                let key = QuestKey::new(record.form_key.as_str());
                let view = self.quests.state_view(&key)?;
                visible_to_player(record, &view).then(|| self.pipboy_quest(&key, record, &view))
            })
            .collect()
    }

    fn pipboy_quest(
        &self,
        key: &QuestKey,
        record: &Quest,
        view: &QuestStateView<'_>,
    ) -> PipBoyQuest {
        let objectives = view
            .objectives
            .iter()
            .filter(|(_, flags)| flags.displayed)
            .filter_map(|(&index, flags)| {
                let text = self.quest_objective_text(key, index)?;
                Some(QuestObjective {
                    text,
                    completed: flags.completed,
                    target: self
                        .objective_places(record, view, index)
                        .first()
                        .map(|(_, position)| *position),
                })
            })
            .collect();
        PipBoyQuest {
            id: QuestId(key.as_str().to_owned()),
            name: self.quest_display_name(key).unwrap_or_default(),
            description: latest_log_text(record, view)
                .map_or_default(|text| self.quest_text(key, text)),
            status: if view.completed || view.failed {
                PipBoyQuestStatus::Completed
            } else {
                PipBoyQuestStatus::Active
            },
            tracked: view.active,
            objectives,
            vault_boy_swf: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::assets::db::globals::GlobalTable;
    use crate::assets::db::quest_world::{LocationRow, NpcRow, PlacedReferenceRow, QuestWorldRows};
    use crate::assets::db::quests::{AliasFill, ObjectiveTarget};
    use crate::sim::globals::GlobalStore;
    use crate::sim::pipboy::PipBoyAction;
    use crate::sim::quests::test_support::*;
    use crate::sim::quests::{AliasKind, RefTypes, ScriptContext, WorldFacts};
    use crate::sim::{EyeHeights, PlayerMovement, SimCommand, WorldClock};

    const NAMED: &str = Q1;
    const UNNAMED: &str = Q2;
    const OBJECTIVE: u16 = 1;

    fn named_quest() -> Quest {
        let mut record = with_alias(
            with_objectives(
                with_stage(quest(NAMED, 0), 10, 0, vec![entry(0, 0, vec![])]),
                &[OBJECTIVE, 2],
            ),
            1,
            AliasKind::Reference,
            0,
            AliasFill::Forced {
                reference: R1.into(),
            },
        );
        record.editor_id = Some("NamedQuest".into());
        record.name = Some("Find the <Global=TestCounter> keys".into());
        record.stages.get_mut(&10).unwrap().log_entries[0].text =
            Some("Entry <Global=TestCounter>".into());
        let objective = record.objectives.get_mut(&OBJECTIVE).unwrap();
        objective.text = Some("Search <Alias=Boss>".into());
        objective.targets.push(ObjectiveTarget {
            row_id: 1,
            alias: 1,
            flags: 0,
            keyword: None,
            conditions: Vec::new(),
        });
        record.objectives.get_mut(&2).unwrap().text = Some("Second".into());
        record
    }

    fn row_at(form_key: &str, base: &str) -> PlacedReferenceRow {
        PlacedReferenceRow {
            form_key: form_key.into(),
            base: base.into(),
            cell: None,
            persistent: true,
            initially_hidden: false,
            record_flags: Some(0),
            position: Some([1.0, 2.0, 3.0]),
        }
    }

    fn sim_with(quests: Vec<Quest>) -> SimWorld {
        sim_with_rows(quests, QuestWorldRows::default())
    }

    fn sim_with_rows(quests: Vec<Quest>, extra: QuestWorldRows) -> SimWorld {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        let catalog = catalog(quests);
        let mut rows = extra;
        rows.references.insert(
            0,
            PlacedReferenceRow {
                position: Some([100.0, 200.0, 300.0]),
                ..row_at(R1, "000C01:Test.esm")
            },
        );
        sim.install_globals(GlobalStore::new(GlobalTable {
            values: HashMap::from([(COUNTER.to_owned(), 3.0)]),
            form_keys: HashMap::from([("TestCounter".to_owned(), COUNTER.to_owned())]),
            ..GlobalTable::default()
        }));
        sim.install_world_facts(WorldFacts::build(&rows, &catalog));
        sim.install_quests(catalog, RefTypes::default());
        sim
    }

    fn start_and_show(sim: &mut SimWorld, objective: i32) {
        let scripts = ScriptContext::without_scripts();
        sim.quest_start(&qk(NAMED), &scripts).unwrap();
        sim.quest_set_objective_displayed(&qk(NAMED), objective, true, false)
            .unwrap();
    }

    fn pipboy_quests(sim: &mut SimWorld) -> Vec<PipBoyQuest> {
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        sim.pipboy_snapshot().model.quests.clone()
    }

    #[test]
    fn a_quest_has_player_text_only_with_a_name_and_a_displayed_objective_it_has() {
        let mut named = named_quest();
        let displayed = BTreeMap::from([(
            OBJECTIVE,
            ObjectiveFlags {
                displayed: true,
                ..ObjectiveFlags::default()
            },
        )]);
        let hidden = BTreeMap::from([(OBJECTIVE, ObjectiveFlags::default())]);
        let undefined = BTreeMap::from([(
            99,
            ObjectiveFlags {
                displayed: true,
                ..ObjectiveFlags::default()
            },
        )]);

        assert!(has_player_text(&named, &displayed));
        assert!(!has_player_text(&named, &hidden));
        assert!(!has_player_text(&named, &undefined));
        named.name = Some("  ".into());
        assert!(!has_player_text(&named, &displayed));
        named.name = None;
        assert!(!has_player_text(&named, &displayed));
    }

    #[test]
    fn a_quest_class_gives_the_type_flags_and_priority_of_the_record_and_none_for_an_unknown_quest()
    {
        let mut record = named_quest();
        record.quest_type = Some("Misc".into());
        record.flags = 0x11;
        record.priority = 60;
        let sim = sim_with(vec![record]);

        assert_eq!(
            sim.quest_class(&qk(NAMED)),
            Some(QuestClass {
                quest_type: Some("Misc".into()),
                flags: 0x11,
                priority: 60,
            })
        );
        assert_eq!(sim.quest_class(&qk("FFFFFF:Test.esm")), None);
    }

    #[test]
    fn a_log_entry_text_has_its_tokens_resolved_and_an_entry_without_text_has_none() {
        let mut record = named_quest();
        record
            .stages
            .get_mut(&10)
            .unwrap()
            .log_entries
            .push(entry(1, 0, vec![]));
        let sim = sim_with(vec![record]);

        assert_eq!(
            sim.quest_log_text(&qk(NAMED), 10, 0).as_deref(),
            Some("Entry 3")
        );
        assert_eq!(sim.quest_log_text(&qk(NAMED), 10, 1), None);
        assert_eq!(sim.quest_log_text(&qk(NAMED), 10, 7), None);
        assert_eq!(sim.quest_log_text(&qk(NAMED), 99, 0), None);
        assert_eq!(sim.quest_log_text(&qk(UNNAMED), 10, 0), None);
    }

    #[test]
    fn the_pipboy_lists_a_running_quest_with_its_shown_objectives_and_resolved_text() {
        let mut sim = sim_with(vec![named_quest()]);
        start_and_show(&mut sim, i32::from(OBJECTIVE));
        sim.quest_set_current_stage_id(&qk(NAMED), 10, &ScriptContext::without_scripts())
            .unwrap();

        let quests = pipboy_quests(&mut sim);

        assert_eq!(quests.len(), 1);
        let listed = &quests[0];
        assert_eq!(listed.id, QuestId(NAMED.to_owned()));
        assert_eq!(listed.name, "Find the 3 keys");
        assert_eq!(listed.description, "Entry 3");
        assert_eq!(listed.status, PipBoyQuestStatus::Active);
        assert!(!listed.tracked);
        assert_eq!(
            listed.objectives,
            [QuestObjective {
                text: "Search <Alias=Boss>".into(),
                completed: false,
                target: Some(position_to_engine(100.0, 200.0, 300.0)),
            }]
        );
    }

    #[test]
    fn the_pipboy_lists_no_quest_that_shows_no_objective_or_is_not_running() {
        let mut sim = sim_with(vec![named_quest()]);

        assert_eq!(pipboy_quests(&mut sim), []);
        sim.quest_start(&qk(NAMED), &ScriptContext::without_scripts())
            .unwrap();
        assert_eq!(pipboy_quests(&mut sim), []);
    }

    #[test]
    fn a_completed_quest_stays_listed_as_completed_with_its_completed_objective() {
        let mut sim = sim_with(vec![named_quest()]);
        start_and_show(&mut sim, i32::from(OBJECTIVE));
        sim.quest_set_objective_completed(&qk(NAMED), i32::from(OBJECTIVE), true)
            .unwrap();
        sim.quest_complete_quest(&qk(NAMED), &ScriptContext::without_scripts())
            .unwrap();

        let quests = pipboy_quests(&mut sim);

        assert_eq!(quests.len(), 1);
        assert_eq!(quests[0].status, PipBoyQuestStatus::Completed);
        assert!(quests[0].objectives[0].completed);
    }

    #[test]
    fn tracking_a_quest_in_the_pipboy_sets_the_quest_active_and_back() {
        let mut sim = sim_with(vec![named_quest()]);
        start_and_show(&mut sim, i32::from(OBJECTIVE));
        pipboy_quests(&mut sim);
        let id = QuestId(NAMED.to_owned());

        sim.apply(SimCommand::PipBoy(PipBoyAction::ToggleQuestTracked(
            id.clone(),
        )));
        assert_eq!(sim.quest_is_active(&qk(NAMED)), Ok(true));
        assert!(sim.pipboy_snapshot().model.quests[0].tracked);

        sim.apply(SimCommand::PipBoy(PipBoyAction::ToggleQuestTracked(id)));
        assert_eq!(sim.quest_is_active(&qk(NAMED)), Ok(false));
    }

    #[test]
    fn a_quest_made_active_elsewhere_shows_as_tracked_when_the_pipboy_opens() {
        let mut sim = sim_with(vec![named_quest()]);
        start_and_show(&mut sim, i32::from(OBJECTIVE));
        sim.quest_set_active(&qk(NAMED), true).unwrap();

        assert!(pipboy_quests(&mut sim)[0].tracked);
    }

    #[test]
    fn a_target_on_a_created_reference_is_where_the_reference_was_created() {
        let mut record = with_alias(
            named_quest(),
            2,
            AliasKind::Reference,
            0,
            AliasFill::Create {
                object: "000C02:Test.esm".into(),
                alias: 1,
                mode: 0,
                level: 0,
            },
        );
        record.objectives.get_mut(&OBJECTIVE).unwrap().targets[0].alias = 2;
        let mut sim = sim_with(vec![record]);

        start_and_show(&mut sim, i32::from(OBJECTIVE));

        assert_eq!(
            sim.quest_targets(),
            [QuestTarget {
                quest: qk(NAMED),
                objective: OBJECTIVE,
                reference: RefKey::new("FF000001"),
                position: position_to_engine(100.0, 200.0, 300.0),
                tracked: false,
            }]
        );
    }

    #[test]
    fn targets_are_the_places_of_displayed_unfinished_objectives_of_running_quests() {
        let mut sim = sim_with(vec![named_quest()]);
        assert_eq!(sim.quest_targets(), []);
        start_and_show(&mut sim, i32::from(OBJECTIVE));

        assert_eq!(
            sim.quest_targets(),
            [QuestTarget {
                quest: qk(NAMED),
                objective: OBJECTIVE,
                reference: RefKey::new(R1),
                position: position_to_engine(100.0, 200.0, 300.0),
                tracked: false,
            }]
        );

        sim.quest_set_objective_completed(&qk(NAMED), i32::from(OBJECTIVE), true)
            .unwrap();
        assert_eq!(sim.quest_targets(), []);
    }

    #[test]
    fn a_displayed_objective_without_a_target_gives_no_target() {
        let mut sim = sim_with(vec![named_quest()]);
        start_and_show(&mut sim, 2);

        assert_eq!(sim.quest_targets(), []);
    }

    #[test]
    fn a_stopped_quest_has_no_target() {
        let mut sim = sim_with(vec![named_quest()]);
        start_and_show(&mut sim, i32::from(OBJECTIVE));
        sim.quest_stop(&qk(NAMED), &ScriptContext::without_scripts())
            .unwrap();

        assert_eq!(sim.quest_targets(), []);
    }

    #[test]
    fn the_names_and_objective_texts_come_resolved_and_an_unnamed_quest_has_no_name() {
        let sim = sim_with(vec![named_quest(), quest(UNNAMED, 0)]);

        assert_eq!(
            sim.quest_display_name(&qk(NAMED)).as_deref(),
            Some("Find the 3 keys")
        );
        assert_eq!(
            sim.quest_objective_text(&qk(NAMED), OBJECTIVE).as_deref(),
            Some("Search <Alias=Boss>")
        );
        assert_eq!(sim.quest_display_name(&qk(UNNAMED)), None);
        assert_eq!(sim.quest_objective_text(&qk(NAMED), 99), None);
        assert_eq!(sim.quest_text(&qk("unknown"), "<Global=x>"), "<Global=x>");
    }

    #[test]
    fn an_alias_token_resolves_to_the_alias_display_name_when_the_data_has_one() {
        let mut record = named_quest();
        let alias = record.aliases.get_mut(&1).unwrap();
        alias.name = Some("Boss".into());
        alias.display_name = Some("01F68C:Test.esm".into());
        alias.display_text = Some("Kellogg".into());
        let sim = sim_with(vec![record]);

        assert_eq!(
            sim.quest_objective_text(&qk(NAMED), OBJECTIVE).as_deref(),
            Some("Search Kellogg")
        );
    }

    #[test]
    fn an_alias_token_resolves_to_the_name_of_the_location_the_alias_holds() {
        const PLACE: &str = "000D01:Test.esm";
        let mut record = with_alias(
            named_quest(),
            3,
            AliasKind::Location,
            0,
            AliasFill::SpecificLocation {
                location: PLACE.into(),
            },
        );
        record.aliases.get_mut(&3).unwrap().name = Some("Place".into());
        record.objectives.get_mut(&OBJECTIVE).unwrap().text = Some("Go to <Alias=Place>".into());
        let rows = QuestWorldRows {
            locations: vec![LocationRow {
                form_key: PLACE.into(),
                parent: None,
                keywords: Vec::new(),
            }],
            names: HashMap::from([(PLACE.to_owned(), "Diamond City".to_owned())]),
            ..QuestWorldRows::default()
        };
        let mut sim = sim_with_rows(vec![record], rows);
        let objective = |sim: &SimWorld| sim.quest_objective_text(&qk(NAMED), OBJECTIVE);

        assert_eq!(objective(&sim).as_deref(), Some("Go to <Alias=Place>"));
        sim.quest_start(&qk(NAMED), &ScriptContext::without_scripts())
            .unwrap();

        assert_eq!(objective(&sim).as_deref(), Some("Go to Diamond City"));
    }

    #[test]
    fn an_alias_token_resolves_to_the_name_of_the_actor_the_alias_holds() {
        const ACTOR: &str = "000D02:Test.esm";
        const NPC: &str = "000D03:Test.esm";
        let mut record = with_alias(
            named_quest(),
            3,
            AliasKind::Reference,
            0,
            AliasFill::Forced {
                reference: ACTOR.into(),
            },
        );
        record.aliases.get_mut(&3).unwrap().name = Some("Contact".into());
        record.objectives.get_mut(&OBJECTIVE).unwrap().text = Some("Meet <Alias=Contact>".into());
        let rows = QuestWorldRows {
            references: vec![row_at(ACTOR, NPC)],
            npcs: vec![NpcRow {
                form_key: NPC.into(),
                race: None,
                voice_type: None,
                flags: None,
                template: None,
                template_flags: None,
                keywords: None,
            }],
            names: HashMap::from([(NPC.to_owned(), "Piper".to_owned())]),
            ..QuestWorldRows::default()
        };
        let mut sim = sim_with_rows(vec![record], rows);

        sim.quest_start(&qk(NAMED), &ScriptContext::without_scripts())
            .unwrap();

        assert_eq!(
            sim.quest_objective_text(&qk(NAMED), OBJECTIVE).as_deref(),
            Some("Meet Piper")
        );
    }

    #[test]
    fn a_stopped_or_never_started_quest_is_not_visible_to_the_player() {
        let mut sim = sim_with(vec![named_quest()]);
        let _ = sim.quest_set_objective_displayed(&qk(NAMED), i32::from(OBJECTIVE), true, false);
        assert!(!sim.quest_visible_to_player(&qk(NAMED)));

        start_and_show(&mut sim, i32::from(OBJECTIVE));
        assert!(sim.quest_visible_to_player(&qk(NAMED)));

        sim.quest_stop(&qk(NAMED), &ScriptContext::without_scripts())
            .unwrap();
        assert!(!sim.quest_visible_to_player(&qk(NAMED)));
    }

    #[test]
    fn a_global_snapshot_of_the_quest_wins_over_the_live_value() {
        let mut record = named_quest();
        record.text_globals = vec![COUNTER.into()];
        let mut sim = sim_with(vec![record]);
        sim.quest_start(&qk(NAMED), &ScriptContext::without_scripts())
            .unwrap();
        sim.quest_update_current_instance_global(&qk(NAMED), COUNTER)
            .unwrap();
        sim.set_global_value(COUNTER, 9.0).unwrap();

        assert_eq!(
            sim.quest_display_name(&qk(NAMED)).as_deref(),
            Some("Find the 3 keys")
        );
    }
}
