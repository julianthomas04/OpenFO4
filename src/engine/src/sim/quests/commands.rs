//! Quest changes as sim commands, for callers that need no result (debug switches, the Pip-Boy).
//! They run without script variables.

use super::keys::QuestKey;
use super::script_vars::ScriptContext;
use crate::sim::SimWorld;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuestCommand {
    Start(QuestKey),
    Stop(QuestKey),
    Reset(QuestKey),
    SetStage {
        quest: QuestKey,
        stage: i32,
    },
    SetObjectiveDisplayed {
        quest: QuestKey,
        objective: i32,
        displayed: bool,
    },
    SetObjectiveCompleted {
        quest: QuestKey,
        objective: i32,
        completed: bool,
    },
    SetObjectiveFailed {
        quest: QuestKey,
        objective: i32,
        failed: bool,
    },
    SetActive {
        quest: QuestKey,
        active: bool,
    },
    CompleteQuest(QuestKey),
    FailQuest(QuestKey),
}

impl SimWorld {
    /// Runs the command through the same method a script would call; a refusal is logged.
    pub(crate) fn apply_quest(&mut self, command: &QuestCommand) {
        if let Err(error) = self.try_apply_quest(command) {
            tracing::warn!("sim: quest command {command:?} refused: {error}");
        }
    }

    /// Runs the command like [`Self::apply_quest`] and returns the refusal instead of logging it.
    pub(crate) fn try_apply_quest(&mut self, command: &QuestCommand) -> Result<(), String> {
        let scripts = ScriptContext::without_scripts();
        match command {
            QuestCommand::Start(quest) => self
                .quest_start(quest, &scripts)
                .map(|_| ())
                .map_err(error_text),
            QuestCommand::Stop(quest) => self.quest_stop(quest, &scripts).map_err(error_text),
            QuestCommand::Reset(quest) => match self.quest_reset(quest, &scripts) {
                Ok(super::ResetOutcome::RestartFailed(error)) => {
                    Err(format!("reset, but the restart failed: {error}"))
                }
                Ok(_) => Ok(()),
                Err(error) => Err(error.to_string()),
            },
            QuestCommand::SetStage { quest, stage } => self
                .quest_set_current_stage_id(quest, *stage, &scripts)
                .map_err(error_text),
            QuestCommand::SetObjectiveDisplayed {
                quest,
                objective,
                displayed,
            } => self
                .quest_set_objective_displayed(quest, *objective, *displayed, false)
                .map_err(error_text),
            QuestCommand::SetObjectiveCompleted {
                quest,
                objective,
                completed,
            } => self
                .quest_set_objective_completed(quest, *objective, *completed)
                .map_err(error_text),
            QuestCommand::SetObjectiveFailed {
                quest,
                objective,
                failed,
            } => self
                .quest_set_objective_failed(quest, *objective, *failed)
                .map_err(error_text),
            QuestCommand::SetActive { quest, active } => {
                self.quest_set_active(quest, *active).map_err(error_text)
            }
            QuestCommand::CompleteQuest(quest) => self
                .quest_complete_quest(quest, &scripts)
                .map_err(error_text),
            QuestCommand::FailQuest(quest) => {
                self.quest_fail_quest(quest, &scripts).map_err(error_text)
            }
        }
    }
}

fn error_text(error: impl std::fmt::Display) -> String {
    error.to_string()
}
