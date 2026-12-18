//! Where the frame meets the scripts: the per-frame tick, activation and the engine actions
//! script effects turn into.

use std::sync::Arc;

use super::{Activation, EngineAction, LOG_TARGET, player_form};
use crate::papyrus::{HostIdentity, ScriptVm};
use crate::rendering::State;
use crate::rendering::activation::Activation as DefaultAction;
use crate::rendering::animated_objects::PlayedClip;
use crate::rendering::trigger_volumes::PlayerCapsule;
use crate::rendering::weather::force::force_edit;
use crate::rendering::world_streamer::VisibilityError;
use crate::sim::{EntityId, SimCommand, refr_entity_id};
use crate::utils::warn_once;

/// Whether a pick-up goes ahead as far as scripts are concerned.
pub(in crate::rendering) enum PickupGate {
    /// The item is in no cell the script link follows (scripts off, or a dropped item).
    Unknown,
    /// The pick-up goes ahead; the key of the item, whose scripts (if it has any) heard the
    /// activation and hear the pick-up next.
    Allowed(String),
    /// Its scripts blocked the activation, or it is destroyed or disabled.
    Refused,
}

impl State {
    /// Builds the script machine on the calling thread, once; `None` with scripts off or when it
    /// was built already. The machine is not `Send`, so the platform app builds it on the thread
    /// that runs the frames and passes it to every `update`.
    pub(crate) fn start_script_machine(&mut self) -> Option<ScriptVm> {
        self.scripts.take_setup().map(super::ScriptSetup::start)
    }

    /// Follows scripted references in and out of the world, tells them the trigger volumes the
    /// player crossed in the last simulation step, runs the scripts for `world_dt`
    /// within the frame's budget and carries out what they asked for. Script errors are logged
    /// by the machine and never end the frame. `vm` is `None` with scripts off.
    pub(in crate::rendering) fn tick_scripts(&mut self, vm: Option<&mut ScriptVm>, world_dt: f32) {
        let started = std::time::Instant::now();
        let stale = self
            .scripts
            .apply_cell_events(self.streamer.take_script_events());
        for key in stale {
            self.hide_reference(&key);
        }
        if let Some(player) = self.sim.player_capsule() {
            self.scripts.detect_triggers(&PlayerCapsule::new(&player));
        }
        for settled in self.animated_objects.take_settled() {
            self.scripts
                .door_settled(&settled.key, settled.state, settled.cause);
        }
        for marker in self.animated_objects.take_markers() {
            self.scripts.animation_event(&marker.key, marker.name);
        }
        let actions = self.scripts.tick(vm, world_dt, started, &mut self.sim);
        for action in actions {
            self.apply_engine_action(action);
        }
        self.screen_fade.advance(world_dt);
    }

    /// The player activates `key` (E on the aimed reference, or the dev hook).
    pub(in crate::rendering) fn player_activates(&mut self, key: &str) {
        self.activate_reference(key, Some(&player_form().identity));
    }

    /// The player is about to take the placed item `entity`: its scripts hear `OnActivate`
    /// first, and a block or a destroyed or disabled item leaves it where it is.
    pub(in crate::rendering) fn scripts_before_pickup(&mut self, entity: EntityId) -> PickupGate {
        let Some(key) = self.scripts.key_of(entity).map(str::to_owned) else {
            return PickupGate::Unknown;
        };
        match self.scripts.activate(&key, Some(&player_form().identity)) {
            Activation::Default => PickupGate::Allowed(key),
            Activation::Blocked | Activation::Inert => PickupGate::Refused,
        }
    }

    /// The player took the item `key`: its scripts hear that it changed container.
    pub(in crate::rendering) fn scripts_after_pickup(&mut self, key: &str) {
        self.scripts.taken(key, &player_form().identity);
    }

    /// The scripts of `key` hear of the activation and, unless they blocked it or the reference
    /// is destroyed or disabled, the engine runs its default activation.
    fn activate_reference(&mut self, key: &str, activator: Option<&HostIdentity>) {
        if self.scripts.activate(key, activator) == Activation::Default {
            self.default_activation(key, activator.map(|activator| activator.key.as_str()));
        }
    }

