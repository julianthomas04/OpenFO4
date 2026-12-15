//! Start, stop, reset and the new-game starts. Every operation checks everything first and
//! commits after, so an `Err` leaves the state and both queues as they were.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use super::created::CreatedReference;
use super::errors::{
    AliasFillCause, DeferredFill, QuestError, ResetError, ResetOutcome, StartError, StartOutcome,
};
use super::events::{AliasTarget, QuestEvent, QuestNotice, StoryEvent};
use super::fill::{FillOutcome, FillRequest};
use super::keys::{AliasKey, QuestKey};
use super::rules::{self, SecondStart};
use super::script_vars::ScriptContext;
use super::stages::StageSource;
use super::state::{AliasContent, QuestState, RunState};
use super::{QuestSystem, WorldInputs};
use crate::assets::db::quests::{Alias, Quest};
use crate::utils::error_once;

/// What a start commits: the fills in record order, and the optional aliases left empty.
#[derive(Debug, Default)]
pub(super) struct StartPlan {
    fills: Vec<(u32, AliasContent)>,
    /// The references the fills create, to register before the fills commit.
    created: Vec<CreatedReference>,
    unfilled_optional: BTreeMap<u32, AliasFillCause>,
}

pub(super) enum StartCheck {
    AlreadyRunning,
    Start(StartPlan),
}

impl QuestSystem {
    pub(crate) fn start(
        &mut self,
        quest: &QuestKey,
        story: Option<StoryEvent>,
        world: &WorldInputs<'_>,
        scripts: &ScriptContext<'_>,
    ) -> Result<StartOutcome, StartError> {
        match self.check_start(quest, story.as_ref(), world, scripts)? {
            StartCheck::AlreadyRunning => Ok(StartOutcome::AlreadyRunning),
            StartCheck::Start(plan) => {
                self.commit_start(quest, story, plan, world, scripts);
                Ok(StartOutcome::Started)
            }
        }
    }

    pub(crate) fn stop(
        &mut self,
        quest: &QuestKey,
        world: &WorldInputs<'_>,
        scripts: &ScriptContext<'_>,
    ) -> Result<(), QuestError> {
        let (_, state) = self
            .known(quest)
            .ok_or_else(|| QuestError::UnknownQuest(quest.clone()))?;
        if state.is_running() {
            self.commit_stop(quest, world, scripts);
        }
        Ok(())
    }

    pub(crate) fn reset(
        &mut self,
        quest: &QuestKey,
        world: &WorldInputs<'_>,
        scripts: &ScriptContext<'_>,
    ) -> Result<ResetOutcome, ResetError> {
        let (record, state) = self
            .known(quest)
            .ok_or_else(|| ResetError::UnknownQuest(quest.clone()))?;
        if !rules::reset_allowed(record) {
            return Err(ResetError::RunOnce(quest.clone()));
        }
        let was_running = state.is_running();
        let story = state.story().cloned();
        let restart = rules::restart_after_reset(was_running, record);
        if was_running {
            self.commit_stop(quest, world, scripts);
        }
        self.state_mut(quest).clear_progress();
        self.sink.script(QuestEvent::Reset {
            quest: quest.clone(),
        });
        if !restart {
            return Ok(ResetOutcome::Reset);
        }
        Ok(match self.start(quest, story, world, scripts) {
            Ok(_) => ResetOutcome::Restarted,
            Err(error) => ResetOutcome::RestartFailed(error),
        })
    }

    /// Starts every start-game quest in `rules::start_order`; returns the ones that did not start.
    pub(crate) fn begin_new_game(
        &mut self,
        world: &WorldInputs<'_>,
        scripts: &ScriptContext<'_>,
    ) -> Vec<(QuestKey, StartError)> {
        let catalog = Arc::clone(&self.catalog);
        rules::start_order(&catalog)
            .into_iter()
            .filter_map(|quest| {
                let key = QuestKey::new(quest.form_key.as_str());
                self.start(&key, None, world, scripts)
                    .err()
                    .map(|error| (key, error))
            })
            .collect()
    }

