//! The gate between the start of the session and the new game: until the new game has begun and
//! the events of its begin are translated, what the engine raises for scripts is not served.

use super::ScriptLink;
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
    #[error("the new game began before the quests' scripts were attached and initialised")]
    BeganBeforeReady,
    #[error("the scripts were released before the new game began")]
    ReleasedBeforeBegin,
    #[error("the scripts were released a second time")]
    ReleasedTwice,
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

    fn release(&mut self) -> Result<(), GateError> {
        match self {
            Self::Begun => {
                *self = Self::Released;
                Ok(())
            }
            Self::NotBegun => Err(GateError::ReleasedBeforeBegin),
            Self::Released => Err(GateError::ReleasedTwice),
        }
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
        if !self.quests_ready() {
            return Err(GateError::BeganBeforeReady);
        }
        self.gate.begin()
    }

    /// Until the scripts are released the clock runs only for the stacks of the game start: those
    /// of the quests and aliases the attach pass waits for, and what they start by script means.
    pub(super) fn scope_the_clock(&self, vm: &mut ScriptVm) {
        let scope = (!self.is_released()).then(|| self.quest_pass.scripted());
        vm.set_clock_scope(scope);
    }

    /// Releases the scripts once the new game has begun and every quest event of the begin is
    /// translated: the aliases the begin filled hold their references by then, so a held event
    /// reaches the same aliases however many frames the translation took.
    pub(super) fn release_when_translated(&mut self, sim: &SimWorld) {
        if self.gate != Gate::Begun
            || self.quest_events.has_pending()
            || sim.has_queued_quest_script_events()
        {
            return;
        }
        match self.gate.release() {
            Ok(()) => {
                tracing::info!(
                    target: LOG_TARGET,
                    "new game: the scripts are released; {} held events follow the begin's own",
                    self.held.len()
                );
                self.queue.extend(self.held.drain(..));
            }
            Err(error) => tracing::error!(target: LOG_TARGET, "new game: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gate_reports_its_impossible_transitions() {
        let mut gate = Gate::NotBegun;
        assert_eq!(gate.release(), Err(GateError::ReleasedBeforeBegin));
        assert_eq!(gate, Gate::NotBegun);

        assert_eq!(gate.begin(), Ok(()));
        assert_eq!(gate.begin(), Err(GateError::BeganTwice));
        assert_eq!(gate, Gate::Begun);

        assert_eq!(gate.release(), Ok(()));
        assert_eq!(gate.release(), Err(GateError::ReleasedTwice));
        assert_eq!(gate.begin(), Err(GateError::BeganTwice));
        assert_eq!(gate, Gate::Released);
    }
}
