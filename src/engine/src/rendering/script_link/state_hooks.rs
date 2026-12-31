//! Where the frame meets the scripts: the per-frame tick, activation and the engine actions
//! script effects turn into.

use std::sync::Arc;

use super::activation_order::{ActivationHost, activate_then_default, run_deferred_default};
use super::animation_play::{self, AwaitedEvent};
use super::furniture_exit;
use super::{Activation, EngineAction, LOG_TARGET, SoundSeam, player_form};
use crate::papyrus::{HostIdentity, ScriptVm};
use crate::rendering::State;
use crate::rendering::activation::{self, Activation as DefaultAction, FurnitureUse};
use crate::rendering::camera::CameraController;
use crate::rendering::furniture_seat::{self, FurnitureSeat, FurnitureWorld, SeatRefusal};
use crate::rendering::trigger_volumes::PlayerCapsule;
use crate::rendering::weather::force::apply_force;
use crate::rendering::world_streamer::VisibilityError;
use crate::sim::{EntityId, PlayerFurniture, SimCommand};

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
        let lost = self.animated_objects.take_lost();
        let markers = self.animated_objects.take_markers();
        self.scripts.follow_frame(&mut self.sim, lost, markers);
        let streamer = &self.streamer;
        let placed_positions = &self.placed_positions;
        let position = |key: &str| {
            streamer
                .placed_ref_position(key)
                .map(crate::bethesda_space::position_from_engine)
                .or_else(|| placed_positions.position_of(key))
        };
        let player = player_form();
        let mut sounds = SoundSeam::new(
            self.audio.as_mut(),
            self.sound_timing.as_mut(),
            &position,
            &player.identity.key,
            crate::bethesda_space::position_from_engine(self.camera.eye),
        );
        let actions = self
            .scripts
            .tick(vm, world_dt, started, &mut self.sim, &mut sounds);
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
        activate_then_default(self, key, activator);
    }

    /// The engine's own activation: a load door teleports, the player sits in or asks to leave
    /// furniture whose seating is built, an animated object toggles its clip, a container is taken from through
    /// its own action; anything else has none.
    pub(in crate::rendering) fn default_activation(&mut self, key: &str, activator: Option<&str>) {
        let action = self.activation_of(key, FurnitureUse::of_activator(activator));
        self.run_default_activation(action, key, activator);
    }

    fn run_default_activation(
        &mut self,
        action: Option<DefaultAction>,
        key: &str,
        activator: Option<&str>,
    ) {
        match action {
            Some(DefaultAction::Teleport) => {
                if let Err(refusal) = self.queue_teleport(key) {
                    tracing::debug!("activation of {key} refused: {refusal}");
                }
            }
            Some(DefaultAction::Animate(entity)) => {
                let cause = activator.map(str::to_owned);
                activation::toggle(
                    &mut self.animated_objects,
                    &mut self.scripts,
                    key,
                    entity,
                    cause,
                );
            }
            Some(DefaultAction::Furniture) => furniture_seat::player_activates_furniture(
                &mut ActivatedFurniture {
                    state: self,
                    activator,
                },
                key,
            ),
            Some(DefaultAction::Container(_)) => {}
            None => self.log_press_without_default_action(key, activator),
        }
    }

    fn log_press_without_default_action(&self, key: &str, activator: Option<&str>) {
        furniture_seat::log_press_without_default_action(
            key,
            self.furniture_catalog.as_ref(),
            self.scripts.base_of(key),
            activator,
        );
    }

    fn apply_engine_action(&mut self, action: EngineAction) {
        match action {
            EngineAction::Message(text) => self.hud.show_message(Arc::from(text)),
            EngineAction::PlayAnimation { reference, clip } => {
                animation_play::play_for_script(
                    &mut self.animated_objects,
                    &mut self.scripts,
                    &reference,
                    &clip,
                    None,
                );
            }
            EngineAction::PlayAnimationAndWait {
                reference,
                clip,
                event,
                token,
            } => {
                animation_play::play_for_script(
                    &mut self.animated_objects,
                    &mut self.scripts,
                    &reference,
                    &clip,
                    Some(AwaitedEvent {
                        token,
                        event: &event,
                    }),
                );
            }
            EngineAction::Hide(key) => self.hide_reference(&key),
            EngineAction::Show(key) => self.show_reference(&key),
            EngineAction::DefaultActivation { key, activator } => {
                run_deferred_default(self, &key, activator.as_deref());
            }
            EngineAction::SetDisabledControls(disabled) => self.disabled_controls = disabled,
            EngineAction::FadeScreen(request) => self.screen_fade.request(request),
            EngineAction::ForceWeather { weather, hold } => self.force_weather(&weather, hold),
            EngineAction::SetOpen { reference, open } => {
                self.apply_script_door_target(&reference, open);
            }
            EngineAction::MoveReference(request) => self.apply_script_move(&request),
        }
    }

    /// A script forced the sky weather to `weather`.
    fn force_weather(&mut self, weather: &str, hold: bool) {
        apply_force(self.weather.library(), &mut self.sim, weather, hold);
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

impl ActivationHost for State {
    fn script_verdict(&mut self, key: &str, activator: Option<&HostIdentity>) -> Activation {
        self.scripts.activate(key, activator)
    }

    fn default_action(&mut self, key: &str, activator: Option<&str>) {
        self.default_activation(key, activator);
    }
}

/// The frame state as a player activation of built furniture by `activator` reaches it.
struct ActivatedFurniture<'a> {
    state: &'a mut State,
    activator: Option<&'a str>,
}

impl FurnitureWorld for ActivatedFurniture<'_> {
    fn occupant(&self) -> Option<PlayerFurniture> {
        self.state.sim.player_furniture()
    }

    fn camera(&mut self) -> &mut CameraController {
        &mut self.state.camera_controller
    }

    fn seat_of(&mut self, reference: &str) -> Result<FurnitureSeat, SeatRefusal> {
        let seat = furniture_seat::seat_from(
            reference,
            self.state.furniture_catalog.as_ref(),
            self.state.scripts.base_of(reference),
            || self.state.streamer.script_placement_pose(reference),
        )?;
        self.state.sim.furniture_entry(&seat.keywords)?;
        Ok(seat)
    }

    fn sit(&mut self, seat: &FurnitureSeat) {
        self.state.teleport_player(seat.engine_position());
        self.state.sim.apply(SimCommand::SitInFurniture {
            reference: seat.reference.clone(),
        });
        self.state.sim.begin_furniture_animation(&seat.keywords);
    }

    fn start_player_exit(&mut self, event: &'static str) {
        self.state.sim.send_furniture_event(event);
        self.state.sim.apply(SimCommand::BeginFurnitureExit);
    }

    fn release_stalled_exit(&mut self) {
        self.state.sim.release_stalled_furniture_exit();
    }

    fn request_furniture_exit(&mut self, reference: &str, event: &'static str) {
        furniture_exit::exit_occupied_furniture(
            &mut self.state.animated_objects,
            &mut self.state.scripts,
            reference,
            event,
            self.activator,
        );
    }

    fn activate_as_before(&mut self, reference: &str) {
        let action = self.state.activation_of(reference, FurnitureUse::AsBefore);
        self.state
            .run_default_activation(action, reference, self.activator);
    }
}