    pub(super) fn check_start(
        &self,
        key: &QuestKey,
        story: Option<&StoryEvent>,
        world: &WorldInputs<'_>,
        scripts: &ScriptContext<'_>,
    ) -> Result<StartCheck, StartError> {
        let (quest, state) = self
            .known(key)
            .ok_or_else(|| StartError::UnknownQuest(key.clone()))?;
        if state.is_running() {
            return match rules::start_when_running() {
                SecondStart::Succeed => Ok(StartCheck::AlreadyRunning),
                SecondStart::Fail => Err(StartError::AlreadyRunning(key.clone())),
            };
        }
        if quest.run_once() && state.ever_started {
            return Err(StartError::RunOnceEnded(key.clone()));
        }
        self.plan_fills(key, quest, story, world, scripts)
            .map(StartCheck::Start)
    }

    /// Asks the filler for every alias and keeps the first required alias that stays empty.
    fn plan_fills(
        &self,
        key: &QuestKey,
        quest: &Quest,
        story: Option<&StoryEvent>,
        world: &WorldInputs<'_>,
        scripts: &ScriptContext<'_>,
    ) -> Result<StartPlan, StartError> {
        let view = self.condition_view(world, scripts);
        let decisions = self.filler.fill(&FillRequest {
            quest,
            story,
            states: &self.states,
            reservations: &self.reservations,
            facts: world.facts,
            world: world.world,
            conditions: &view,
        });
        let mut outcomes: HashMap<u32, FillOutcome> = decisions
            .into_iter()
            .map(|decision| (decision.alias_id, decision.outcome))
            .collect();
        let mut plan = StartPlan::default();
        for alias in quest.aliases_in_record_order() {
            let outcome = outcomes
                .remove(&alias.alias_id)
                .unwrap_or_else(|| missing_decision(quest, alias));
            let cause = match outcome {
                FillOutcome::Filled(content) => {
                    plan.fills.push((alias.alias_id, content));
                    continue;
                }
                FillOutcome::Created { content, reference } => {
                    plan.fills.push((alias.alias_id, content));
                    plan.created.push(*reference);
                    continue;
                }
                FillOutcome::Empty => AliasFillCause::Empty,
                FillOutcome::Failed(failure) => AliasFillCause::Failed(failure),
                FillOutcome::Deferred(deferred) => AliasFillCause::Deferred(deferred),
            };
            let empty = cause == AliasFillCause::Empty;
            if !alias.is_optional() && (!empty || rules::empty_required_alias_blocks()) {
                return Err(StartError::AliasNotFilled {
                    alias: AliasKey::new(key.clone(), alias.alias_id),
                    cause,
                });
            }
            if !empty {
                plan.unfilled_optional.insert(alias.alias_id, cause);
            }
        }
        if let Some(extra) = outcomes.keys().min() {
            error_once(
                &format!("quests: filler extra alias {}", quest.form_key),
                || {
                    format!(
                        "quests: the alias filler decided alias {extra} of {}, which has no such alias; ignored",
                        quest.label()
                    )
                },
            );
        }
        Ok(plan)
    }

    /// The start sequence: fills, `Started`, then the startup stages.
    pub(super) fn commit_start(
        &mut self,
        key: &QuestKey,
        story: Option<StoryEvent>,
        plan: StartPlan,
        world: &WorldInputs<'_>,
        scripts: &ScriptContext<'_>,
    ) {
        let catalog = Arc::clone(&self.catalog);
        let Some(quest) = catalog.quest(key.as_str()) else {
            return;
        };
        let state = self.state_mut(key);
        if rules::restart_progress() && state.ever_started {
            state.clear_progress();
        }
        state.run = RunState::Running {
            story: story.clone(),
        };
        state.ever_started = true;
        state.unfilled_optional = plan.unfilled_optional;
        for reference in plan.created {
            if let Err(duplicate) = world.world.created().register(reference) {
                error_once(&format!("quests: {duplicate}"), || {
                    format!("quests: {duplicate}; the fill keeps the reference already there")
                });
            }
        }
        for (alias_id, content) in plan.fills {
            if let Some(alias) = quest.aliases.get(&alias_id) {
                self.fill_alias(key, alias, content);
            }
        }
        self.sink.script(QuestEvent::Started {
            quest: key.clone(),
            story,
        });
        self.sink
            .notice(QuestNotice::Started { quest: key.clone() });
        for stage in rules::startup_stage_order(quest) {
            self.commit_stage(quest, key, stage, StageSource::Startup, world, scripts);
        }
    }

