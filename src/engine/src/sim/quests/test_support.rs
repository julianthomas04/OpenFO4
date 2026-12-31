//! Synthetic catalogs, a scripted filler, scripted script variables and a harness that runs the
//! quest operations with fixed world inputs.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use super::events::{QuestEvent, QuestNotice};
use super::facts::RefTypes;
use super::fill::{AliasDecision, AliasFiller, FillOutcome, FillRequest};
use super::keys::{AliasKey, AliasKind, QuestKey, RefKey, RefScriptType, ScriptRef};
use super::script_vars::{NoScriptVariables, ScriptContext, ScriptVariables};
use super::state::AliasContent;
use super::world_facts::WorldFacts;
use super::{QuestSystem, WorldInputs};
use crate::assets::db::conditions::{Comparand, CompareOp, Condition, ConditionParam};
use crate::assets::db::globals::GlobalTable;
use crate::assets::db::quests::{
    Alias, AliasFill, LogEntry, Objective, Quest, QuestCatalog, QuestStage,
};
use crate::conditions::test_support::{
    condition, number_param, record_param, text_param, with_params,
};
use crate::conditions::{GET_GLOBAL_VALUE, GET_STAGE, GET_STAGE_DONE, GET_VM_QUEST_VARIABLE};
use crate::sim::globals::GlobalStore;
use crate::sim::world_clock::WorldClock;

pub(super) const Q1: &str = "000801:Test.esm";
pub(super) const Q2: &str = "000802:Test.esm";
pub(super) const Q3: &str = "000803:Test.esm";
pub(super) const R1: &str = "000901:Test.esm";
pub(super) const R2: &str = "000902:Test.esm";
pub(super) const R3: &str = "000903:Test.esm";
pub(super) const L1: &str = "000A01:Test.esm";
pub(super) const L2: &str = "000A02:Test.esm";
pub(super) const COUNTER: &str = "000B01:Test.esm";
pub(super) const GAME_HOUR: &str = "000B02:Test.esm";

pub(super) const START_GAME_ENABLED: u32 = 0x1;
pub(super) const ALLOW_REPEATED_STAGES: u32 = 0x8;
pub(super) const RUN_ONCE: u32 = 0x100;
pub(super) const STARTUP: u32 = 0x2;
pub(super) const SHUTDOWN: u32 = 0x4;
pub(super) const COMPLETES: u32 = 0x1;
pub(super) const FAILS: u32 = 0x2;
pub(super) const RESERVES: u32 = 0x1;
pub(super) const OPTIONAL: u32 = 0x2;

pub(super) fn startup_stage_set(quest: &str, stage: u16, entries: &[u32]) -> QuestEvent {
    QuestEvent::StageSet {
        quest: qk(quest),
        stage,
        entries: entries.to_vec(),
        startup: true,
    }
}

pub(super) fn qk(quest: &str) -> QuestKey {
    QuestKey::new(quest)
}

pub(super) fn ak(quest: &str, alias_id: u32) -> AliasKey {
    AliasKey::new(qk(quest), alias_id)
}

pub(super) fn object_ref(key: &str) -> ScriptRef {
    ScriptRef {
        key: RefKey::new(key),
        script_type: RefScriptType::ObjectReference,
    }
}

pub(super) fn actor_ref(key: &str) -> ScriptRef {
    ScriptRef {
        key: RefKey::new(key),
        script_type: RefScriptType::Actor,
    }
}

pub(super) fn quest(form_key: &str, flags: u32) -> Quest {
    Quest {
        form_key: form_key.to_owned(),
        editor_id: None,
        name: None,
        priority: 0,
        quest_type: None,
        flags,
        event: None,
        text_globals: Vec::new(),
        stages: BTreeMap::new(),
        objectives: BTreeMap::new(),
        aliases: BTreeMap::new(),
        dialogue_conditions: Vec::new(),
        event_conditions: Vec::new(),
    }
}

pub(super) fn entry(index: u32, flags: u32, conditions: Vec<Condition>) -> LogEntry {
    LogEntry {
        row_id: i64::from(index),
        index,
        flags,
        text: None,
        next_quest: None,
        conditions,
    }
}

