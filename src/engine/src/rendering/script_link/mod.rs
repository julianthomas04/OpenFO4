//! The seam between the engine and the Papyrus virtual machine: scripted references stream in
//! and out, the player activates them, and the effects scripts make come back as engine actions.
//! The machine is `Rc`-based, so this lives on the main thread only.
//!
//! Script state lives for the session. A reference's scripts are attached the first time its
//! cell is drawn and stay attached when the cell leaves: leaving posts `OnUnload` and
//! `OnCellDetach`, coming back posts `OnCellAttach` and `OnLoad` again without a second `OnInit`.

mod budget;
mod host;
mod panel;
mod state_hooks;

use std::sync::Arc;
use std::time::Duration;

use crate::papyrus::{
    Budget, HostForm, HostIdentity, LOG_TARGET, ScriptEffect, ScriptSource, ScriptVm, TimeBudget,
    Value, VmStats,
};
use crate::random::RandomSource;
use crate::rendering::world_streamer::{CellScripts, EnableOverlay, ScriptCellEvent};

pub(crate) use budget::update_budget;
use host::ScriptWorld;
pub(super) use panel::scripts_section;

/// What the engine does for an activation the scripts were told about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Activation {
    /// Destroyed or disabled: nothing happens and no script hears of it.
    Inert,
    /// The engine runs its default activation of the reference.
    Default,
    /// A script blocked activation: the engine does nothing of its own.
    Blocked,
}

/// What the engine does because of a script effect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EngineAction {
    /// A HUD line.
    Message(String),
    PlayAnimation {
        reference: String,
        clip: String,
    },
    /// Take the reference's rows out of the world.
    Hide(String),
    /// Draw the reference again.
    Show(String),
    /// Run the engine's default activation of the reference.
    DefaultActivation(String),
}

/// The machine, movable with `State` from the startup thread to the main thread.
struct OwnedVm(ScriptVm);

// SAFETY: `ScriptVm` is not `Send` only because of the `Rc`s inside it. Every one of them stays
// inside the machine: its API hands out owned strings and form values that come back into it,
// and its script source and random source are `Send` (see `ScriptLink::new`). A machine moved to
// another thread as a whole therefore leaves no `Rc` clone behind on the old one.
unsafe impl Send for OwnedVm {}

pub(crate) struct ScriptLink {
    /// `None` when the install has no script data: scripts stay off.
    vm: Option<OwnedVm>,
    world: ScriptWorld,
    budget: Duration,
}

impl ScriptLink {
    pub(crate) fn new(
        source: impl ScriptSource + Send + 'static,
        random: Box<dyn RandomSource + Send>,
        overlay: EnableOverlay,
        budget: Duration,
    ) -> Self {
        Self {
            vm: Some(OwnedVm(ScriptVm::new(source, random))),
            world: ScriptWorld::new(overlay),
            budget,
        }
    }

    /// Scripts off: references keep their default activation and nothing is attached.
    pub(crate) fn off(overlay: EnableOverlay) -> Self {
        Self {
            vm: None,
            world: ScriptWorld::new(overlay),
            budget: Duration::ZERO,
        }
    }

    pub(crate) fn stats(&self) -> Option<VmStats> {
        self.vm.as_ref().map(|vm| vm.0.stats())
    }

    pub(crate) fn budget(&self) -> Duration {
        self.budget
    }

    /// The overview the developer menu shows besides the machine's statistics.
    pub(crate) fn world_counts(&self) -> host::WorldCounts {
        self.world.counts()
    }

    /// Follows cells in and out of the world. Returns the references a script disabled whose
    /// cell came back drawn with them anyway (loaded before the change), to be hidden now.
    pub(crate) fn apply_cell_events(&mut self, events: Vec<ScriptCellEvent>) -> Vec<String> {
        let mut stale = Vec::new();
        for event in events {
            match event {
                ScriptCellEvent::Loaded(cell) => stale.extend(self.cell_loaded(&cell)),
                ScriptCellEvent::Unloaded(cell) => {
                    let keys: Vec<String> = cell.placements.iter().map(|p| p.key.clone()).collect();
                    self.unload(&keys);
                }
                ScriptCellEvent::Cleared => {
                    let keys = self.world.loaded_keys();
                    self.unload(&keys);
                }
            }
        }
        stale
    }