    /// The stop sequence: the shutdown stages, every alias cleared, `Stopped`.
    pub(super) fn commit_stop(
        &mut self,
        key: &QuestKey,
        world: &WorldInputs<'_>,
        scripts: &ScriptContext<'_>,
    ) {
        let catalog = Arc::clone(&self.catalog);
        let Some(quest) = catalog.quest(key.as_str()) else {
            return;
        };
        let shutdown: BTreeSet<u16> = quest
            .stages
            .values()
            .filter(|stage| stage.is_shutdown())
            .map(|stage| stage.index)
            .collect();
        for stage in shutdown {
            self.commit_stage(quest, key, stage, StageSource::Shutdown, world, scripts);
        }
        for alias in quest.aliases_in_record_order() {
            self.clear_alias(&AliasKey::new(key.clone(), alias.alias_id), alias);
        }
        let state = self.state_mut(key);
        state.run = RunState::Stopped;
        state.unfilled_optional.clear();
        self.sweep_created(world);
        self.sink.script(QuestEvent::Stopped { quest: key.clone() });
    }

    /// Deletes every created reference whose quest is not running and that no alias holds. A
    /// reference another quest held past its owner's stop goes when its last holder lets go: on
    /// the holder's stop or when the holding alias is cleared or refilled.
    pub(crate) fn sweep_created(&self, world: &WorldInputs<'_>) {
        if rules::created_reference_survives_stop() {
            return;
        }
        let created = world.world.created();
        for reference in created.all() {
            let owner_running = self
                .states
                .get(reference.owner.quest())
                .is_some_and(QuestState::is_running);
            if !owner_running && self.aliases_holding(&reference.key).is_empty() {
                created.delete(&reference.key);
            }
        }
    }

    /// Stores what the alias now holds, reserves it where the alias reserves, and reports each
    /// element.
    pub(super) fn fill_alias(&mut self, quest: &QuestKey, alias: &Alias, content: AliasContent) {
        let key = AliasKey::new(quest.clone(), alias.alias_id);
        if alias.reserves() {
            for reference in content.references() {
                self.reservations.reserve(&reference.key, &key);
            }
        }
        for target in targets(&content) {
            self.sink.script(QuestEvent::AliasFilled {
                alias: key.clone(),
                target,
            });
        }
        self.state_mut(quest)
            .set_alias_content(alias.alias_id, Some(content));
    }

    /// Empties the alias, releases what it reserved and reports each element it held.
    pub(super) fn clear_alias(&mut self, key: &AliasKey, alias: &Alias) {
        let Some(content) = self.state_mut(key.quest()).aliases.remove(&alias.alias_id) else {
            return;
        };
        for reference in content.references() {
            self.reservations.release(&reference.key, key);
        }
        for target in targets(&content) {
            self.sink.script(QuestEvent::AliasCleared {
                alias: key.clone(),
                target,
            });
        }
    }

    /// Every catalog quest has a state from install on; a missing one is made rather than
    /// panicking.
    pub(super) fn state_mut(&mut self, quest: &QuestKey) -> &mut QuestState {
        self.states.entry(quest.clone()).or_default()
    }
}

/// The elements of an alias's content as event targets, in index order.
fn targets(content: &AliasContent) -> Vec<AliasTarget> {
    match content {
        AliasContent::Location(location) => vec![AliasTarget::Location(location.clone())],
        AliasContent::Ref(_) | AliasContent::Collection(_) => content
            .references()
            .iter()
            .cloned()
            .map(AliasTarget::Ref)
            .collect(),
    }
}

/// A filler that skips an alias is a bug in the filler; the alias counts as not built.
fn missing_decision(quest: &Quest, alias: &Alias) -> FillOutcome {
    error_once(
        &format!(
            "quests: filler skipped {} {}",
            quest.form_key, alias.alias_id
        ),
        || {
            format!(
                "quests: the alias filler gave no decision for alias {} of {}; treated as not built",
                alias.alias_id,
                quest.label()
            )
        },
    );
    FillOutcome::Deferred(DeferredFill::NotBuilt)
}
