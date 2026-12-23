//! Every quest, alias and global function the script side and the engine reach, as `SimWorld`
//! methods. Each is a thin wrapper: it gathers the state beside the quests and calls one
//! `QuestSystem` operation.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::WorldInputs;
use super::conditions::QuestAliases;
use super::created::CreatedReference;
use super::errors::{
    AliasError, GlobalError, InstanceGlobalError, ObjectiveError, OwnerLookupError, QuestError,
    ResetError, ResetOutcome, ResolveError, StageError, StartError, StartOutcome,
};
use super::events::{QuestEventRecord, QuestNotice, StoryEvent, StoryEventCode};
use super::facts::RefTypes;
use super::keys::{
    AliasKey, AliasKind, LocationKey, QuestKey, RefKey, RefScriptType, ScriptObject,
    ScriptObjectEntry, ScriptRef,
};
use super::objectives::{ObjectiveChange, ObjectiveEnd};
use super::rules;
use super::script_vars::ScriptContext;
use super::seam::QuestStateView;
use super::state::QuestState;
use super::story::{StoryError, StoryOutcome, StoryReport};
use super::world_facts::WorldFacts;
use crate::assets::db::conditions::Condition;
use crate::assets::db::quests::QuestCatalog;
use crate::assets::db::story_manager::StoryManagerTree;
use crate::conditions::{Evaluation, evaluate_on};
use crate::sim::SimWorld;
use crate::sim::globals::GlobalStore;

/// The inputs from the fields beside the quests, borrowed apart from `self.quests` so the
/// quests can be borrowed mutably at the same time.
macro_rules! world {
    ($sim:ident) => {
        WorldInputs {
            globals: &$sim.globals,
            clock: &$sim.world_clock,
            facts: &$sim.ref_types,
            world: &$sim.world_facts,
        }
    };
}

impl SimWorld {
    /// Replaces the global values; whether or not the quest tables exist.
    pub fn install_globals(&mut self, store: GlobalStore) {
        self.globals = store;
    }

    /// Replaces the quest state with a new session's: every quest stopped. Evaluates no
    /// condition, starts nothing and queues nothing; see [`begin_new_game`](Self::begin_new_game).
    pub fn install_quests(&mut self, catalog: Arc<QuestCatalog>, ref_types: RefTypes) {
        self.quests.install(catalog);
        self.ref_types = ref_types;
    }

    /// Replaces the Story Manager tree and forgets what earlier story events started. Without
    /// one no story event starts a quest.
    pub fn install_story_manager(&mut self, tree: Arc<StoryManagerTree>) {
        self.quests.install_story_manager(tree);
    }

    /// Replaces what alias fills and quest conditions know about the world's references,
    /// locations and NPCs; until then they know nothing and every search finds nothing.
    pub fn install_world_facts(&mut self, facts: WorldFacts) {
        self.world_facts = facts;
    }

    /// Starts every start-game quest: the first moment any quest condition is evaluated. Then
    /// raises the engine's story events held since the session started, in the order they came,
    /// with `scripts`. Returns the quests that did not start, which it also logs.
    pub fn begin_new_game(&mut self, scripts: &ScriptContext<'_>) -> Vec<(QuestKey, StartError)> {
        let failures = self.quests.begin_new_game(&world!(self), scripts);
        for event in self.quests.open_engine_story_events() {
            self.raise_engine_event(&event, scripts);
        }
        let mut by_cause: BTreeMap<String, usize> = BTreeMap::new();
        for (quest, error) in &failures {
            let label = self
                .quests
                .catalog()
                .quest(quest.as_str())
                .map_or(quest.as_str(), |record| record.label());
            tracing::info!("quests: new game: {label} did not start: {error}");
            let cause = match error {
                StartError::AliasNotFilled { cause, .. } => cause.to_string(),
                other => other.to_string(),
            };
            *by_cause.entry(cause).or_default() += 1;
        }
        for (cause, count) in by_cause {
            tracing::info!("quests: new game: {count} quests did not start: {cause}");
        }
        failures
    }