    /// ASSUMED: `OnCellAttach` comes before `OnLoad`, both after `OnInit` on first attach, and
    /// only for references that are enabled (their 3D is in the world).
    fn cell_loaded(&mut self, cell: &Arc<CellScripts>) -> Vec<String> {
        let stale = self.world.cell_loaded(cell);
        let Some(OwnedVm(vm)) = self.vm.as_mut() else {
            return stale;
        };
        let scripted: Vec<&str> = cell
            .placements
            .iter()
            .map(|placement| placement.key.as_str())
            .filter(|key| cell.scripts.contains_key(*key))
            .collect();
        for key in &scripted {
            if self.world.state(key).is_some_and(|state| state.attached) {
                continue;
            }
            let form = self.world.host_form(key);
            vm.register_form(&form);
            for script in &cell.scripts[*key] {
                match vm.attach(&form, &script.name, &script.properties) {
                    Ok(()) => tracing::info!(target: LOG_TARGET, "attach {} to {key}", script.name),
                    Err(error) => tracing::warn!(target: LOG_TARGET, "on {key}: {error}"),
                }
            }
            self.world.mark_attached(key);
        }
        for key in scripted {
            if self.world.is_enabled(key) {
                self.post("OnCellAttach", key, &[]);
                self.post("OnLoad", key, &[]);
            }
        }
        stale
    }

    /// ASSUMED: `OnUnload` comes before `OnCellDetach`.
    fn unload(&mut self, keys: &[String]) {
        for key in keys {
            let was_drawn = self
                .world
                .state(key)
                .is_some_and(|state| state.attached && state.loaded)
                && self.world.is_enabled(key);
            if was_drawn {
                self.post("OnUnload", key, &[]);
                self.post("OnCellDetach", key, &[]);
            }
        }
        self.world.unload(keys);
    }

    /// Whether the reference's cell is drawn.
    pub(crate) fn is_resident(&self, key: &str) -> bool {
        self.world.state(key).is_some_and(|state| state.loaded)
    }

    /// Whether the crosshair treats the reference as something to activate on behalf of its
    /// scripts, whatever the engine's own default for it.
    pub(crate) fn is_scripted_target(&self, key: &str) -> bool {
        self.world
            .state(key)
            .is_some_and(|state| state.attached && self.vm.is_some())
            && !self.is_inert(key)
    }

    /// Destroyed or disabled: never a target, activation does nothing.
    pub(crate) fn is_inert(&self, key: &str) -> bool {
        self.world.is_destroyed(key) || !self.world.is_enabled(key)
    }

    /// A script blocked activation and asked to hide the activation text.
    pub(crate) fn hides_activate_text(&self, key: &str) -> bool {
        self.world.blocked(key) == Some(true)
    }

    /// The player or a script activates `key`: tells the reference's scripts (`OnActivate` with
    /// the activator) unless it is inert, and says what the engine does itself.
    pub(crate) fn activate(&mut self, key: &str, activator: Option<&HostIdentity>) -> Activation {
        if self.is_inert(key) {
            tracing::info!(target: LOG_TARGET, "activate {key}: destroyed or disabled, nothing happens");
            return Activation::Inert;
        }
        self.post_activate(key, activator);
        if self.world.blocked(key).is_some() {
            tracing::info!(target: LOG_TARGET, "activate {key}: blocked by its scripts, no default action");
            Activation::Blocked
        } else {
            Activation::Default
        }
    }

    fn post_activate(&mut self, key: &str, activator: Option<&HostIdentity>) {
        let Some(OwnedVm(vm)) = self.vm.as_mut() else {
            return;
        };
        let argument = activator.map_or(Value::None, |activator| {
            vm.form_value(&self.world.host_form(&activator.key))
        });
        self.post("OnActivate", key, &[argument]);
    }

