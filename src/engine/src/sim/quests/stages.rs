//! Setting stages: the log entry conditions, the shown entry and its complete or fail flag.

use std::collections::BTreeSet;
use std::sync::Arc;

use super::conditions::QuestAliases;
use super::errors::{QuestError, StageError};
use super::events::{QuestEvent, QuestNotice};
use super::keys::QuestKey;
use super::lifecycle::StartCheck;
use super::rules::{self, StoppedQuestStage};
use super::script_vars::ScriptContext;
use super::state::QuestState;
use super::{QuestSystem, WorldInputs};
use crate::assets::db::quests::{LogEntry, Quest};
use crate::conditions::evaluate_on;
use crate::diag::events::stage_line;
use crate::diag::{Channel, emit_event};
use crate::utils::warn_once;

/// Why a stage is set, which decides how a stage done before is treated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StageSource {
    /// A caller asked for the stage; its repeat was checked before the commit.
    Set,
    Startup,
    Shutdown,
}

/// A way a quest ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ending {
    Completed,
    Failed,
}

impl QuestSystem {
    pub(crate) fn set_stage(
        &mut self,
        key: &QuestKey,
        stage: i32,
        world: &WorldInputs<'_>,
        scripts: &ScriptContext<'_>,
    ) -> Result<(), StageError> {
        let catalog = Arc::clone(&self.catalog);
        let (Some(quest), Some(state)) = (catalog.quest(key.as_str()), self.states.get(key)) else {
            return Err(StageError::UnknownQuest(key.clone()));
        };
        let index = u16::try_from(stage).map_err(|_| StageError::StageOutOfRange {
            quest: key.clone(),
            stage,
        })?;
        if !quest.stages.contains_key(&index) && !rules::undefined_stage_settable() {
            return Err(StageError::UndefinedStage {
                quest: key.clone(),
                stage: index,
            });
        }
        let start = if state.is_running() {
            None
        } else {
            match rules::stage_on_stopped_quest() {
                StoppedQuestStage::Refuse => return Err(StageError::NotRunning(key.clone())),
                StoppedQuestStage::StartFirst => {
                    match self
                        .check_start(key, None, world, scripts)
                        .map_err(StageError::StartFailed)?
                    {
                        StartCheck::Start(plan) => Some(plan),
                        StartCheck::AlreadyRunning => None,
                    }
                }
            }
        };
        let done = if start.is_some() {
            stages_done_after_start(quest, state).contains(&index)
        } else {
            state.stages_done.contains(&index)
        };
        if rules::stage_repeat_refused(quest, done) {
            return Err(StageError::AlreadyDone {
                quest: key.clone(),
                stage: index,
            });
        }
        if let Some(plan) = start {
            self.commit_start(key, None, plan, world, scripts);
        }
        self.commit_stage(quest, key, index, StageSource::Set, world, scripts);
        Ok(())
    }

    pub(crate) fn complete_quest(
        &mut self,
        key: &QuestKey,
        world: &WorldInputs<'_>,
        scripts: &ScriptContext<'_>,
    ) -> Result<(), QuestError> {
        self.end_quest(key, Ending::Completed, world, scripts)
    }

    /// Fails the quest as the fail flag of a shown log entry does. No script function does this
    /// on its own; the debug switch does.
    pub(crate) fn fail_quest(
        &mut self,
        key: &QuestKey,
        world: &WorldInputs<'_>,
        scripts: &ScriptContext<'_>,
    ) -> Result<(), QuestError> {
        self.end_quest(key, Ending::Failed, world, scripts)
    }

    fn end_quest(
        &mut self,
        key: &QuestKey,
        ending: Ending,
        world: &WorldInputs<'_>,
        scripts: &ScriptContext<'_>,
    ) -> Result<(), QuestError> {
        let (_, state) = self
            .known(key)
            .ok_or_else(|| QuestError::UnknownQuest(key.clone()))?;
        let running = state.is_running();
        if self.mark_ended(key, ending) && running && rules::completion_stops_quest() {
            self.commit_stop(key, world, scripts);
        }
        Ok(())
    }

