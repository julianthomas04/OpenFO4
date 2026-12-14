//! The live quest state as the condition evaluator reads it.

use super::QuestSystem;
use super::keys::{QuestKey, RefKey};
use super::script_vars::ScriptContext;
use super::state::QuestState;
use crate::conditions::ConditionContext;
use crate::sim::globals::GlobalStore;
use crate::sim::world_clock::WorldClock;

/// Quest state, globals and the clock, plus the caller's script variables. What it does not
/// know (where the player is, actors as subjects) stays unsupported.
pub(crate) struct QuestConditionView<'a> {
    pub(crate) quests: &'a QuestSystem,
    pub(crate) globals: &'a GlobalStore,
    pub(crate) clock: &'a WorldClock,
    pub(crate) scripts: &'a ScriptContext<'a>,
}

impl QuestConditionView<'_> {
    fn state(&self, quest: &str) -> Option<&QuestState> {
        self.quests.states.get(&QuestKey::new(quest))
    }
}

impl ConditionContext for QuestConditionView<'_> {
    fn game_hour(&self) -> f32 {
        self.clock.hour()
    }

    fn global(&self, key: &str) -> Option<f32> {
        let form_key = self.globals.lookup_key(key)?;
        self.globals.value(form_key, self.clock).ok()
    }

    fn quest_running(&self, quest: &str) -> bool {
        self.state(quest).is_some_and(QuestState::is_running)
    }

    fn quest_stage(&self, quest: &str) -> i32 {
        self.state(quest)
            .map_or(0, |state| i32::from(state.current_stage))
    }

    fn stage_done(&self, quest: &str, stage: i32) -> bool {
        let (Some(state), Ok(stage)) = (self.state(quest), u16::try_from(stage)) else {
            return false;
        };
        state.stages_done.contains(&stage)
    }

    fn vm_quest_variable(&self, quest: &str, variable: &str) -> Option<f32> {
        self.scripts
            .variables
            .quest_variable(&QuestKey::new(quest), variable)
    }

    fn vm_script_variable(&self, reference: &str, script: &str, variable: &str) -> Option<f32> {
        self.scripts
            .variables
            .reference_variable(&RefKey::new(reference), script, variable)
    }

    /// Answered as `FreshWorldContext` answers it, the footstep sounds' reading.
    fn is_first_person(&self) -> bool {
        true
    }

    /// Answered as `FreshWorldContext` answers it: the engine grants no perks yet.
    fn has_silent_running_perk(&self) -> bool {
        false
    }

    fn is_in_interior(&self) -> Option<bool> {
        None
    }

    fn quest_completed(&self, quest: &str) -> Option<bool> {
        Some(self.state(quest).is_some_and(|state| state.completed))
    }
}