    /// `Keyword.SendStoryEvent`: raises a script story event (`SCPT`) with the keyword, an
    /// optional location and two optional references and two integers, and starts the quests the
    /// Story Manager picks. `SendStoryEventAndWait` answers whether any started, until measured.
    #[expect(
        clippy::too_many_arguments,
        reason = "the frozen seam signature of `Keyword.SendStoryEvent`"
    )]
    pub fn send_story_event(
        &mut self,
        keyword: &str,
        location: Option<&LocationKey>,
        ref1: Option<&ScriptRef>,
        ref2: Option<&ScriptRef>,
        value1: i32,
        value2: i32,
        scripts: &ScriptContext<'_>,
    ) -> Result<StoryOutcome, StoryError> {
        let event = StoryEvent {
            code: StoryEventCode(*b"SCPT"),
            r1: ref1.cloned(),
            r2: ref2.cloned(),
            l1: location.cloned(),
            l2: None,
            k1: Some(keyword.to_owned()),
            f1: None,
            v1: Some(value1),
            v2: Some(value2),
        };
        self.raise_story_event(&event, scripts)
            .map(|report| report.outcome())
    }

    /// Raises any story event: the engine hooks and the debug switch. What stopped each node of
    /// the walk is in the report.
    pub fn raise_story_event(
        &mut self,
        event: &StoryEvent,
        scripts: &ScriptContext<'_>,
    ) -> Result<StoryReport, StoryError> {
        let report = self
            .quests
            .raise_story_event(event, &world!(self), scripts)?;
        tracing::debug!(
            "quests: story event {}: {} started, {} stopped",
            String::from_utf8_lossy(&event.code.0),
            report.started.len(),
            report.blocked.len()
        );
        Ok(report)
    }

    /// The quest with this editor id, case-insensitive.
    pub fn quest_key_by_editor_id(&self, editor_id: &str) -> Option<QuestKey> {
        self.quests.quest_by_editor_id(editor_id)
    }

    /// One quest's state for the debug tools; `None` for an unknown quest.
    pub fn quest_state(&self, quest: &QuestKey) -> Option<QuestStateView<'_>> {
        self.quests.state_view(quest)
    }

    // The queues.

    /// Turns recording of script events on or off. Off by default.
    pub fn set_quest_script_events(&mut self, enabled: bool) {
        self.quests.sink_mut().set_recording(enabled);
    }

    /// The sequence number the next recorded event will get.
    #[cfg(test)]
    pub fn next_quest_event_seq(&self) -> u64 {
        self.quests.sink().next_seq()
    }

    /// Whether there are recorded script events waiting to be drained.
    pub(crate) fn has_queued_quest_script_events(&self) -> bool {
        self.quests.sink().has_script_events()
    }

    /// How many recorded script events wait to be drained.
    pub(crate) fn queued_quest_script_event_count(&self) -> usize {
        self.quests.sink().script_event_count()
    }

    /// Every recorded script event since the last drain, oldest first.
    pub fn drain_quest_events(&mut self) -> Vec<QuestEventRecord> {
        self.quests.sink_mut().drain_script_events()
    }

    /// Every notice since the last drain, oldest first.
    pub fn drain_quest_notices(&mut self) -> Vec<QuestNotice> {
        self.quests.sink_mut().drain_notices()
    }

    // Objects and owners.

    pub fn quest_resolve_object(
        &self,
        form_key: &str,
        alias: Option<i32>,
    ) -> Result<ScriptObject, ResolveError> {
        self.quests.resolve_object(form_key, alias)
    }

    pub fn quest_parse_object(&self, host_key: &str) -> Result<ScriptObject, ResolveError> {
        self.quests.parse_object(host_key)
    }

    pub fn quest_script_objects(&self) -> impl Iterator<Item = ScriptObjectEntry> + '_ {
        self.quests.script_objects()
    }

    /// The references create-reference aliases made this session and still keep, in key order.
    /// Each stands where its anchor stands; nothing shows them in the world.
    pub fn quest_created_references(&self) -> Vec<CreatedReference> {
        self.world_facts.created().all()
    }

    pub fn quest_aliases_holding(&self, reference: &RefKey) -> Vec<(AliasKey, AliasKind)> {
        self.quests.aliases_holding(reference)
    }

    pub fn ref_script_type(&self, reference: &RefKey) -> Option<RefScriptType> {
        self.quests.ref_script_type(reference, &self.ref_types)
    }

    pub fn scene_owning_quest(&self, scene: &str) -> Result<QuestKey, OwnerLookupError> {
        self.quests.scene_owner(scene)
    }

    pub fn topic_info_owning_quest(&self, info: &str) -> Result<QuestKey, OwnerLookupError> {
        self.quests.topic_info_owner(info)
    }

    pub fn package_owning_quest(&self, package: &str) -> Result<QuestKey, OwnerLookupError> {
        self.quests.package_owner(package)
    }

    // Quest: start and stop.

    pub fn quest_start(
        &mut self,
        quest: &QuestKey,
        scripts: &ScriptContext<'_>,
    ) -> Result<StartOutcome, StartError> {
        self.quests.start(quest, None, &world!(self), scripts)
    }

    pub fn quest_stop(
        &mut self,
        quest: &QuestKey,
        scripts: &ScriptContext<'_>,
    ) -> Result<(), QuestError> {
        self.quests.stop(quest, &world!(self), scripts)
    }

    pub fn quest_reset(
        &mut self,
        quest: &QuestKey,
        scripts: &ScriptContext<'_>,
    ) -> Result<ResetOutcome, ResetError> {
        self.quests.reset(quest, &world!(self), scripts)
    }

    // Quest: run state.

    fn quest_state_of(&self, quest: &QuestKey) -> Result<&QuestState, QuestError> {
        self.quests
            .known(quest)
            .map(|(_, state)| state)
            .ok_or_else(|| QuestError::UnknownQuest(quest.clone()))
    }

    pub fn quest_is_running(&self, quest: &QuestKey) -> Result<bool, QuestError> {
        Ok(self.quest_state_of(quest)?.is_running())
    }

    pub fn quest_is_starting(&self, quest: &QuestKey) -> Result<bool, QuestError> {
        self.quest_state_of(quest)?;
        Ok(rules::is_starting_answer())
    }

    pub fn quest_is_stopping(&self, quest: &QuestKey) -> Result<bool, QuestError> {
        self.quest_state_of(quest)?;
        Ok(rules::is_stopping_answer())
    }

    pub fn quest_is_stopped(&self, quest: &QuestKey) -> Result<bool, QuestError> {
        Ok(!self.quest_state_of(quest)?.is_running())
    }

    pub fn quest_is_active(&self, quest: &QuestKey) -> Result<bool, QuestError> {
        Ok(self.quest_state_of(quest)?.active)
    }

    pub fn quest_is_completed(&self, quest: &QuestKey) -> Result<bool, QuestError> {
        Ok(self.quest_state_of(quest)?.completed)
    }

    pub fn quest_set_active(&mut self, quest: &QuestKey, active: bool) -> Result<(), QuestError> {
        self.quests.set_active(quest, active)
    }

    // Quest: stages.

    pub fn quest_get_current_stage_id(&self, quest: &QuestKey) -> Result<i32, QuestError> {
        Ok(i32::from(self.quest_state_of(quest)?.current_stage()))
    }

    pub fn quest_is_stage_done(&self, quest: &QuestKey, stage: i32) -> Result<bool, QuestError> {
        let state = self.quest_state_of(quest)?;
        Ok(u16::try_from(stage).is_ok_and(|stage| state.stages_done.contains(&stage)))
    }

    pub fn quest_set_current_stage_id(
        &mut self,
        quest: &QuestKey,
        stage: i32,
        scripts: &ScriptContext<'_>,
    ) -> Result<(), StageError> {
        self.quests.set_stage(quest, stage, &world!(self), scripts)
    }

    // Quest: end.

    pub fn quest_complete_quest(
        &mut self,
        quest: &QuestKey,
        scripts: &ScriptContext<'_>,
    ) -> Result<(), QuestError> {
        self.quests.complete_quest(quest, &world!(self), scripts)
    }

    /// Not a script function: see `QuestSystem::fail_quest`.
    pub fn quest_fail_quest(
        &mut self,
        quest: &QuestKey,
        scripts: &ScriptContext<'_>,
    ) -> Result<(), QuestError> {
        self.quests.fail_quest(quest, &world!(self), scripts)
    }

    pub fn quest_complete_all_objectives(
        &mut self,
        quest: &QuestKey,
    ) -> Result<(), ObjectiveError> {
        self.quests
            .end_all_objectives(quest, ObjectiveEnd::Complete)
    }

    pub fn quest_fail_all_objectives(&mut self, quest: &QuestKey) -> Result<(), ObjectiveError> {
        self.quests.end_all_objectives(quest, ObjectiveEnd::Fail)
    }

    // Quest: objectives.

    pub fn quest_has_objective(
        &self,
        quest: &QuestKey,
        objective: i32,
    ) -> Result<bool, QuestError> {
        self.quests.has_objective(quest, objective)
    }

    pub fn quest_is_objective_displayed(
        &self,
        quest: &QuestKey,
        objective: i32,
    ) -> Result<bool, QuestError> {
        Ok(self.quests.objective_flags(quest, objective)?.displayed)
    }

    pub fn quest_is_objective_completed(
        &self,
        quest: &QuestKey,
        objective: i32,
    ) -> Result<bool, QuestError> {
        Ok(self.quests.objective_flags(quest, objective)?.completed)
    }

    pub fn quest_is_objective_failed(
        &self,
        quest: &QuestKey,
        objective: i32,
    ) -> Result<bool, QuestError> {
        Ok(self.quests.objective_flags(quest, objective)?.failed)
    }

    pub fn quest_set_objective_displayed(
        &mut self,
        quest: &QuestKey,
        objective: i32,
        displayed: bool,
        force: bool,
    ) -> Result<(), ObjectiveError> {
        self.quests.set_objective(
            quest,
            objective,
            ObjectiveChange::Displayed {
                value: displayed,
                force,
            },
        )
    }

    pub fn quest_set_objective_completed(
        &mut self,
        quest: &QuestKey,
        objective: i32,
        completed: bool,
    ) -> Result<(), ObjectiveError> {
        self.quests
            .set_objective(quest, objective, ObjectiveChange::Completed(completed))
    }

    pub fn quest_set_objective_failed(
        &mut self,
        quest: &QuestKey,
        objective: i32,
        failed: bool,
    ) -> Result<(), ObjectiveError> {
        self.quests
            .set_objective(quest, objective, ObjectiveChange::Failed(failed))
    }

    /// Conditions of a record the quest owns (its scenes, their phases, the INFOs they say), with
    /// the quest's aliases as they are now as the run-on bindings.
    pub fn quest_conditions_evaluation(
        &self,
        quest: &QuestKey,
        conditions: &[Condition],
        scripts: &ScriptContext<'_>,
    ) -> Result<Evaluation, QuestError> {
        let state = self
            .quests
            .states
            .get(quest)
            .ok_or_else(|| QuestError::UnknownQuest(quest.clone()))?;
        let world = world!(self);
        let view = self.quests.condition_view(&world, scripts);
        Ok(evaluate_on(
            conditions,
            &view,
            &QuestAliases(&state.aliases),
        ))
    }

    // Quest: aliases, text, no-op.

    pub fn quest_get_alias(
        &self,
        quest: &QuestKey,
        alias_id: i32,
    ) -> Result<ScriptObject, ResolveError> {
        self.quests.get_alias(quest, alias_id)
    }

    pub fn quest_update_current_instance_global(
        &mut self,
        quest: &QuestKey,
        global: &str,
    ) -> Result<bool, InstanceGlobalError> {
        self.quests
            .update_instance_global(quest, global, &world!(self))
    }

    /// A no-op: there is no dialogue system.
    pub fn quest_reset_speech_challenges(&self, quest: &QuestKey) -> Result<(), QuestError> {
        self.quest_state_of(quest).map(|_| ())
    }

    // Alias.

    pub fn alias_get_owning_quest(&self, alias: &AliasKey) -> Result<QuestKey, AliasError> {
        self.quests.alias_record(alias)?;
        Ok(alias.quest().clone())
    }

    /// A no-op: a vanilla profiling switch.
    pub fn alias_start_object_profiling(&self, alias: &AliasKey) -> Result<(), AliasError> {
        self.quests.alias_record(alias).map(|_| ())
    }

    /// A no-op: a vanilla profiling switch.
    pub fn alias_stop_object_profiling(&self, alias: &AliasKey) -> Result<(), AliasError> {
        self.quests.alias_record(alias).map(|_| ())
    }

    /// A reference an alias let go of is deleted when its owner no longer runs and no other
    /// alias holds it.
    fn sweep_created_references(&self) {
        self.quests.sweep_created(&world!(self));
    }

    // Reference alias.

    pub fn ref_alias_get_reference(
        &self,
        alias: &AliasKey,
    ) -> Result<Option<ScriptRef>, AliasError> {
        self.quests.reference(alias)
    }

    pub fn ref_alias_force_ref_to(
        &mut self,
        alias: &AliasKey,
        reference: &ScriptRef,
    ) -> Result<(), AliasError> {
        self.quests.force_ref_to(alias, reference)?;
        self.sweep_created_references();
        Ok(())
    }

    pub fn ref_alias_clear(&mut self, alias: &AliasKey) -> Result<(), AliasError> {
        self.quests.clear_reference(alias)?;
        self.sweep_created_references();
        Ok(())
    }

    pub fn ref_alias_apply_to_ref(
        &mut self,
        alias: &AliasKey,
        reference: &RefKey,
    ) -> Result<(), AliasError> {
        self.quests.apply_to_ref(alias, reference)
    }

    pub fn ref_alias_remove_from_ref(
        &mut self,
        alias: &AliasKey,
        reference: &RefKey,
    ) -> Result<(), AliasError> {
        self.quests.remove_from_ref(alias, reference)
    }

    // Location alias.

    pub fn location_alias_get_location(
        &self,
        alias: &AliasKey,
    ) -> Result<Option<LocationKey>, AliasError> {
        self.quests.location(alias)
    }

    pub fn location_alias_force_location_to(
        &mut self,
        alias: &AliasKey,
        location: &LocationKey,
    ) -> Result<(), AliasError> {
        self.quests.force_location_to(alias, location)
    }

    pub fn location_alias_clear(&mut self, alias: &AliasKey) -> Result<(), AliasError> {
        self.quests.clear_location(alias)
    }

    // Collection alias.

    pub fn collection_get_count(&self, alias: &AliasKey) -> Result<i32, AliasError> {
        let count = self.quests.collection(alias)?.len();
        Ok(i32::try_from(count).unwrap_or(i32::MAX))
    }

    pub fn collection_get_at(&self, alias: &AliasKey, index: i32) -> Result<ScriptRef, AliasError> {
        self.quests.collection_at(alias, index)
    }

    pub fn collection_find(
        &self,
        alias: &AliasKey,
        reference: &RefKey,
    ) -> Result<Option<i32>, AliasError> {
        self.quests.collection_find(alias, reference)
    }

    pub fn collection_add_ref(
        &mut self,
        alias: &AliasKey,
        reference: &ScriptRef,
    ) -> Result<(), AliasError> {
        self.quests.collection_add(alias, reference)
    }

    pub fn collection_remove_ref(
        &mut self,
        alias: &AliasKey,
        reference: &RefKey,
    ) -> Result<(), AliasError> {
        self.quests.collection_remove(alias, reference)?;
        self.sweep_created_references();
        Ok(())
    }

    pub fn collection_remove_all(&mut self, alias: &AliasKey) -> Result<(), AliasError> {
        self.quests.collection_remove_all(alias)?;
        self.sweep_created_references();
        Ok(())
    }

    // Globals.

    pub fn global_value(&self, global: &str) -> Result<f32, GlobalError> {
        self.globals.value(global, &self.world_clock)
    }

    pub fn set_global_value(&mut self, global: &str, value: f32) -> Result<(), GlobalError> {
        self.globals.set(global, value, &mut self.world_clock)
    }
}