    /// Sets the completed or failed flag and queues its notice; `false` if it was set already.
    fn mark_ended(&mut self, key: &QuestKey, ending: Ending) -> bool {
        let state = self.state_mut(key);
        let (flag, notice) = match ending {
            Ending::Completed => (
                &mut state.completed,
                QuestNotice::Completed { quest: key.clone() },
            ),
            Ending::Failed => (
                &mut state.failed,
                QuestNotice::Failed { quest: key.clone() },
            ),
        };
        if std::mem::replace(flag, true) {
            return false;
        }
        self.sink.notice(notice);
        true
    }

    /// The stage sequence: marks the stage done, reports the passing log entries and applies the
    /// shown entry's flags.
    pub(super) fn commit_stage(
        &mut self,
        quest: &Quest,
        key: &QuestKey,
        index: u16,
        source: StageSource,
        world: &WorldInputs<'_>,
        scripts: &ScriptContext<'_>,
    ) {
        let state = self.state_mut(key);
        if source != StageSource::Set
            && rules::stage_repeat_refused(quest, state.stages_done.contains(&index))
        {
            tracing::debug!(
                "quests: {source:?} stage {index} of {} is done already and does not repeat; skipped",
                quest.label()
            );
            return;
        }
        emit_event(Channel::Stages, &stage_line(key, index, source));
        state.stages_done.insert(index);
        let entries = quest
            .stages
            .get(&index)
            .map_or(&[][..], |stage| &stage.log_entries);
        let passed = self.passing_entries(quest, key, index, entries, world, scripts);
        self.sink.script(QuestEvent::StageSet {
            quest: key.clone(),
            stage: index,
            entries: passed.iter().map(|entry| entry.index).collect(),
            startup: source == StageSource::Startup,
        });
        let shown = rules::shown_log_entry(&passed);
        let state = self.states.entry(key.clone()).or_default();
        match shown {
            Some(entry) => state.shown_entries.insert(index, entry.index),
            None => state.shown_entries.remove(&index),
        };
        if let Some(entry) = shown {
            self.sink.notice(QuestNotice::LogUpdated {
                quest: key.clone(),
                stage: index,
                entry: entry.index,
            });
        }
        let running = state.is_running();
        let completes =
            shown.is_some_and(LogEntry::completes_quest) && self.mark_ended(key, Ending::Completed);
        let fails =
            shown.is_some_and(LogEntry::fails_quest) && self.mark_ended(key, Ending::Failed);
        let ended = completes || fails;
        if ended && running && source != StageSource::Shutdown && rules::completion_stops_quest() {
            self.commit_stop(key, world, scripts);
        }
    }

    /// The entries whose conditions hold, in record order. A condition that cannot be answered
    /// counts as not passed; its entry is recorded either way.
    fn passing_entries<'q>(
        &mut self,
        quest: &Quest,
        key: &QuestKey,
        index: u16,
        entries: &'q [LogEntry],
        world: &WorldInputs<'_>,
        scripts: &ScriptContext<'_>,
    ) -> Vec<&'q LogEntry> {
        let mut passed = Vec::new();
        let mut unanswered = Vec::new();
        {
            let view = self.condition_view(world, scripts);
            let aliases = QuestAliases(&self.states[key].aliases);
            for entry in entries {
                let evaluation = evaluate_on(&entry.conditions, &view, &aliases);
                if evaluation.passed {
                    passed.push(entry);
                }
                if let Some(first) = evaluation.unanswered.into_iter().next() {
                    unanswered.push((entry.index, first.error));
                }
            }
        }
        for (entry, error) in unanswered {
            warn_once(&format!("quests: log entry {key} {index} {entry}"), || {
                format!(
                    "quests: a condition of log entry {entry} of stage {index} of {} counts as not passed: {error}",
                    quest.label()
                )
            });
            self.unanswered_entries
                .insert((key.clone(), index, entry), error);
        }
        passed
    }
}

/// The stages a start would leave done: none of the old ones if the start clears progress, plus
/// the startup stages.
fn stages_done_after_start(quest: &Quest, state: &QuestState) -> BTreeSet<u16> {
    let mut done = if rules::restart_progress() && state.ever_started {
        BTreeSet::new()
    } else {
        state.stages_done.clone()
    };
    done.extend(rules::startup_stage_order(quest));
    done
}
