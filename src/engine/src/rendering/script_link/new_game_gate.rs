//! The gate between the start of the session and the new game: until the new game has begun and
//! the events of its begin are translated, what the engine raises for scripts is not served.

use super::ScriptLink;
use super::quest_scripts::INIT_PATIENCE;
use crate::papyrus::{InstructionBudget, LOG_TARGET, ScriptVm};
use crate::sim::SimWorld;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Gate {
    /// The start-game quests have not started.
    NotBegun,
    /// The start-game quests started; the events of the begin are not all translated yet.
    Begun,
    /// The new game has begun: everything is served.
    Released,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum GateError {
    #[error("the new game began a second time")]
    BeganTwice,
}

impl Gate {
    fn begin(&mut self) -> Result<(), GateError> {
        match self {
            Self::NotBegun => {
                *self = Self::Begun;
                Ok(())
            }
            Self::Begun | Self::Released => Err(GateError::BeganTwice),
        }
    }

    /// Whether the gate went from begun to released: only a begun gate does.
    fn release(&mut self) -> bool {
        if *self != Self::Begun {
            return false;
        }
        *self = Self::Released;
        true
    }
}

impl ScriptLink {
    /// Whether the new game has begun and the events of its begin are translated, so everything
    /// the engine raises reaches the scripts; always with scripts off.
    pub(crate) fn is_released(&self) -> bool {
        self.gate == Gate::Released
    }

    /// Translates the quest events recorded so far, before the new game's own: they were caused
    /// by the stacks of the game start, which alone operate the quest system before the begin.
    pub(crate) fn before_new_game(&mut self, sim: &mut SimWorld) {
        if !self.enabled {
            return;
        }
        let work = self
            .quest_events
            .drain(sim, &mut InstructionBudget::new(0), usize::MAX);
        self.queue.extend(work);
    }

    /// The start-game quests started: the scripts are released once the events of the begin are
    /// translated (see [`Self::release_when_translated`]).
    pub(crate) fn new_game_began(&mut self) -> Result<(), GateError> {
        if !self.enabled {
            return Ok(());
        }
        self.gate.begin()
    }

    /// Until the scripts are released the clock runs only for the stacks of the game start: those
    /// of the quests and aliases the attach pass waits for, and what they start by script means.
    pub(super) fn scope_the_clock(&self, vm: &mut ScriptVm) {
        let scope = (!self.is_released()).then(|| self.quest_pass.scripted());
        vm.set_clock_scope(scope);
    }

    /// Counts the game time the scripts are not released and logs an error at every multiple of
    /// `INIT_PATIENCE` that names what holds them: a black screen that does not end is named.
    pub(super) fn watch_the_hold(&mut self, vm: Option<&ScriptVm>, dt: f32) {
        if self.is_released() {
            return;
        }
        let periods = |seconds: f32| (seconds / INIT_PATIENCE).floor();
        let before = periods(self.unreleased_for);
        self.unreleased_for += dt;
        if periods(self.unreleased_for) <= before {
            return;
        }
        let holder = self.what_holds_the_release(vm);
        let timers = vm.map_or(0, ScriptVm::timer_count);
        tracing::error!(
            target: LOG_TARGET,
            "new game: the scripts are not released after {:.0} s: {holder}; timers waiting: {timers}, events held: {}, work queued: {}",
            self.unreleased_for,
            self.held.len(),
            self.queue.len()
        );
    }

    fn what_holds_the_release(&self, vm: Option<&ScriptVm>) -> String {
        let Some(vm) = vm else {
            return "there is no script machine".to_owned();
        };
        if self
            .quest_scripts_read
            .as_ref()
            .is_some_and(|read| read.get().is_none())
        {
            return "the quest scripts are not read yet".to_owned();
        }
        match self.gate {
            Gate::NotBegun if self.quests_ready() => {
                format!(
                    "{}, the new game has not begun",
                    self.quest_pass.describe(vm)
                )
            }
            Gate::NotBegun => self.quest_pass.describe(vm),
            Gate::Begun => "the new game began, its quest events are not all translated".to_owned(),
            Gate::Released => "nothing".to_owned(),
        }
    }

    /// Releases the scripts once the new game has begun and every quest event of the begin is
    /// translated: the aliases the begin filled hold their references by then, so a held event
    /// reaches the same aliases however many frames the translation took.
    pub(super) fn release_when_translated(&mut self, sim: &SimWorld) {
        if self.quest_events.has_pending() || sim.has_queued_quest_script_events() {
            return;
        }
        if self.gate.release() {
            tracing::info!(
                target: LOG_TARGET,
                "new game: the scripts are released; {} held events follow the begin's own",
                self.held.len()
            );
            self.queue.extend(self.held.drain(..));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gate_that_has_not_begun_is_not_released() {
        let mut gate = Gate::NotBegun;

        assert!(!gate.release());
        assert_eq!(gate, Gate::NotBegun);
    }

    #[test]
    fn a_begun_gate_is_released_once() {
        let mut gate = Gate::Begun;

        assert!(gate.release());
        assert_eq!(gate, Gate::Released);
        assert!(!gate.release());
        assert_eq!(gate, Gate::Released);
    }

    #[test]
    fn a_gate_begins_once() {
        let mut gate = Gate::NotBegun;

        assert_eq!(gate.begin(), Ok(()));
        assert_eq!(gate, Gate::Begun);
        assert_eq!(gate.begin(), Err(GateError::BeganTwice));
        assert_eq!(gate, Gate::Begun);
        assert!(gate.release());
        assert_eq!(gate.begin(), Err(GateError::BeganTwice));
        assert_eq!(gate, Gate::Released);
    }
}
