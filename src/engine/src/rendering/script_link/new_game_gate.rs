//! The gate between the start of the session and the new game: until the new game has begun and
//! the events of its begin are translated, what the engine raises for scripts is not served.

use super::ScriptLink;
use super::quest_scripts::{INIT_PATIENCE, WAITER_LINES_TARGET};
use crate::game_flow::NO_PROGRESS_TIMEOUT_SECONDS;
use crate::papyrus::{InstructionBudget, LOG_TARGET, ScriptVm};
use crate::sim::SimWorld;

/// The age of an unreleased hold from which its report is an error: the age at which the load
/// gate reports a load without progress. Chosen, not measured; below it a slow start only warns.
const ERROR_AFTER_SECONDS: f32 = NO_PROGRESS_TIMEOUT_SECONDS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Gate {
    /// The start-game quests have not started.
    NotBegun,
    /// The start-game quests started; the events of the begin are not all translated yet.
    Begun,
    /// The new game has begun: everything is served.
    Released,
}

impl Gate {
    /// Whether the gate went from not begun to begun: only a gate that has not begun does.
    fn begin(&mut self) -> bool {
        if *self != Self::NotBegun {
            return false;
        }
        *self = Self::Begun;
        true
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

fn warn_released_while_arriving(arriving: usize) {
    tracing::warn!(
        target: LOG_TARGET,
        "new game: {arriving} quest events were still arriving {INIT_PATIENCE} s after the begin; the scripts are released without waiting for them"
    );
}

impl ScriptLink {
    /// Whether the new game has begun and the events of its begin are translated, so everything
    /// the engine raises reaches the scripts; always with scripts off.
    pub(crate) fn is_released(&self) -> bool {
        self.gate == Gate::Released
    }

    /// Whether the scripts still hold what the engine raised: the reverse of
    /// [`Self::is_released`], named for what a load waits on.
    pub(crate) fn holds_what_the_engine_raised(&self) -> bool {
        !self.is_released()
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
    /// translated (see [`Self::release_when_translated`]). Whether the gate began now: not with
    /// scripts off, whose gate is released from the start.
    pub(crate) fn new_game_began(&mut self) -> bool {
        self.gate.begin()
    }

    /// Until the scripts are released the clock runs only for the stacks of the game start: those
    /// of the quests and aliases the attach pass waits for, and what they start by script means.
    pub(super) fn scope_the_clock(&self, vm: &mut ScriptVm) {
        let scope = (!self.is_released()).then(|| self.quest_pass.scripted());
        vm.set_clock_scope(scope);
    }

    /// Counts the game time since the new game began while the scripts are not released: the
    /// clock of the limit on the release (see [`Self::release_when_translated`]).
    pub(super) fn count_since_the_begin(&mut self, dt: f32) {
        if self.gate == Gate::Begun {
            self.begun_for += dt;
        }
    }

    /// Counts the game time the scripts are not released and reports at every multiple of
    /// `INIT_PATIENCE` what holds them: a black screen that does not end is named. The report is a
    /// warning while the start is slow and an error from `ERROR_AFTER_SECONDS` on; the waiting
    /// objects beyond the first few are listed at debug level, one line each.
    pub(super) fn watch_the_hold(&mut self, vm: &ScriptVm, dt: f32) {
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
        let timers = vm.timer_count();
        let report = format!(
            "new game: the scripts are not released after {:.0} s: {holder}; timers waiting: {timers}, events held: {}, work queued: {}",
            self.unreleased_for,
            self.held.len(),
            self.queue.len()
        );
        if self.unreleased_for >= ERROR_AFTER_SECONDS {
            tracing::error!(target: LOG_TARGET, "{report}");
        } else {
            tracing::warn!(target: LOG_TARGET, "{report}");
        }
        for entry in self.quest_pass.busy_entries(vm) {
            tracing::debug!(target: WAITER_LINES_TARGET, "new game: still waiting for the OnInit of {entry}");
        }
    }

    fn what_holds_the_release(&self, vm: &ScriptVm) -> String {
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
    /// reaches the same aliases however many frames the translation took. Events that keep
    /// arriving hold the release for `INIT_PATIENCE` after the begin, then the scripts are
    /// released with a warning that counts them.
    pub(super) fn release_when_translated(&mut self, sim: &SimWorld) {
        let arriving = self.quest_events.pending_count() + sim.queued_quest_script_event_count();
        if arriving > 0 && self.begun_for < INIT_PATIENCE {
            return;
        }
        if self.gate.release() {
            if arriving > 0 {
                warn_released_while_arriving(arriving);
            }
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

        assert!(gate.begin());
        assert_eq!(gate, Gate::Begun);
        assert!(!gate.begin());
        assert_eq!(gate, Gate::Begun);
        assert!(gate.release());
        assert!(!gate.begin());
        assert_eq!(gate, Gate::Released);
    }
}
