//! Objective flags: reads, single writes and the all-objectives writes, each change reported as
//! a notice.

use super::QuestSystem;
use super::errors::{ObjectiveError, QuestError};
use super::events::{ObjectiveFlags, QuestNotice};
use super::keys::QuestKey;
use super::rules;

/// One write to one objective.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ObjectiveChange {
    /// `force` shows a displayed objective again.
    Displayed {
        value: bool,
        force: bool,
    },
    Completed(bool),
    Failed(bool),
}

/// The flag `CompleteAllObjectives` or `FailAllObjectives` sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ObjectiveEnd {
    Complete,
    Fail,
}

impl QuestSystem {
    pub(crate) fn has_objective(&self, key: &QuestKey, objective: i32) -> Result<bool, QuestError> {
        let (quest, _) = self
            .known(key)
            .ok_or_else(|| QuestError::UnknownQuest(key.clone()))?;
        Ok(u16::try_from(objective).is_ok_and(|index| quest.objectives.contains_key(&index)))
    }

    /// All false for an objective the quest does not define.
    pub(crate) fn objective_flags(
        &self,
        key: &QuestKey,
        objective: i32,
    ) -> Result<ObjectiveFlags, QuestError> {
        let (_, state) = self
            .known(key)
            .ok_or_else(|| QuestError::UnknownQuest(key.clone()))?;
        Ok(u16::try_from(objective).map_or_else(
            |_| ObjectiveFlags::default(),
            |index| state.objective(index),
        ))
    }

    pub(crate) fn set_objective(
        &mut self,
        key: &QuestKey,
        objective: i32,
        change: ObjectiveChange,
    ) -> Result<(), ObjectiveError> {
        let index = self.check_objective_write(key, objective)?;
        let state = self.state_mut(key);
        let before = state.objective(index);
        let mut after = before;
        let mut forced = false;
        match change {
            ObjectiveChange::Displayed { value, force } => {
                after.displayed = value;
                forced = force && value;
            }
            ObjectiveChange::Completed(value) => {
                after.completed = value;
                after.displayed |= value && rules::complete_displays();
            }
            ObjectiveChange::Failed(value) => after.failed = value,
        }
        state.set_objective(index, after);
        if after != before || forced {
            self.sink.notice(QuestNotice::ObjectiveChanged {
                quest: key.clone(),
                objective: index,
                state: after,
                forced,
            });
        }
        Ok(())
    }

    /// Ends the objectives `rules::all_objectives_scope` picks, one notice per changed objective.
    pub(crate) fn end_all_objectives(
        &mut self,
        key: &QuestKey,
        end: ObjectiveEnd,
    ) -> Result<(), ObjectiveError> {
        let (_, state) = self
            .known(key)
            .ok_or_else(|| ObjectiveError::UnknownQuest(key.clone()))?;
        if rules::objective_change_needs_running() && !state.is_running() {
            return Err(ObjectiveError::NotRunning(key.clone()));
        }
        let change = |value| match end {
            ObjectiveEnd::Complete => ObjectiveChange::Completed(value),
            ObjectiveEnd::Fail => ObjectiveChange::Failed(value),
        };
        for index in rules::all_objectives_scope(&state.objectives) {
            self.set_objective(key, i32::from(index), change(true))?;
        }
        Ok(())
    }

    /// The objective index after the checks every write makes.
    fn check_objective_write(&self, key: &QuestKey, objective: i32) -> Result<u16, ObjectiveError> {
        let (quest, state) = self
            .known(key)
            .ok_or_else(|| ObjectiveError::UnknownQuest(key.clone()))?;
        let index = u16::try_from(objective)
            .ok()
            .filter(|index| quest.objectives.contains_key(index))
            .ok_or_else(|| ObjectiveError::UndefinedObjective {
                quest: key.clone(),
                objective,
            })?;
        if rules::objective_change_needs_running() && !state.is_running() {
            return Err(ObjectiveError::NotRunning(key.clone()));
        }
        Ok(index)
    }
}