    /// The engine's own activation: a load door teleports, an animated object toggles its clip,
    /// a container is taken from through its own action; anything else has none.
    pub(in crate::rendering) fn default_activation(&mut self, key: &str, activator: Option<&str>) {
        match self.activation_of(key) {
            Some(DefaultAction::Teleport) => {
                if let Err(refusal) = self.queue_teleport(key) {
                    tracing::debug!("activation of {key} refused: {refusal}");
                }
            }
            Some(DefaultAction::Animate(entity)) => {
                match self
                    .animated_objects
                    .toggle(entity, activator.map(str::to_owned))
                {
                    Ok(()) => self.scripts.animation_replaced(key),
                    Err(error) => tracing::warn!("activation: {error}"),
                }
            }
            Some(DefaultAction::Container(_)) | None => {}
        }
    }

    fn apply_engine_action(&mut self, action: EngineAction) {
        match action {
            EngineAction::Message(text) => self.hud.show_message(Arc::from(text)),
            EngineAction::PlayAnimation { reference, clip } => {
                self.play_clip(&reference, &clip);
            }
            EngineAction::PlayAnimationAndWait {
                reference,
                clip,
                event,
                token,
            } => {
                let outcome = self
                    .play_clip(&reference, &clip)
                    .ok_or_else(|| "the clip cannot be played".to_owned())
                    .and_then(|played| {
                        if played.has_marker(&event) {
                            Ok(played.length)
                        } else {
                            Err(format!(
                                "the clip {:?} has no marker {event:?}",
                                played.name
                            ))
                        }
                    });
                self.scripts.animation_wait_started(token, outcome);
            }
            EngineAction::Hide(key) => self.hide_reference(&key),
            EngineAction::Show(key) => self.show_reference(&key),
            EngineAction::DefaultActivation { key, activator } => {
                self.default_activation(&key, activator.as_deref());
            }
            EngineAction::SetDisabledControls(disabled) => self.disabled_controls = disabled,
            EngineAction::FadeScreen(request) => self.screen_fade.request(request),
            EngineAction::ForceWeather { weather, hold } => self.force_weather(&weather, hold),
        }
    }

    /// A script forced the sky weather to `weather`. The cycle has no hold, so `hold` is a known
    /// difference: the weather is forced and the next roll may change it.
    fn force_weather(&mut self, weather: &str, hold: bool) {
        if hold {
            warn_once("force-weather-hold", || {
                "Weather.ForceActive(abOverride = true) forces the weather but does not hold it: the weather cycle has no hold, so the next roll may change it".to_owned()
            });
        }
        match force_edit(self.weather.library(), weather) {
            Ok(edit) => {
                tracing::info!(target: LOG_TARGET, "ForceActive: {weather} is the weather now");
                self.sim.apply(SimCommand::SetWeather(edit));
            }
            Err(error) => tracing::warn!(target: LOG_TARGET, "ForceActive on {weather}: {error}"),
        }
    }

    /// A script plays the clip `clip` on `reference`; what started, when something did.
    fn play_clip(&mut self, reference: &str, clip: &str) -> Option<PlayedClip> {
        match self
            .animated_objects
            .play_named(refr_entity_id(reference), clip)
        {
            Ok(played) => {
                tracing::info!(
                    target: LOG_TARGET,
                    "PlayAnimation({clip:?}) on {reference}: started {:?} ({:.3} s), its last pose holds",
                    played.name,
                    played.length
                );
                Some(played)
            }
            Err(error) => {
                tracing::warn!(
                    target: LOG_TARGET,
                    "PlayAnimation({clip:?}) on {reference} plays nothing: {error}"
                );
                None
            }
        }
    }

    /// A script disabled `key`: its rows, bodies and colliders leave the drawn world.
    fn hide_reference(&mut self, key: &str) {
        let outcome = self.streamer.hide_placed_ref(key);
        self.apply_visibility("disable", key, outcome);
    }

    /// A script enabled `key`: what hiding it took comes back without reloading its cell.
    fn show_reference(&mut self, key: &str) {
        let outcome = self.streamer.show_placed_ref(key);
        self.apply_visibility("enable", key, outcome);
    }

    fn apply_visibility(
        &mut self,
        change: &str,
        key: &str,
        outcome: Result<Option<SimCommand>, VisibilityError>,
    ) {
        match outcome {
            Ok(command) => {
                tracing::info!(target: LOG_TARGET, "{change} {key}: done in the drawn world");
                if let Some(command) = command {
                    self.sim.apply(command);
                }
            }
            Err(error @ VisibilityError::NotDrawn(_)) => {
                tracing::info!(target: LOG_TARGET, "{change} {key}: {error}");
                self.scripts.engine_cannot_draw(key);
            }
        }
    }
}