pub(super) fn log_updated(quest: &str, stage: u16, entry: u32) -> QuestNotice {
    QuestNotice::LogUpdated {
        quest: qk(quest),
        stage,
        entry,
    }
}

pub(super) fn with_stage(
    mut quest: Quest,
    index: u16,
    flags: u32,
    entries: Vec<LogEntry>,
) -> Quest {
    quest.stages.insert(
        index,
        QuestStage {
            index,
            flags,
            log_entries: entries,
        },
    );
    quest
}

pub(super) fn with_objectives(mut quest: Quest, indices: &[u16]) -> Quest {
    for &index in indices {
        quest.objectives.insert(
            index,
            Objective {
                index,
                flags: 0,
                text: None,
                targets: Vec::new(),
            },
        );
    }
    quest
}

pub(super) fn with_alias(
    mut quest: Quest,
    alias_id: u32,
    kind: AliasKind,
    flags: u32,
    fill: AliasFill,
) -> Quest {
    let ord = u32::try_from(quest.aliases.len()).unwrap();
    quest.aliases.insert(
        alias_id,
        Alias {
            row_id: i64::from(alias_id),
            alias_id,
            ord,
            kind,
            name: None,
            flags: Some(flags),
            fill,
            closest_to_alias: None,
            force_into_alias: None,
            display_name: None,
            display_text: None,
            max_initial_fill: None,
            forms: Vec::new(),
            linked_aliases: Vec::new(),
            conditions: Vec::new(),
        },
    );
    quest
}

pub(super) fn catalog(quests: Vec<Quest>) -> Arc<QuestCatalog> {
    Arc::new(QuestCatalog {
        quests: quests
            .into_iter()
            .map(|quest| (quest.form_key.clone(), quest))
            .collect(),
        ..QuestCatalog::default()
    })
}

/// `GetStageDone quest stage == 1`.
pub(super) fn stage_done_is(quest: &str, stage: i64, done: bool) -> Condition {
    with_params(
        condition(
            GET_STAGE_DONE,
            CompareOp::Equal,
            Comparand::Value(f32::from(u8::from(done))),
        ),
        record_param(quest),
        number_param(stage),
    )
}

/// `GetStage quest >= stage`.
pub(super) fn stage_at_least(quest: &str, stage: f32) -> Condition {
    with_params(
        condition(
            GET_STAGE,
            CompareOp::GreaterOrEqual,
            Comparand::Value(stage),
        ),
        record_param(quest),
        ConditionParam::default(),
    )
}

/// `GetGlobalValue global == value`.
pub(super) fn global_is(global: &str, value: f32) -> Condition {
    with_params(
        condition(GET_GLOBAL_VALUE, CompareOp::Equal, Comparand::Value(value)),
        record_param(global),
        ConditionParam::default(),
    )
}

/// `GetVMQuestVariable quest variable == value`.
pub(super) fn quest_variable_is(quest: &str, variable: &str, value: f32) -> Condition {
    with_params(
        condition(
            GET_VM_QUEST_VARIABLE,
            CompareOp::Equal,
            Comparand::Value(value),
        ),
        record_param(quest),
        text_param(variable),
    )
}

/// Answers each alias from a script, `Empty` where the script says nothing.
#[derive(Default)]
pub(super) struct ScriptedFiller(pub(super) HashMap<(String, u32), FillOutcome>);

impl ScriptedFiller {
    pub(super) fn with(mut self, quest: &str, alias_id: u32, outcome: FillOutcome) -> Self {
        self.0.insert((quest.to_owned(), alias_id), outcome);
        self
    }
}

impl AliasFiller for ScriptedFiller {
    fn fill(&self, request: &FillRequest<'_>) -> Vec<AliasDecision> {
        request
            .quest
            .aliases_in_record_order()
            .into_iter()
            .map(|alias| AliasDecision {
                alias_id: alias.alias_id,
                outcome: self
                    .0
                    .get(&(request.quest.form_key.clone(), alias.alias_id))
                    .cloned()
                    .unwrap_or(FillOutcome::Empty),
            })
            .collect()
    }
}

pub(super) fn filled_ref(key: &str) -> FillOutcome {
    FillOutcome::Filled(AliasContent::Ref(object_ref(key)))
}

/// Quest variables from a table; a variable not in it has no answer.
#[derive(Default)]
pub(super) struct TableVariables(pub(super) HashMap<(String, String), f32>);