    /// Posts `event` to the scripts of an attached reference, with one log line.
    fn post(&mut self, event: &str, key: &str, args: &[Value]) {
        let Some(OwnedVm(vm)) = self.vm.as_mut() else {
            return;
        };
        if !self.world.state(key).is_some_and(|state| state.attached) {
            return;
        }
        tracing::debug!(target: LOG_TARGET, "event {event} -> {key}");
        vm.post_event(event, &identity(key), args);
    }

    /// Runs the scripts for `dt` seconds of game time within the frame's budget and turns their
    /// effects into engine actions.
    pub(crate) fn tick(&mut self, dt: f32) -> Vec<EngineAction> {
        let mut budget = TimeBudget::new(self.budget);
        self.tick_with_budget(dt, &mut budget)
    }

    pub(crate) fn tick_with_budget(
        &mut self,
        dt: f32,
        budget: &mut dyn Budget,
    ) -> Vec<EngineAction> {
        let Some(OwnedVm(vm)) = self.vm.as_mut() else {
            return Vec::new();
        };
        let effects = vm.run_with_budget(dt, budget, &self.world);
        self.apply(effects)
    }

    fn apply(&mut self, effects: Vec<ScriptEffect>) -> Vec<EngineAction> {
        let mut actions = Vec::new();
        for effect in effects {
            tracing::info!(target: LOG_TARGET, "effect {effect:?}");
            match effect {
                ScriptEffect::Notify(text) => actions.push(EngineAction::Message(text)),
                ScriptEffect::MessageBox(text) => {
                    tracing::info!(target: LOG_TARGET, "message box (shown as a HUD line): {text}");
                    actions.push(EngineAction::Message(text));
                }
                ScriptEffect::Trace { text, severity } => trace(&text, severity),
                ScriptEffect::PlayAnimation { target, name } => {
                    actions.push(EngineAction::PlayAnimation {
                        reference: target.key,
                        clip: name,
                    });
                }
                ScriptEffect::SetEnabled { target, enabled } => {
                    for (key, now_enabled) in self.world.set_enabled(&target.key, enabled) {
                        actions.push(if now_enabled {
                            EngineAction::Show(key)
                        } else {
                            EngineAction::Hide(key)
                        });
                    }
                }
                ScriptEffect::BlockActivation {
                    target,
                    blocked,
                    hide_text,
                } => self.world.set_blocked(&target.key, blocked, hide_text),
                ScriptEffect::SetDestroyed { target, destroyed } => {
                    self.world.set_destroyed(&target.key, destroyed);
                }
                ScriptEffect::Activate {
                    target,
                    activator,
                    default_processing_only,
                } => {
                    let outcome = if default_processing_only {
                        self.default_only(&target.key)
                    } else {
                        self.activate(&target.key, activator.as_ref())
                    };
                    if outcome == Activation::Default {
                        actions.push(EngineAction::DefaultActivation(target.key));
                    }
                }
            }
        }
        actions
    }

    /// `Activate` with `abDefaultProcessingOnly`: the default action without telling scripts.
    fn default_only(&self, key: &str) -> Activation {
        if self.is_inert(key) {
            Activation::Inert
        } else if self.world.blocked(key).is_some() {
            Activation::Blocked
        } else {
            Activation::Default
        }
    }
}

/// `Debug.Trace` into the log, its severity (0 info, 1 warning, 2 error) as the level.
fn trace(text: &str, severity: i32) {
    match severity {
        severity if severity >= 2 => tracing::error!(target: LOG_TARGET, "trace: {text}"),
        1 => tracing::warn!(target: LOG_TARGET, "trace: {text}"),
        _ => tracing::info!(target: LOG_TARGET, "trace: {text}"),
    }
}

fn identity(key: &str) -> HostIdentity {
    HostIdentity {
        host_id: None,
        key: key.to_owned(),
    }
}

/// The player reference.
pub(crate) const PLAYER_REF: &str = "000014:Fallout4.esm";

/// The player as the scripts see it.
pub(crate) fn player_form() -> HostForm {
    HostForm {
        identity: identity(PLAYER_REF),
        native_type: "Actor".to_owned(),
    }
}

#[cfg(test)]
mod tests;