impl ScriptVariables for TableVariables {
    fn quest_variable(&self, quest: &QuestKey, variable: &str) -> Option<f32> {
        self.0
            .get(&(quest.as_str().to_owned(), variable.to_owned()))
            .copied()
    }

    fn reference_variable(
        &self,
        _reference: &RefKey,
        _script: &str,
        _variable: &str,
    ) -> Option<f32> {
        None
    }
}

/// A quest system with fixed world inputs: a counter global, the hour global and the clock
/// fixture.
pub(super) struct Harness {
    pub(super) system: QuestSystem,
    pub(super) globals: GlobalStore,
    pub(super) clock: WorldClock,
    pub(super) facts: RefTypes,
    pub(super) world: WorldFacts,
}

impl Harness {
    pub(super) fn new(quests: Vec<Quest>, filler: ScriptedFiller) -> Self {
        let mut system = QuestSystem::with_filler(Box::new(filler));
        system.install(catalog(quests));
        system.sink_mut().set_recording(true);
        Self {
            system,
            globals: GlobalStore::new(GlobalTable {
                values: HashMap::from([(COUNTER.to_owned(), 0.0), (GAME_HOUR.to_owned(), 0.0)]),
                form_keys: HashMap::from([
                    ("TestCounter".to_owned(), COUNTER.to_owned()),
                    ("GameHour".to_owned(), GAME_HOUR.to_owned()),
                ]),
                ..GlobalTable::default()
            }),
            clock: WorldClock::fixture(),
            facts: RefTypes::default(),
            world: WorldFacts::default(),
        }
    }

    /// The production filler on these world facts.
    pub(super) fn with_data(quests: Vec<Quest>, world: WorldFacts, facts: RefTypes) -> Self {
        let mut harness = Self::plain(quests);
        let catalog = Arc::clone(&harness.system.catalog);
        harness.system = QuestSystem::default();
        harness.system.install(catalog);
        harness.system.sink_mut().set_recording(true);
        harness.world = world;
        harness.facts = facts;
        harness
    }

    pub(super) fn plain(quests: Vec<Quest>) -> Self {
        Self::new(quests, ScriptedFiller::default())
    }

    /// Runs `operation` with the harness's world inputs and no script variables.
    pub(super) fn run<T>(
        &mut self,
        operation: impl FnOnce(&mut QuestSystem, &WorldInputs<'_>, &ScriptContext<'_>) -> T,
    ) -> T {
        self.run_with(&NoScriptVariables, operation)
    }

    pub(super) fn run_with<T>(
        &mut self,
        variables: &dyn ScriptVariables,
        operation: impl FnOnce(&mut QuestSystem, &WorldInputs<'_>, &ScriptContext<'_>) -> T,
    ) -> T {
        let world = WorldInputs {
            globals: &self.globals,
            clock: &self.clock,
            facts: &self.facts,
            world: &self.world,
        };
        operation(&mut self.system, &world, &ScriptContext { variables })
    }

    pub(super) fn start(&mut self, quest: &str) -> Result<super::StartOutcome, super::StartError> {
        self.run(|system, world, scripts| system.start(&qk(quest), None, world, scripts))
    }

    pub(super) fn stop(&mut self, quest: &str) {
        self.run(|system, world, scripts| system.stop(&qk(quest), world, scripts))
            .unwrap();
    }

    pub(super) fn set_stage(&mut self, quest: &str, stage: i32) -> Result<(), super::StageError> {
        self.run(|system, world, scripts| system.set_stage(&qk(quest), stage, world, scripts))
    }

    /// The recorded script events since the last call.
    pub(super) fn events(&mut self) -> Vec<QuestEvent> {
        self.system
            .sink_mut()
            .drain_script_events()
            .into_iter()
            .map(|record| record.event)
            .collect()
    }

    pub(super) fn notices(&mut self) -> Vec<QuestNotice> {
        self.system.sink_mut().drain_notices()
    }

    /// Drains both queues and forgets what they held.
    pub(super) fn settle(&mut self) {
        self.events();
        self.notices();
    }

    pub(super) fn state(&self, quest: &str) -> &super::state::QuestState {
        &self.system.states[&qk(quest)]
    }
}
