//! The player's own animation, stepped once per drawn frame: signals and commands derived from the
//! player controller, the Pip-Boy and the inventory feed an [`ActorAnimator`]; the pose and the
//! animation events go out to rendering and audio. Only the original's look damper (its rise over
//! the same number of frames at 30 and 40 fps) and the logged first-person graph variables were
//! measured; that its other graphs step once per drawn frame as well is assumed.

use std::collections::HashMap;
use std::f32::consts::{PI, TAU};

use glam::{Vec2, Vec3};

use super::furniture_motion::world_displacement;
use super::furniture_state::FurniturePhase as SeatPhase;
use super::inventory::ItemId;
use super::pipboy::{PipBoyModel, PipBoyPresence};
use super::player::PlayerState;
use super::ready_weapon::{ReadyEdge, ReadyKey};
use super::{FIXED_DT, GraphEvent, MouseLookSettings, SimWorld, capped_frame_seconds};
use crate::anim::actor::furniture_entry::{EntryRefusal, FurnitureEntry};
use crate::anim::actor::{
    ActorAnimator, ActorCommand, ActorEvent, AnimatorError, FootMark, FurniturePhase,
    LocomotionSignals,
};
use crate::anim::behavior::AnnotationFilter;
use crate::anim::skeleton::Trs;
use crate::assets::db::weapon_sounds::WeaponEquipSounds;
use crate::footsteps::{FootTag, FootstepEvent, Gait, SurfaceMaterial};
use crate::utils::{error_once, warn_once};

/// How long a raise may take before the Pip-Boy counts as up without the graph's word, so a graph
/// that never reports the raise cannot keep the world from pausing.
const RAISE_TIMEOUT_SECONDS: f32 = 5.0;

fn foot_tag(mark: FootMark) -> FootTag {
    match mark {
        FootMark::Left => FootTag::FootLeft,
        FootMark::Right => FootTag::FootRight,
        FootMark::SprintLeft => FootTag::FootSprintLeft,
        FootMark::SprintRight => FootTag::FootSprintRight,
        FootMark::JumpUp => FootTag::JumpUp,
        FootMark::JumpDown => FootTag::JumpDown,
    }
}

/// The gait a footstep sounds like. The gaits' footsteps carry their own marks: sprint footsteps
/// the sprint marks, run and sneak footsteps the plain foot marks, so a mark's gait does not
/// depend on the stance at that moment (a blend out of the sprint still crosses sprint marks).
/// Only the jump marks, which every gait carries, follow the stance.
fn gait_of(tag: FootTag, sneaking: bool, sprinting: bool) -> Gait {
    let stance = if sneaking {
        Gait::Sneak
    } else if sprinting {
        Gait::Sprint
    } else {
        Gait::Run
    };
    match tag {
        FootTag::FootSprintLeft | FootTag::FootSprintRight => Gait::Sprint,
        FootTag::FootLeft | FootTag::FootRight if stance == Gait::Sprint => Gait::Run,
        FootTag::FootLeft | FootTag::FootRight | FootTag::JumpUp | FootTag::JumpDown => stance,
    }
}

/// The equipped weapon as the animation tells weapons apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EquippedWeapon<'a> {
    id: ItemId,
    form_key: Option<&'a str>,
}

/// What the animation reads of the player for one step.
#[derive(Clone, Copy, Debug)]
struct PlayerObservation<'a> {
    /// Horizontal engine-space velocity (x, z).
    velocity: Vec2,
    yaw: f32,
    grounded: bool,
    sneaking: bool,
    sprinting: bool,
    launched: bool,
    pipboy_open: bool,
    equipped_weapon: Option<EquippedWeapon<'a>>,
}

/// What the previous step saw, to turn changes into commands and rates.
#[derive(Clone, Debug, Default)]
struct Seen {
    equipped_weapon: Option<ItemId>,
    /// The form key of `equipped_weapon`, to name it in the log once it is unequipped.
    equipped_form_key: Option<String>,
    pipboy_open: bool,
}

/// How far and how fast the view turned, measured once per drawn frame, the cadence the view
/// changes and the animation steps at.
#[derive(Clone, Copy, Debug, Default)]
struct LookMotion {
    /// Yaw and pitch at the last measured frame.
    previous: Option<Vec2>,
    /// Yaw and pitch change over the last measured frame, radians.
    turn: Vec2,
    /// `turn` per second of that frame.
    rate: Vec2,
}

impl LookMotion {
    /// Takes the view (`look`: yaw and pitch) at the end of a drawn frame that took `frame_dt`
    /// seconds. A frame without time keeps the last measure and leaves its turn to the next frame.
    fn observe(&mut self, look: Vec2, frame_dt: f32) {
        let Some(previous) = self.previous else {
            self.previous = Some(look);
            return;
        };
        if frame_dt.is_finite() && frame_dt > 0.0 {
            self.turn = Vec2::new(wrap_angle(look.x - previous.x), look.y - previous.y);
            self.rate = self.turn / frame_dt;
            self.previous = Some(look);
        }
    }
}

/// The player's animator and what it needs from the sim between steps.
pub struct PlayerAnimation {
    animator: Box<ActorAnimator>,
    weapon_keywords: HashMap<String, Vec<String>>,
    seen: Seen,
    look_motion: LookMotion,
    mouse_look: MouseLookSettings,
    /// Commands for the next step.
    commands: Vec<ActorCommand>,
    events: Vec<ActorEvent>,
    /// The raw names (graph events and clip annotations) the successful steps raised, for scripts.
    raised_names: Vec<String>,
    /// The annotation texts the last step raised, until [`Self::take_step_annotations`].
    step_annotations: Vec<String>,
    /// Follows the Pip-Boy commands this animation was given and the arm's reports.
    presence: PipBoyPresence,
    /// Seconds the current raise has taken.
    raising_for: f32,
    ready_key: ReadyKey,
    equip_sounds: HashMap<String, WeaponEquipSounds>,
    /// The weapon (by form key) whose draw started and whose holster has not, for its holster sound.
    in_hand: Option<String>,
    /// The weapon (by form key) whose holster started and whose model has not left the hand yet.
    holstering: Option<String>,
    /// Editor ids of weapons by form key, to name them in the log.
    weapon_editor_ids: HashMap<String, String>,
    /// Presses and releases of the Ready/Reload key since the last step.
    ready_edges: Vec<ReadyEdge>,
}

impl PlayerAnimation {
    /// `mouse_look` turns the view's turn per drawn frame into the graph's look input.
    pub fn new(
        animator: Box<ActorAnimator>,
        weapon_keywords: HashMap<String, Vec<String>>,
        mouse_look: MouseLookSettings,
    ) -> Self {
        Self {
            animator,
            weapon_keywords,
            seen: Seen::default(),
            look_motion: LookMotion::default(),
            mouse_look,
            commands: Vec::new(),
            events: Vec::new(),
            raised_names: Vec::new(),
            step_annotations: Vec::new(),
            presence: PipBoyPresence::Down,
            raising_for: 0.0,
            ready_key: ReadyKey::default(),
            equip_sounds: HashMap::new(),
            in_hand: None,
            holstering: None,
            weapon_editor_ids: HashMap::new(),
            ready_edges: Vec::new(),
        }
    }

    /// The sounds weapons play when drawn and holstered, by weapon form key.
    #[must_use]
    pub fn with_equip_sounds(mut self, sounds: HashMap<String, WeaponEquipSounds>) -> Self {
        self.equip_sounds = sounds;
        self
    }

    /// The editor ids of weapons by form key, used to name weapons in the log.
    #[must_use]
    pub fn with_weapon_editor_ids(mut self, editor_ids: HashMap<String, String>) -> Self {
        self.weapon_editor_ids = editor_ids;
        self
    }

    /// A weapon as the log names it: form key and editor id.
    fn weapon_label(&self, form_key: Option<&str>) -> String {
        let Some(key) = form_key else {
            return "a weapon without a record".to_owned();
        };
        match self.weapon_editor_ids.get(key) {
            Some(editor_id) => format!("{key} ({editor_id})"),
            None => format!("{key} (no editor id)"),
        }
    }

    /// Logs the draw's and the holster's ends; their starts are logged where they are consumed.
    fn log_weapon_event(&mut self, event: &ActorEvent) {
        match event {
            ActorEvent::EquipComplete => tracing::info!(
                "player animation: draw ended: {}",
                self.weapon_label(self.in_hand.as_deref())
            ),
            ActorEvent::WeaponHidden => {
                let left = self.holstering.take();
                tracing::info!(
                    "player animation: holster ended: {}",
                    self.weapon_label(left.as_deref())
                );
            }
            _ => {}
        }
    }

    /// Plays the draw sound of the weapon whose draw the step started and the holster sound of the
    /// weapon whose holster it started. The record names the sounds but no moment, so they play as
    /// the draw or holster starts; a swap draws the new weapon only after the old one is holstered.
    /// The two start events are consumed here and not passed on.
    fn play_equip_sounds(&mut self, first_new_event: usize, observation: &PlayerObservation<'_>) {
        let new_events = self.events.split_off(first_new_event);
        let mut sounds = Vec::new();
        for event in new_events {
            match event {
                ActorEvent::HolsterStarted => {
                    let left = self.in_hand.take();
                    tracing::info!(
                        "player animation: holster started: {}",
                        self.weapon_label(left.as_deref())
                    );
                    sounds.extend(self.equip_sounds_of(left.as_deref()).unequip);
                    self.holstering = left;
                }
                ActorEvent::DrawStarted => {
                    self.in_hand = observation
                        .equipped_weapon
                        .and_then(|weapon| weapon.form_key)
                        .map(str::to_owned);
                    tracing::info!(
                        "player animation: draw started: {}",
                        self.weapon_label(self.in_hand.as_deref())
                    );
                    sounds.extend(self.equip_sounds_of(self.in_hand.as_deref()).equip);
                }
                other => {
                    self.log_weapon_event(&other);
                    self.events.push(other);
                }
            }
        }
        self.events
            .extend(sounds.into_iter().map(ActorEvent::Sound));
    }

    fn equip_sounds_of(&self, form_key: Option<&str>) -> WeaponEquipSounds {
        form_key
            .and_then(|key| self.equip_sounds.get(key))
            .cloned()
            .unwrap_or_default()
    }

    /// The Ready/Reload key went down or up; the next step acts on it.
    pub fn ready_weapon_key(&mut self, pressed: bool) {
        self.ready_edges.push(if pressed {
            ReadyEdge::Pressed
        } else {
            ReadyEdge::Released
        });
    }

    /// Forgets the key without acting on it: its release can no longer be seen (the menu
    /// swallows it when the Pip-Boy opens, or the window lost the focus), or it now belongs to a
    /// carried body.
    pub fn cancel_ready_weapon_key(&mut self) {
        self.ready_edges.clear();
        self.ready_key = ReadyKey::default();
    }

    fn follow_ready_key(&mut self, dt: f32) {
        let mut asked = Vec::new();
        for edge in std::mem::take(&mut self.ready_edges) {
            asked.extend(self.ready_key.edge(edge, self.animator.weapon_stance()));
        }
        let held = self.ready_key.advance(dt, self.animator.weapon_stance());
        if let Some(command) = &held {
            tracing::info!("player animation: the Ready/Reload key was held: {command:?}");
        }
        asked.extend(held);
        self.commands.extend(asked);
    }

    /// Takes the equipped weapon in hand or puts it away (the holster toggle).
    pub fn set_weapon_drawn(&mut self, drawn: bool) {
        self.commands.push(if drawn {
            ActorCommand::Draw
        } else {
            ActorCommand::Sheathe
        });
    }

    /// Plays the animation of a furniture (its record's keyword form keys) at the next step,
    /// entered by the event its graph names.
    pub(super) fn enter_furniture(&mut self, keywords: Vec<String>) {
        self.commands
            .push(ActorCommand::EnterFurniture { keywords });
    }

    /// Sends `event` to the furniture graph in the slot at the next step.
    pub(super) fn send_furniture_event(&mut self, event: &'static str) {
        self.commands.push(ActorCommand::FurnitureEvent(event));
    }

    /// Gives the animation slot back at the next step.
    pub(super) fn leave_furniture(&mut self) {
        self.commands.push(ActorCommand::LeaveFurniture);
    }

    /// Takes the view at the end of a drawn frame of `frame_dt` seconds; the frame's step turns
    /// by the turn it measures.
    pub(super) fn observe_look(&mut self, yaw: f32, pitch: f32, frame_dt: f32) {
        self.look_motion.observe(Vec2::new(yaw, pitch), frame_dt);
    }

    fn step(&mut self, observation: &PlayerObservation<'_>, dt: f32) {
        self.derive_commands(observation);
        self.follow_ready_key(dt);
        let signals = self.signals(observation);
        let commands = std::mem::take(&mut self.commands);
        let first_new_event = self.events.len();
        let ticked = self
            .animator
            .tick(dt, &signals, &commands, &mut self.events);
        self.take_tick_result(ticked);
        self.play_equip_sounds(first_new_event, observation);
        self.follow_presence(first_new_event, dt);
    }

    /// Reports a failed tick; after a successful one, takes in the names it raised. A failed tick
    /// leaves the animator's output of the tick before, which would raise its names a second time.
    fn take_tick_result(&mut self, ticked: Result<(), AnimatorError>) {
        self.step_annotations.clear();
        match ticked {
            Ok(()) => {
                self.raised_names.extend(
                    self.animator
                        .raised_names(AnnotationFilter::All)
                        .map(str::to_owned),
                );
                self.step_annotations
                    .extend(self.animator.raised_annotations().map(str::to_owned));
            }
            Err(error) => error_once(&format!("player-animation:{error}"), || {
                format!("player animation: the step failed: {error}")
            }),
        }
    }

    /// The annotation texts the last step raised, once; none after a failed step.
    fn take_step_annotations(&mut self) -> Vec<String> {
        std::mem::take(&mut self.step_annotations)
    }

    /// Moves the presence on by the arm's reports since `first_new_event`; a raise that takes too
    /// long ends without one.
    fn follow_presence(&mut self, first_new_event: usize, dt: f32) {
        for event in &self.events[first_new_event..] {
            self.presence = match event {
                ActorEvent::PipboyRaised => self.presence.raised(),
                ActorEvent::PipboyLowered => self.presence.lowered(),
                ActorEvent::PipboyCommandIgnored => PipBoyPresence::Down,
                _ => self.presence,
            };
        }
        if self.presence != PipBoyPresence::Raising {
            return;
        }
        self.raising_for += dt;
        if self.raising_for > RAISE_TIMEOUT_SECONDS {
            tracing::warn!(
                "player animation: the Pip-Boy raise did not end within {RAISE_TIMEOUT_SECONDS} s; it counts as up"
            );
            self.presence = self.presence.raised();
        }
    }

    fn derive_commands(&mut self, observation: &PlayerObservation<'_>) {
        let weapon = observation.equipped_weapon;
        if weapon.map(|weapon| weapon.id) != self.seen.equipped_weapon {
            if self.seen.equipped_weapon.is_some() {
                tracing::info!(
                    "player animation: unequipped {}",
                    self.weapon_label(self.seen.equipped_form_key.as_deref())
                );
            }
            let form_key = weapon.and_then(|weapon| weapon.form_key).map(str::to_owned);
            if weapon.is_some() {
                tracing::info!(
                    "player animation: equipped {}",
                    self.weapon_label(form_key.as_deref())
                );
            }
            self.seen.equipped_weapon = weapon.map(|weapon| weapon.id);
            self.seen.equipped_form_key = form_key;
            self.commands.push(match weapon {
                Some(weapon) => ActorCommand::Equip {
                    keywords: weapon
                        .form_key
                        .and_then(|key| self.weapon_keywords.get(key))
                        .cloned()
                        .unwrap_or_default(),
                },
                None => ActorCommand::Unequip,
            });
        }
        if observation.pipboy_open != self.seen.pipboy_open {
            self.seen.pipboy_open = observation.pipboy_open;
            if observation.pipboy_open {
                self.cancel_ready_weapon_key();
            }
            self.commands.push(if observation.pipboy_open {
                ActorCommand::PipboyOpen
            } else {
                ActorCommand::PipboyClose
            });
            let presence = self.presence.commanded(observation.pipboy_open);
            if presence == PipBoyPresence::Raising && self.presence != PipBoyPresence::Raising {
                self.raising_for = 0.0;
            }
            self.presence = presence;
        }
        if observation.launched {
            self.commands.push(ActorCommand::Jump);
        }
    }

    fn signals(&self, observation: &PlayerObservation<'_>) -> LocomotionSignals {
        let look_input = self.mouse_look.frame_input(self.look_motion.turn);
        LocomotionSignals {
            speed: observation.velocity.length(),
            direction: travel_direction(observation.velocity, observation.yaw),
            grounded: observation.grounded,
            sneaking: observation.sneaking,
            sprinting: observation.sprinting,
            turn_rate: self.look_motion.rate.x,
            turn_input: look_input.x,
            pitch_input: look_input.y,
        }
    }
}

/// The direction of `velocity` relative to the facing `yaw` as a fraction of a turn clockwise
/// (towards the right) from forward; 0 when not moving.
fn travel_direction(velocity: Vec2, yaw: f32) -> f32 {
    if velocity.length_squared() <= f32::EPSILON {
        return 0.0;
    }
    let forward = Vec2::new(yaw.cos(), yaw.sin());
    let right = Vec2::new(-forward.y, forward.x);
    (velocity.dot(right).atan2(velocity.dot(forward)) / TAU).rem_euclid(1.0)
}

/// `angle` in `(-PI, PI]`.
fn wrap_angle(angle: f32) -> f32 {
    let wrapped = (angle + PI).rem_euclid(TAU) - PI;
    if wrapped <= -PI {
        wrapped + TAU
    } else {
        wrapped
    }
}

/// The seconds a drawn frame of `frame_dt` steps the animation by; `None` for a frame without time.
/// The cap is the one the fixed steps run under, so that the feet keep pace with the movement.
fn frame_step(frame_dt: f32) -> Option<f32> {
    (frame_dt.is_finite() && frame_dt > 0.0).then_some(capped_frame_seconds(frame_dt))
}

/// What the animation sees of the player at the end of a frame; `launched` tells whether any
/// fixed step of the frame launched a jump.
fn observe<'a>(
    player: &PlayerState,
    yaw: f32,
    sprinting: bool,
    launched: bool,
    pipboy: &'a PipBoyModel,
    frozen: bool,
) -> PlayerObservation<'a> {
    let displacement = player.pos - player.prev_pos;
    let velocity = if frozen {
        Vec2::ZERO
    } else {
        Vec2::new(displacement.x, displacement.z) / FIXED_DT
    };
    let equipped_weapon = pipboy
        .inventory
        .equipped_weapon()
        .map(|item| EquippedWeapon {
            id: item.id,
            form_key: item.form_key.as_deref(),
        });
    PlayerObservation {
        velocity,
        yaw,
        grounded: player.footing.grounded,
        sneaking: player.crouching,
        sprinting: sprinting && !frozen,
        launched: launched && !frozen,
        pipboy_open: pipboy.open,
        equipped_weapon,
    }
}

impl SimWorld {
    /// Starts animating the player; until then the player has no pose.
    pub fn install_player_animation(&mut self, animation: Box<PlayerAnimation>) {
        self.player_animation = Some(animation);
    }

    /// The player's local pose of the last animation step, written to `out`; `None` without an
    /// animation or while the player is not placed.
    pub fn player_pose<'a>(&self, out: &'a mut Vec<Trs>) -> Option<&'a [Trs]> {
        let animation = self.stepping_animation()?;
        out.clear();
        out.extend_from_slice(animation.animator.current_pose());
        Some(out)
    }

    /// The skeleton of the player's graph, which [`player_pose`](Self::player_pose) follows.
    pub(crate) fn player_skeleton(
        &self,
    ) -> Option<&std::sync::Arc<crate::anim::skeleton::Skeleton>> {
        self.player_animation
            .as_deref()
            .map(|animation| animation.animator.skeleton())
    }

    /// The player's animation while it steps: installed, and the player placed.
    fn stepping_animation(&self) -> Option<&PlayerAnimation> {
        self.player_animation
            .as_deref()
            .filter(|_| self.player.spawned && self.player.pending_spawn.is_none())
    }

    /// Where the Pip-Boy is. Without an arm that animates (no animated player, or the player is
    /// not placed) there is nothing to wait for: it is up while open and down while closed.
    pub fn pipboy_presence(&self) -> PipBoyPresence {
        match self.stepping_animation() {
            Some(animation) => animation.presence,
            None if self.pipboy.open => PipBoyPresence::Up,
            None => PipBoyPresence::Down,
        }
    }

    /// Whether the Pip-Boy keeps the player from moving: while it is open, and after the close
    /// until its graph asks to give the slot back (`ReevaluateGraphState`, 0.3 s before the end of
    /// `pipboyDown`). Vanilla walks on there with a key held across the close, while the lowering
    /// clip still plays (`self-animation_pipboy-research-4.md`, section 2).
    pub(super) fn pipboy_holds_player(&self) -> bool {
        self.open_menu().is_some()
            || self
                .stepping_animation()
                .is_some_and(|animation| animation.animator.pipboy_holds_slot())
    }

    /// The active clip generators of the player's graph with their clip times; empty without an
    /// animation.
    pub fn player_active_clip_states(&self) -> Vec<crate::anim::behavior::ActiveClip> {
        self.player_animation
            .as_deref()
            .map_or_else(Vec::new, |animation| {
                animation.animator.active_clip_states()
            })
    }

    /// The world stands still from the moment an open is accepted, while the arm still raises the
    /// Pip-Boy (vanilla stops it with the Tab release, not at the end of the raise), until the close
    /// is accepted; it runs again while the arm lowers the Pip-Boy.
    pub(super) fn world_paused(&self) -> bool {
        self.paused_by_menu()
    }

    /// Names of the dominant active states of the player's graph, from the root down.
    pub(crate) fn player_active_states(&self) -> Option<&[std::sync::Arc<str>]> {
        self.player_animation
            .as_deref()
            .map(|animation| animation.animator.active_state_path())
    }

    /// The movement type the player's graph tagged at its last step.
    #[cfg(test)]
    pub(crate) fn player_movement_type(&self) -> Option<&str> {
        self.player.movement_type.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn set_player_movement(&mut self, movement: super::PlayerMovement) {
        self.player.movement = movement;
    }

    /// Names of the active clip generators of the player's graph.
    #[cfg(test)]
    pub(crate) fn player_active_clips(&self) -> Vec<String> {
        self.player_animation
            .as_deref()
            .map_or_else(Vec::new, |animation| animation.animator.active_clips())
    }

    /// Names of the events the player's graph raised in its last tick, in order.
    #[cfg(test)]
    pub(crate) fn player_graph_events(&self) -> Vec<String> {
        self.player_animation
            .as_deref()
            .map_or_else(Vec::new, |animation| animation.animator.graph_events())
    }

    /// The scalar value of the player's graph variable `name`.
    pub(crate) fn player_graph_variable(&self, name: &str) -> Option<f32> {
        self.player_animation
            .as_deref()
            .and_then(|animation| animation.animator.variable(name))
    }

    #[cfg(test)]
    pub(crate) fn player_weapon_stance(&self) -> Option<crate::anim::actor::WeaponStance> {
        self.player_animation
            .as_deref()
            .map(|animation| animation.animator.weapon_stance())
    }

    /// The turn rate the player's animation steps with, radians per second.
    #[cfg(test)]
    pub(crate) fn player_turn_rate(&self) -> Option<f32> {
        self.player_animation
            .as_deref()
            .map(|animation| animation.look_motion.rate.x)
    }

    /// The player's animation events since the last drain, in order.
    pub fn drain_player_anim_events(&mut self) -> Vec<ActorEvent> {
        self.player_animation
            .as_mut()
            .map_or_else(Vec::new, |animation| std::mem::take(&mut animation.events))
    }

    /// The raw names the player's animation raised since the last drain, in order: what scripts
    /// registered with `RegisterForAnimationEvent` on the player hear.
    pub fn drain_player_raised_names(&mut self) -> Vec<String> {
        self.player_animation
            .as_mut()
            .map_or_else(Vec::new, |animation| {
                std::mem::take(&mut animation.raised_names)
            })
    }

    pub(super) fn set_weapon_drawn(&mut self, drawn: bool) {
        if let Some(animation) = &mut self.player_animation {
            animation.set_weapon_drawn(drawn);
        } else {
            tracing::debug!("sim: weapon draw state {drawn} ignored: the player is not animated");
        }
    }

    /// Starts the player's animation of a furniture with these keywords (form keys) at the next
    /// animation step, entered by the event the furniture graph names;
    /// [`player_furniture_phase`](Self::player_furniture_phase) follows it.
    pub fn begin_furniture_animation(&mut self, keywords: &[String]) {
        if let Some(animation) = &mut self.player_animation {
            animation.enter_furniture(keywords.to_vec());
        } else {
            tracing::warn!("sim: furniture animation ignored: the player is not animated");
        }
    }

    /// What the furniture with these keywords says about entering it, asked before the player
    /// moves; a refusal when the player is not animated.
    pub fn furniture_entry(&mut self, keywords: &[String]) -> Result<FurnitureEntry, EntryRefusal> {
        let animation = self
            .player_animation
            .as_mut()
            .ok_or(EntryRefusal::PlayerNotAnimated)?;
        animation.animator.furniture_entry(keywords)
    }

    /// Sends `event` to the player's furniture graph at the next animation step.
    pub fn send_furniture_event(&mut self, event: &'static str) {
        if let Some(animation) = &mut self.player_animation {
            animation.send_furniture_event(event);
        } else {
            tracing::warn!("sim: furniture event '{event}' ignored: the player is not animated");
        }
    }

    /// Frees the player of the furniture they occupy once its animation ended, or failed, which
    /// is warned about; the furniture graph leaves the slot at the next animation step.
    fn leave_furniture_at_its_animation_end(&mut self) {
        let Some(occupied) = self.furniture.current() else {
            return;
        };
        match self.player_furniture_phase() {
            FurniturePhase::Ended => tracing::info!(
                "sim: the furniture animation of {} ended; the player leaves it{}",
                occupied.reference,
                self.furniture_release_position()
            ),
            FurniturePhase::Failed => tracing::warn!(
                "sim: the furniture animation of {} failed; the player leaves it{}",
                occupied.reference,
                self.furniture_release_position()
            ),
            FurniturePhase::Inactive | FurniturePhase::Starting | FurniturePhase::Playing => {
                return;
            }
        }
        self.end_furniture_animation();
        self.furniture.leave();
    }

    fn furniture_release_position(&self) -> String {
        format!(", capsule centre {:.2}", self.player.pos)
    }

    /// The exit of the furniture the player occupies was asked for again while the first request
    /// has not ended: the furniture's graph plays no single-play clip that would free the player.
    /// Our own safety release, not game behaviour: the player leaves, with a warning each time.
    pub fn release_stalled_furniture_exit(&mut self) {
        let Some(occupied) = self.furniture.current() else {
            return;
        };
        if occupied.phase != SeatPhase::Leaving
            || self.player_furniture_phase() != FurniturePhase::Starting
        {
            return;
        }
        tracing::warn!(
            "sim: the furniture exit of {} was asked for again while its animation never ended; the player leaves it{}",
            occupied.reference,
            self.furniture_release_position()
        );
        self.end_furniture_animation();
        self.furniture.leave();
    }

    /// Ends the player's furniture animation at the next animation step, restoring the graph the
    /// player had before it.
    pub fn end_furniture_animation(&mut self) {
        if let Some(animation) = &mut self.player_animation {
            animation.leave_furniture();
        }
    }

    /// Where the player's furniture animation is as of the last animation step; `Inactive`
    /// without an animation.
    pub fn player_furniture_phase(&self) -> FurniturePhase {
        self.player_animation
            .as_deref()
            .map_or(FurniturePhase::Inactive, |animation| {
                animation.animator.furniture_phase()
            })
    }

    pub(super) fn ready_weapon_key(&mut self, pressed: bool) {
        if let Some(animation) = &mut self.player_animation {
            animation.ready_weapon_key(pressed);
        }
    }

    pub(super) fn cancel_ready_weapon_key(&mut self) {
        if let Some(animation) = &mut self.player_animation {
            animation.cancel_ready_weapon_key();
        }
    }

    /// The drawn frame's step of the player's animation, after the frame's fixed steps; `launched`
    /// tells whether one of them launched a jump.
    pub(super) fn step_player_animation(&mut self, frame_dt: f32, launched: bool) {
        let Some(dt) = frame_step(frame_dt) else {
            return;
        };
        let sprinting = self.walking_input().sprint
            && !self.player.crouching
            && !self.physics.carry_forces_walk();
        self.animate_player(sprinting, launched, false, |animation, observation| {
            animation.step(observation, dt);
        });
        self.apply_furniture_root_motion(dt);
        self.route_player_animation_events(sprinting);
        self.leave_furniture_at_its_animation_end();
    }

    /// Moves the seated player by what the root motion table of the furniture's clip asks of the
    /// animation step that just ran, in the same frame and through the collision of the world; a
    /// gap the world leaves between the body and the clip is warned about once per stay.
    fn apply_furniture_root_motion(&mut self, dt: f32) {
        let Some(animation) = self.player_animation.as_deref_mut() else {
            return;
        };
        let asked = animation.animator.take_root_motion();
        if asked == Vec3::ZERO {
            return;
        }
        let Some(occupied) = self.furniture.current() else {
            warn_once("sim-furniture-root-motion-unoccupied", || {
                "sim: the furniture clip's root motion is not applied: the player occupies no furniture".to_owned()
            });
            return;
        };
        let asked = world_displacement(asked, self.furniture.table_heading(self.input.yaw));
        let movement = self.player.slide_by(&mut self.physics, asked, dt);
        if let Some(gap) = self.furniture_drift.record(asked, movement.moved) {
            let detail = self
                .player
                .furniture_blocker(&self.physics, &movement.touched);
            tracing::warn!(
                "sim: the player is {gap:.2} game units short of where the clip of {} puts them: \
                 something blocks the clip's path: {detail}",
                occupied.reference
            );
        }
    }

    /// Keeps the player's animation running while the world is paused (the Pip-Boy is open, the raise included), so the
    /// Pip-Boy can be lowered again; only a furniture clip still moves the player meanwhile.
    pub(super) fn animate_player_while_paused(&mut self, frame_dt: f32) {
        let Some(dt) = frame_step(frame_dt) else {
            return;
        };
        self.animate_player(false, false, true, |animation, observation| {
            animation.step(observation, dt);
        });
        self.apply_furniture_root_motion(dt);
        self.route_player_animation_events(false);
    }

    /// Sends the foot marks of the animation to the footstep events, on the surface under the
    /// soles now, and its sounds to the player's sounds; the other events stay for
    /// `drain_player_anim_events`.
    fn route_player_animation_events(&mut self, sprinting: bool) {
        let Some(animation) = self.player_animation.as_deref_mut() else {
            return;
        };
        if animation.events.is_empty() {
            return;
        }
        let sneaking = self.player.crouching;
        let (player, physics) = (&self.player, &self.physics);
        let mut surface: Option<SurfaceMaterial> = None;
        // Retained in place so the buffer keeps its capacity from tick to tick.
        animation.events.retain_mut(|event| match event {
            ActorEvent::Foot(mark) => {
                let tag = foot_tag(*mark);
                let surface =
                    *surface.get_or_insert_with(|| Self::surface_under_feet(player, physics));
                self.footsteps.push(FootstepEvent {
                    tag,
                    gait: gait_of(tag, sneaking, sprinting),
                    surface,
                });
                false
            }
            ActorEvent::Sound(name) => {
                self.player_sounds.push(std::mem::take(name));
                false
            }
            _ => true,
        });
    }

    fn animate_player(
        &mut self,
        sprinting: bool,
        launched: bool,
        frozen: bool,
        step: impl FnOnce(&mut PlayerAnimation, &PlayerObservation<'_>),
    ) {
        let Some(animation) = self.player_animation.as_deref_mut() else {
            return;
        };
        if !self.player.spawned || self.player.pending_spawn.is_some() {
            return;
        }
        let observation = observe(
            &self.player,
            self.input.yaw,
            sprinting,
            launched,
            &self.pipboy,
            frozen,
        );
        step(animation, &observation);
        self.player.movement_type = animation.animator.movement_type().cloned();
        let annotations = animation.take_step_annotations();
        self.queue_furniture_annotations(annotations);
    }

    /// Queues the annotation `texts` of the player's last step as candidate graph events for the
    /// furniture the player occupies; none when they occupy none.
    fn queue_furniture_annotations(&mut self, texts: Vec<String>) {
        let Some(reference) = self.furniture.reference() else {
            return;
        };
        self.furniture_annotations
            .extend(texts.into_iter().map(|name| GraphEvent {
                reference: reference.to_owned(),
                name,
            }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::actor::TRANSITION_TIMEOUT_SECONDS;
    use crate::anim::actor::WeaponStance;
    use crate::anim::actor::furniture_entry::EntryRefusal;
    use crate::anim::actor::tests::{
        CHIME_SECONDS, FURNITURE_DEACTIVATION_EVENT, FURNITURE_EXIT_REQUEST,
        FURNITURE_EXIT_SECONDS, FURNITURE_SECONDS, FURNITURE_TABLE_UP, FURNITURE_TABLE_X,
        FURNITURE_TABLE_Z, TWO_SPEED_TABLE_SLOW_SECONDS, chime_animator_raising,
        chime_animator_raising_with_event, looping_exit_test_animator,
        refused_furniture_test_animator, seat_test_animator, seat_with_a_moving_exit_test_animator,
        test_animator, two_speed_table, two_speed_test_animator,
    };
    use crate::audio::test_support::SharedBuffer;
    use crate::bethesda_space::UNITS_FROM_ENGINE;
    use crate::sim::FurniturePhase as SeatPhase;
    use crate::sim::furniture_collision_tests::{
        ELSEWHERE, OVERLAP, SAME_PLACE, SEAT as SEAT_POINT, SETTLE_TICKS, far_away,
        overlapping_the_seat,
    };
    use crate::sim::furniture_motion::world_displacement;
    use crate::sim::inventory::{InventoryCategory, InventoryItem, ItemDetails, WeaponStats};
    use crate::sim::mouse_look::tests::{original_settings, pitch_of_counts, yaw_of_counts};
    use crate::sim::npc_solid_tests::{BODY as NPC_BODY, NPC_SHAPE};
    use crate::sim::physics::test_support::player_mirror_target;
    use crate::sim::pipboy::PipBoyAction;
    use crate::sim::player;
    use crate::sim::ready_weapon::HOLSTER_HOLD_SECONDS;
    use crate::sim::test_world::{
        SPAWN_AT, flat_world, hold, position, prop_box, running, spawned_at, tick, world_with,
    };
    use crate::sim::{FIXED_DT, MAX_SUBSTEPS_PER_TICK, PlayerInput, SimCommand};
    use glam::Vec3;

    /// The test animator with the original's mouse look settings.
    fn test_animation(weapon_keywords: HashMap<String, Vec<String>>) -> PlayerAnimation {
        PlayerAnimation::new(
            Box::new(test_animator()),
            weapon_keywords,
            original_settings(),
        )
    }

    fn animated_player() -> SimWorld {
        let mut sim = spawned_at(flat_world(), SPAWN_AT);
        sim.install_player_animation(Box::new(test_animation(HashMap::from([(
            "gun".to_owned(),
            vec!["kw".to_owned()],
        )]))));
        tick(&mut sim, 2);
        sim
    }

    #[test]
    fn without_an_animation_the_pre_move_check_refuses_by_name() {
        let mut sim = spawned_at(flat_world(), SPAWN_AT);

        let refusal = sim.furniture_entry(&["furniture-keyword".to_owned()]);

        assert!(
            matches!(refusal, Err(EntryRefusal::PlayerNotAnimated)),
            "{refusal:?}"
        );
    }
    #[test]
    fn ignored_pipboy_commands_keep_presence_down_through_furniture_exit() {
        let mut sim = animated_player();
        sim.begin_furniture_animation(&[]);
        frames(&mut sim, 0.1);
        assert_eq!(sim.player_furniture_phase(), FurniturePhase::Playing);
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        frames(&mut sim, 0.1);
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Down);
        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        frames(&mut sim, 0.1);
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Down);
        sim.end_furniture_animation();
        frames(&mut sim, 0.1);
        assert_eq!(sim.player_furniture_phase(), FurniturePhase::Inactive);
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Down);
    }

    fn gun() -> InventoryItem {
        InventoryItem {
            id: ItemId(0),
            form_key: Some("gun".to_owned()),
            name: "Gun".to_owned(),
            category: InventoryCategory::Weapons,
            count: 1,
            weight: 1.0,
            value: 1,
            equipped: false,
            favourite: None,
            legendary: false,
            details: ItemDetails::Weapon(WeaponStats {
                damage: Vec::new(),
                fire_rate: 1.0,
                range: 1.0,
                accuracy: 1.0,
                ammo_name: None,
            }),
        }
    }

    /// Frames of `FIXED_DT` for `seconds`, returning the animation events.
    fn frames(sim: &mut SimWorld, seconds: f32) -> Vec<ActorEvent> {
        let mut events = Vec::new();
        for _ in 0..(seconds / FIXED_DT).round() as usize {
            sim.tick(FIXED_DT);
            events.extend(sim.drain_player_anim_events());
        }
        events
    }

    #[test]
    fn the_animation_and_the_inventory_agree_on_which_weapon_is_in_hand() {
        let sim = animated_player();
        let mut model = PipBoyModel::new(std::sync::Arc::default());
        for form_key in [None, Some("gun".to_owned())] {
            model.inventory.insert(InventoryItem {
                form_key,
                equipped: true,
                ..gun()
            });
        }
        let in_hand = model.inventory.equipped_weapon().unwrap();
        let observed = observe(&sim.player, 0.0, false, false, &model, false)
            .equipped_weapon
            .unwrap();
        assert_eq!(observed.id, in_hand.id);
        assert_eq!(observed.form_key, in_hand.form_key.as_deref());
    }

    #[test]
    fn the_player_has_a_pose_only_once_animated_and_placed() {
        let mut pose = Vec::new();
        let mut sim = flat_world();
        sim.install_player_animation(Box::new(test_animation(HashMap::new())));
        assert!(sim.player_pose(&mut pose).is_none(), "not placed yet");
        let sim = spawned_at(sim, SPAWN_AT);
        assert!(sim.player_pose(&mut pose).is_some());
        assert!(
            flat_world().player_pose(&mut pose).is_none(),
            "not animated"
        );
    }

    /// An animated player with the Pip-Boy raised and the world paused.
    fn pipboy_up() -> SimWorld {
        let mut sim = animated_player();
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        assert_eq!(frames(&mut sim, 1.0), [ActorEvent::PipboyRaised]);
        sim
    }

    #[test]
    fn the_world_pauses_when_the_open_is_accepted_and_the_arm_keeps_raising() {
        let mut sim = animated_player();
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        assert_eq!(sim.world_dt(0.1), 0.0, "no world time from the open on");
        sim.tick(FIXED_DT);
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Raising);
        assert_eq!(sim.stats().steps_last_tick, 0, "the world is paused");

        assert_eq!(frames(&mut sim, 1.0), [ActorEvent::PipboyRaised]);
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Up);
        assert_eq!(sim.stats().steps_last_tick, 0, "the world stays paused");
        assert_eq!(sim.world_dt(0.1), 0.0);
    }

    /// A player in the air after a jump, with no key held.
    fn jumping_player() -> SimWorld {
        let mut sim = animated_player();
        let ground = position(&sim).y;
        hold(
            &mut sim,
            PlayerInput {
                jump: true,
                ..PlayerInput::default()
            },
        );
        tick_until(&mut sim, "the jump to rise 0.3 above the ground", |sim| {
            position(sim).y >= ground + 0.3
        });
        hold(&mut sim, PlayerInput::default());
        assert!(!sim.player.footing.grounded);
        sim
    }

    #[test]
    fn the_partial_step_before_the_open_neither_snaps_the_eye_nor_is_lost_at_the_resume() {
        let half_step = 0.5 * FIXED_DT;
        let mut sim = jumping_player();
        let mut undisturbed = jumping_player();
        sim.tick(half_step);
        undisturbed.tick(half_step);
        let eye = sim.player_eye();

        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        frames(&mut sim, 2.0);
        assert_eq!(sim.player_eye(), eye, "the eye does not snap at the pause");

        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        sim.tick(half_step);
        undisturbed.tick(half_step);
        assert_eq!(sim.stats().steps_last_tick, 1, "the half step survived");
        assert_eq!(position(&sim), position(&undisturbed));
    }

    #[test]
    fn a_jump_into_the_open_stays_in_the_air_and_goes_on_unchanged_after_the_close() {
        let mut sim = jumping_player();
        let mut undisturbed = jumping_player();

        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        let (position_at_open, velocity_at_open) =
            (position(&sim), sim.player.footing.vertical_vel);
        frames(&mut sim, 2.0);
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Up);
        assert_eq!(position(&sim), position_at_open, "the player hangs");
        assert_eq!(sim.player.footing.vertical_vel, velocity_at_open);
        assert!(!sim.player.footing.grounded);

        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        for _ in 0..20 {
            sim.tick(FIXED_DT);
            undisturbed.tick(FIXED_DT);
        }
        assert_eq!(position(&sim), position(&undisturbed));
        assert_eq!(
            sim.player.footing.vertical_vel,
            undisturbed.player.footing.vertical_vel
        );
    }

    #[test]
    fn closing_lets_the_world_run_at_once_while_the_arm_lowers() {
        let mut sim = pipboy_up();
        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        assert_eq!(sim.world_dt(0.1), 0.1);
        sim.tick(FIXED_DT);
        assert_eq!(sim.stats().steps_last_tick, 1);
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Lowering);
        assert_eq!(frames(&mut sim, 1.0), [ActorEvent::PipboyLowered]);
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Down);
    }

    /// The longest a test waits for the world to reach a state; reaching it means it never does.
    const MAX_WAIT_SECONDS: f32 = 30.0;

    /// Ticks `sim` until `done` holds (checked before the first tick), failing naming `what` once
    /// `MAX_WAIT_SECONDS` have passed.
    fn tick_until(sim: &mut SimWorld, what: &str, done: impl Fn(&SimWorld) -> bool) {
        for _ in 0..(MAX_WAIT_SECONDS / FIXED_DT) as usize {
            if done(sim) {
                return;
            }
            sim.tick(FIXED_DT);
        }
        assert!(done(sim), "gave up waiting {MAX_WAIT_SECONDS} s for {what}");
    }

    /// How far the player moved while `sim` runs for `seconds`.
    fn travelled(sim: &mut SimWorld, seconds: f32) -> f32 {
        let from = position(sim);
        frames(sim, seconds);
        position(sim).distance(from)
    }

    /// The player's input is sent once and held through the Pip-Boy; the walking stops with the
    /// press that opens it and resumes, with no new key press, once the Pip-Boy graph asks to
    /// leave the slot, while its lowering clip still plays out (`self-animation_pipboy-research-4.md`,
    /// section 2: vanilla's held W moves again 0.37 s after the closing release, the moment of
    /// `pipboyDown`'s `ReevaluateGraphState`, 0.3 s before that clip ends).
    #[test]
    fn a_walk_key_held_across_the_pipboy_walks_on_once_its_graph_asks_to_leave_while_the_arm_still_lowers()
     {
        let mut sim = animated_player();
        hold(&mut sim, running(0.0));
        assert!(travelled(&mut sim, 0.3) > 1.0, "the player walks first");

        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        frames(&mut sim, 1.0);
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Up);
        assert_eq!(
            travelled(&mut sim, 0.5),
            0.0,
            "the Pip-Boy holds the player"
        );

        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        let mut stood = 0.0;
        let presence_when_walking = loop {
            let from = position(&sim);
            sim.tick(FIXED_DT);
            if position(&sim).distance(from) > 0.0 {
                break sim.pipboy_presence();
            }
            stood += FIXED_DT;
            assert!(stood < 2.0, "the held key never walks again");
        };
        assert!(
            (ASKS_TO_LEAVE_AFTER - FIXED_DT..=ASKS_TO_LEAVE_AFTER + 2.0 * FIXED_DT)
                .contains(&stood),
            "walked {stood} s after the close, the graph asked to leave after {ASKS_TO_LEAVE_AFTER} s"
        );
        assert_eq!(
            presence_when_walking,
            PipBoyPresence::Lowering,
            "the player walks while the lowering clip plays out"
        );

        tick_until(&mut sim, "the Pip-Boy to be down", |sim| {
            sim.pipboy_presence() == PipBoyPresence::Down
        });
        assert!(
            travelled(&mut sim, 0.3) > 1.0,
            "the key is still held, the player walks on"
        );
    }

    /// When the test graph's lowering clip raises `ReevaluateGraphState`.
    const ASKS_TO_LEAVE_AFTER: f32 = 0.2;

    /// Closes the raised Pip-Boy of `sim` and ticks until the player's input acts again, which must
    /// be within a tick or two of the graph asking to leave.
    fn close_until_the_player_acts(sim: &mut SimWorld, acts: impl Fn(&SimWorld) -> bool) {
        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        let mut waited = 0.0;
        while !acts(sim) {
            sim.tick(FIXED_DT);
            waited += FIXED_DT;
            assert!(waited < 2.0, "the held input never acts again");
        }
        assert!(
            waited >= ASKS_TO_LEAVE_AFTER - FIXED_DT,
            "the held input acted {waited} s after the close, before the graph asked to leave"
        );
    }

    #[test]
    fn a_sprint_held_across_the_pipboy_acts_once_its_graph_asks_to_leave_not_before() {
        let mut sim = animated_player();
        hold(
            &mut sim,
            PlayerInput {
                sprint: true,
                ..running(0.0)
            },
        );
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        frames(&mut sim, 1.0);
        assert!(
            !sim.player_sprints_forward(),
            "the Pip-Boy holds the sprint"
        );

        close_until_the_player_acts(&mut sim, SimWorld::player_sprints_forward);
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Lowering);
    }

    #[test]
    fn a_jump_held_across_the_pipboy_launches_once_its_graph_asks_to_leave_not_before() {
        let mut sim = animated_player();
        hold(
            &mut sim,
            PlayerInput {
                jump: true,
                ..PlayerInput::default()
            },
        );
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        frames(&mut sim, 1.0);
        let ground = position(&sim).y;
        frames(&mut sim, 0.5);
        assert_eq!(position(&sim).y, ground, "the Pip-Boy holds the jump");

        close_until_the_player_acts(&mut sim, |sim| position(sim).y > ground);
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Lowering);
    }

    #[test]
    fn a_pipboy_press_after_the_graph_asked_to_leave_is_dropped_and_the_walk_goes_on() {
        let mut sim = animated_player();
        hold(&mut sim, running(0.0));
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        frames(&mut sim, 1.0);
        close_until_the_player_acts(&mut sim, |sim| sim.walking_input().move_dir != Vec2::ZERO);
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Lowering);

        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        assert!(!sim.pipboy_snapshot().model.open, "the press was dropped");
        assert!(travelled(&mut sim, 0.1) > 0.0, "the player walks on");
        frames(&mut sim, 1.0);
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Down);
        assert!(!sim.pipboy_snapshot().model.open);
    }

    #[test]
    fn a_walk_key_released_while_the_pipboy_is_up_does_not_walk_after_it() {
        let mut sim = animated_player();
        hold(&mut sim, running(0.0));
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        frames(&mut sim, 1.0);

        hold(&mut sim, PlayerInput::default());
        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        frames(&mut sim, 2.0);
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Down);
        assert_eq!(travelled(&mut sim, 0.5), 0.0);
    }

    #[test]
    fn a_walk_key_pressed_while_the_pipboy_is_up_and_still_held_walks_after_it() {
        let mut sim = animated_player();
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        frames(&mut sim, 1.0);

        hold(&mut sim, running(0.0));
        assert_eq!(
            travelled(&mut sim, 0.2),
            0.0,
            "the Pip-Boy holds the player"
        );
        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        frames(&mut sim, 2.0);
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Down);
        assert!(travelled(&mut sim, 0.3) > 1.0);
    }

    /// Vanilla ignores a Pip-Boy press while the arm raises or lowers (capture
    /// `game-harness_selfanim-pipboy-timing-capture.md`: T2 segments 04-07 for the raise, T3
    /// segments 08-11 for the lower).
    #[test]
    fn an_open_while_the_arm_lowers_changes_nothing_and_the_arm_goes_down() {
        let mut sim = pipboy_up();
        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        sim.tick(FIXED_DT);
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        sim.tick(FIXED_DT);
        assert!(!sim.pipboy_snapshot().model.open, "the press was dropped");
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Lowering);
        assert_eq!(frames(&mut sim, 2.0), [ActorEvent::PipboyLowered]);
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Down);
        assert!(!sim.pipboy_snapshot().model.open);
    }

    #[test]
    fn an_open_once_the_arm_is_down_raises_it_and_pauses_once_up() {
        let mut sim = pipboy_up();
        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        frames(&mut sim, 2.0);
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        sim.tick(FIXED_DT);
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Raising);
        assert_eq!(frames(&mut sim, 1.0), [ActorEvent::PipboyRaised]);
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Up);
        sim.tick(FIXED_DT);
        assert_eq!(sim.stats().steps_last_tick, 0);
    }

    #[test]
    fn a_close_at_any_moment_of_the_raise_changes_nothing_and_the_arm_stays_up() {
        let mut raising_closes = 0;
        for steps_before_close in 1..=20 {
            let mut sim = animated_player();
            sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
            for _ in 0..steps_before_close {
                sim.tick(FIXED_DT);
            }
            if sim.pipboy_presence() != PipBoyPresence::Raising {
                continue;
            }
            raising_closes += 1;
            sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
            assert!(
                sim.pipboy_snapshot().model.open,
                "closed {steps_before_close} steps into the raise: the press was not dropped"
            );
            assert_eq!(
                frames(&mut sim, 2.0),
                [ActorEvent::PipboyRaised],
                "closed {steps_before_close} steps into the raise"
            );
            assert_eq!(sim.pipboy_presence(), PipBoyPresence::Up);
            assert!(sim.world_paused());
        }
        assert!(
            raising_closes > 5,
            "only {raising_closes} closes met a raise"
        );
    }

    #[test]
    fn a_close_once_the_arm_is_up_lowers_it() {
        let mut sim = animated_player();
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        sim.tick(FIXED_DT);
        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        frames(&mut sim, 1.0);
        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        assert_eq!(frames(&mut sim, 2.0), [ActorEvent::PipboyLowered]);
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Down);
    }

    #[test]
    fn opening_and_closing_between_two_steps_leaves_the_pipboy_down() {
        let mut sim = animated_player();
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        assert_eq!(frames(&mut sim, 1.0), []);
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Down);
    }

    #[test]
    fn a_raise_the_graph_never_reports_counts_as_up_after_the_timeout() {
        let mut animation = test_animation(HashMap::new());
        animation.presence = PipBoyPresence::Raising;
        animation.follow_presence(0, RAISE_TIMEOUT_SECONDS);
        assert_eq!(
            animation.presence,
            PipBoyPresence::Raising,
            "not past the timeout"
        );
        animation.follow_presence(0, FIXED_DT);
        assert_eq!(animation.presence, PipBoyPresence::Up);
    }

    #[test]
    fn without_an_animated_player_the_pipboy_is_up_while_open() {
        let mut sim = spawned_at(flat_world(), SPAWN_AT);
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Down);
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Up);
        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Down);
    }

    #[test]
    fn a_weapon_equipped_in_the_pipboy_is_drawn_after_it_is_closed_and_holstered_on_request() {
        let mut sim = animated_player();
        let gun = sim.pipboy.inventory.insert(gun());
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        sim.apply(SimCommand::PipBoy(PipBoyAction::Equip(gun)));
        assert_eq!(frames(&mut sim, 1.0), [ActorEvent::PipboyRaised]);
        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        assert_eq!(
            frames(&mut sim, 2.0),
            [
                ActorEvent::WeaponShown,
                ActorEvent::PipboyLowered,
                ActorEvent::EquipComplete
            ]
        );
        sim.apply(SimCommand::SetWeaponDrawn(false));
        assert_eq!(frames(&mut sim, 1.0), [ActorEvent::WeaponHidden]);
    }

    /// A sim with the gun equipped through the Pip-Boy and drawn; the gun's record names the
    /// sounds `EquipUp` and `EquipDown`.
    fn armed_player() -> SimWorld {
        let mut sim = spawned_at(flat_world(), SPAWN_AT);
        let sounds = HashMap::from([(
            "gun".to_owned(),
            WeaponEquipSounds {
                equip: Some("EquipUp".to_owned()),
                unequip: Some("EquipDown".to_owned()),
            },
        )]);
        sim.install_player_animation(Box::new(
            test_animation(HashMap::from([("gun".to_owned(), vec!["kw".to_owned()])]))
                .with_equip_sounds(sounds),
        ));
        tick(&mut sim, 2);
        let gun = sim.pipboy.inventory.insert(gun());
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        sim.apply(SimCommand::PipBoy(PipBoyAction::Equip(gun)));
        frames(&mut sim, 1.0);
        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        frames(&mut sim, 2.0);
        sim.drain_player_sounds();
        sim
    }

    /// Frames of 60 Hz with a deterministic jitter of up to 20 %, over `seconds` of frame time.
    fn jittered_frames(sim: &mut SimWorld, seconds: f32) -> Vec<ActorEvent> {
        const JITTER: [f32; 5] = [0.8, 1.2, 1.0, 0.9, 1.1];
        let mut events = Vec::new();
        let mut elapsed = 0.0;
        for jitter in JITTER.iter().cycle() {
            let dt = FIXED_DT * jitter;
            if elapsed + dt > seconds {
                break;
            }
            elapsed += dt;
            sim.tick(dt);
            events.extend(sim.drain_player_anim_events());
        }
        events
    }

    fn ready_key(sim: &mut SimWorld, pressed: bool) {
        sim.apply(SimCommand::ReadyWeapon { pressed });
    }

    #[test]
    fn holding_ready_on_a_drawn_weapon_holsters_it_once_the_hold_threshold_is_reached() {
        let mut sim = armed_player();
        ready_key(&mut sim, true);
        let before = jittered_frames(&mut sim, HOLSTER_HOLD_SECONDS * 0.8);
        assert_eq!(before, [], "held for less than the threshold");
        let held = jittered_frames(&mut sim, HOLSTER_HOLD_SECONDS * 0.4 + 1.0);
        assert_eq!(held, [ActorEvent::WeaponHidden]);
        ready_key(&mut sim, false);
        assert_eq!(jittered_frames(&mut sim, 1.0), []);
    }

    #[test]
    fn a_ready_key_still_down_when_the_pipboy_opens_does_not_holster_the_weapon() {
        let mut sim = armed_player();
        ready_key(&mut sim, true);
        jittered_frames(&mut sim, HOLSTER_HOLD_SECONDS * 0.4);
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        frames(&mut sim, 1.0);
        frames(&mut sim, HOLSTER_HOLD_SECONDS * 3.0);
        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        frames(&mut sim, 2.0);
        assert_eq!(sim.player_weapon_stance(), Some(WeaponStance::Drawn));
    }

    /// A carry started while R is down as the Ready/Reload key cancels the press: neither its
    /// release nor its hold acts on the weapon of a player who carries.
    #[test]
    fn a_cancelled_press_on_ready_neither_draws_at_the_release_nor_at_the_threshold() {
        let mut sim = holstered_player();
        ready_key(&mut sim, true);
        tick(&mut sim, 6);
        sim.apply(SimCommand::CancelReadyWeapon);
        ready_key(&mut sim, false);
        tick(&mut sim, 1);

        let mut held = holstered_player();
        ready_key(&mut held, true);
        tick(&mut held, 6);
        held.apply(SimCommand::CancelReadyWeapon);
        frames(&mut held, HOLSTER_HOLD_SECONDS * 2.0);

        for sim in [&mut sim, &mut held] {
            assert_eq!(sim.drain_player_sounds(), Vec::<String>::new());
            assert_eq!(sim.player_weapon_stance(), Some(WeaponStance::Holstered));
        }
    }

    #[test]
    fn a_tap_on_ready_does_nothing_to_a_drawn_weapon() {
        let mut sim = armed_player();
        ready_key(&mut sim, true);
        jittered_frames(&mut sim, HOLSTER_HOLD_SECONDS * 0.5);
        ready_key(&mut sim, false);
        assert_eq!(jittered_frames(&mut sim, 2.0), []);
        assert_eq!(sim.player_weapon_stance(), Some(WeaponStance::Drawn));
    }

    #[test]
    fn holding_ready_on_a_holstered_weapon_draws_it_and_a_long_hold_does_not_holster_it_again() {
        let mut sim = armed_player();
        sim.apply(SimCommand::SetWeaponDrawn(false));
        assert_eq!(frames(&mut sim, 1.0), [ActorEvent::WeaponHidden]);
        ready_key(&mut sim, true);
        let drawn = jittered_frames(&mut sim, HOLSTER_HOLD_SECONDS * 3.0);
        assert_eq!(drawn, [ActorEvent::WeaponShown]);
        ready_key(&mut sim, false);
        assert_eq!(sim.player_weapon_stance(), Some(WeaponStance::Drawn));
    }

    /// A sim whose gun is holstered and whose holster has ended; its sounds are drained.
    fn holstered_player() -> SimWorld {
        let mut sim = armed_player();
        sim.apply(SimCommand::SetWeaponDrawn(false));
        frames(&mut sim, 1.0);
        sim.drain_player_sounds();
        sim
    }

    #[test]
    fn a_tap_on_ready_draws_a_holstered_weapon_when_the_key_is_released_and_not_when_it_is_pressed()
    {
        let mut sim = holstered_player();
        ready_key(&mut sim, true);
        tick(&mut sim, 12);
        assert_eq!(sim.drain_player_sounds(), Vec::<String>::new());
        assert_eq!(sim.player_weapon_stance(), Some(WeaponStance::Holstered));

        ready_key(&mut sim, false);
        tick(&mut sim, 1);
        assert_eq!(sim.drain_player_sounds(), ["EquipUp"]);
        assert_eq!(sim.player_weapon_stance(), Some(WeaponStance::Drawn));
    }

    #[test]
    fn a_long_press_on_ready_draws_a_holstered_weapon_at_the_threshold_and_not_again_at_the_release()
     {
        let mut sim = holstered_player();
        ready_key(&mut sim, true);
        let before_threshold = (HOLSTER_HOLD_SECONDS / FIXED_DT) as u32 - 2;
        tick(&mut sim, before_threshold);
        assert_eq!(sim.drain_player_sounds(), Vec::<String>::new());
        tick(&mut sim, 4);
        assert_eq!(sim.drain_player_sounds(), ["EquipUp"]);

        ready_key(&mut sim, false);
        tick(&mut sim, 120);
        assert_eq!(sim.drain_player_sounds(), Vec::<String>::new());
        assert_eq!(sim.player_weapon_stance(), Some(WeaponStance::Drawn));
    }

    #[test]
    fn the_weapons_equip_sound_plays_as_the_draw_starts_and_its_unequip_sound_as_the_holster_starts()
     {
        let mut sim = armed_player();
        ready_key(&mut sim, true);
        let before_threshold = (HOLSTER_HOLD_SECONDS / FIXED_DT) as u32 - 2;
        tick(&mut sim, before_threshold);
        assert_eq!(sim.drain_player_sounds(), Vec::<String>::new());
        tick(&mut sim, 4);
        assert_eq!(sim.drain_player_sounds(), ["EquipDown"]);
        ready_key(&mut sim, false);

        ready_key(&mut sim, true);
        tick(&mut sim, 200);
        assert_eq!(
            sim.drain_player_sounds(),
            ["EquipUp"],
            "once, as the draw starts after the holster ended"
        );
        tick(&mut sim, 200);
        assert_eq!(sim.drain_player_sounds(), Vec::<String>::new());
    }

    #[test]
    fn a_draw_pressed_while_the_holster_runs_plays_its_sound_only_when_the_draw_starts() {
        let mut sim = armed_player();
        sim.apply(SimCommand::SetWeaponDrawn(false));
        tick(&mut sim, 2);
        assert_eq!(sim.drain_player_sounds(), ["EquipDown"]);
        sim.apply(SimCommand::SetWeaponDrawn(true));
        tick(&mut sim, 1);
        assert_eq!(
            sim.drain_player_sounds(),
            Vec::<String>::new(),
            "the old holster still runs"
        );
        tick(&mut sim, 200);
        assert_eq!(sim.drain_player_sounds(), ["EquipUp"]);
    }

    /// Two stacks of one weapon record are two items with the same form key; swapping between
    /// them holsters one and draws the other, and both sounds play.
    #[test]
    fn swapping_to_another_stack_of_the_same_weapon_plays_its_unequip_and_equip_sounds_after_the_pipboy_closes()
     {
        let mut sim = armed_player();
        let other = sim.pipboy.inventory.insert(gun());
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        sim.apply(SimCommand::PipBoy(PipBoyAction::Equip(other)));
        frames(&mut sim, 1.0);
        assert_eq!(
            sim.drain_player_sounds(),
            Vec::<String>::new(),
            "nothing is drawn or holstered behind the Pip-Boy"
        );
        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        frames(&mut sim, 2.0);
        assert_eq!(sim.drain_player_sounds(), ["EquipDown", "EquipUp"]);
        assert_eq!(sim.player_weapon_stance(), Some(WeaponStance::Drawn));
    }

    #[test]
    fn a_weapon_swapped_while_the_ready_draw_runs_is_drawn_after_the_pipboy_with_both_sounds() {
        let mut sim = armed_player();
        sim.apply(SimCommand::SetWeaponDrawn(false));
        frames(&mut sim, 2.0);
        sim.drain_player_sounds();
        ready_key(&mut sim, true);
        ready_key(&mut sim, false);
        tick(&mut sim, 3);
        assert_eq!(sim.drain_player_sounds(), ["EquipUp"], "the draw started");
        let other = sim.pipboy.inventory.insert(gun());
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        sim.apply(SimCommand::PipBoy(PipBoyAction::Equip(other)));
        frames(&mut sim, 1.0);
        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        frames(&mut sim, 2.0);
        assert_eq!(sim.drain_player_sounds(), ["EquipDown", "EquipUp"]);
        assert_eq!(sim.player_weapon_stance(), Some(WeaponStance::Drawn));
    }

    #[test]
    fn a_second_holster_request_plays_no_second_unequip_sound() {
        let mut sim = armed_player();
        sim.apply(SimCommand::SetWeaponDrawn(false));
        tick(&mut sim, 2);
        assert_eq!(sim.drain_player_sounds(), ["EquipDown"]);
        sim.apply(SimCommand::SetWeaponDrawn(false));
        tick(&mut sim, 2);
        assert_eq!(sim.drain_player_sounds(), Vec::<String>::new());
    }

    #[test]
    fn pressing_ready_without_a_weapon_does_nothing() {
        let mut sim = animated_player();
        ready_key(&mut sim, true);
        assert_eq!(jittered_frames(&mut sim, HOLSTER_HOLD_SECONDS * 3.0), []);
        assert_eq!(sim.player_weapon_stance(), Some(WeaponStance::NoWeapon));
    }

    /// Footstep events and sounds of `ticks` fixed steps.
    fn footsteps_and_sounds(sim: &mut SimWorld, ticks: u32) -> (Vec<FootstepEvent>, Vec<String>) {
        tick(sim, ticks);
        (sim.drain_footsteps(), sim.drain_player_sounds())
    }

    fn tags(footsteps: &[FootstepEvent]) -> Vec<FootTag> {
        footsteps.iter().map(|event| event.tag).collect()
    }

    #[test]
    fn running_steps_left_and_right_in_turn_on_the_terrain_with_the_sound_of_the_animation() {
        let mut sim = animated_player();
        hold(&mut sim, running(0.0));
        let (footsteps, sounds) = footsteps_and_sounds(&mut sim, 120);
        assert!(footsteps.len() >= 3, "{footsteps:?}");
        assert!(
            tags(&footsteps).windows(2).all(|pair| pair[0] != pair[1]
                && pair
                    .iter()
                    .all(|tag| { matches!(tag, FootTag::FootLeft | FootTag::FootRight) })),
            "{footsteps:?}"
        );
        for event in &footsteps {
            assert_eq!(event.gait, Gait::Run);
            let SurfaceMaterial::Terrain { point } = event.surface else {
                panic!(
                    "expected the terrain under the feet, got {:?}",
                    event.surface
                );
            };
            assert!(
                point[1].abs() < 0.2,
                "the flat ground is at y = 0: {point:?}"
            );
        }
        assert_eq!(sounds.first().map(String::as_str), Some("Step"));
        assert!(sounds.iter().all(|sound| sound == "Step"), "{sounds:?}");
    }

    #[test]
    fn routed_events_do_not_reach_the_animation_event_drain() {
        let mut sim = animated_player();
        hold(&mut sim, running(0.0));
        tick(&mut sim, 120);
        assert_eq!(sim.drain_player_anim_events(), []);
    }

    /// Runs until the last step raised something, so the animator's output holds names.
    fn run_until_a_step_raises_names(sim: &mut SimWorld) {
        hold(sim, running(0.0));
        for _ in 0..240 {
            tick(sim, 1);
            let animation = sim.player_animation.as_ref().unwrap();
            if animation
                .animator
                .raised_names(AnnotationFilter::All)
                .next()
                .is_some()
            {
                return;
            }
        }
        panic!("the running player's animation raised no name");
    }

    #[test]
    fn the_raw_names_of_the_animation_reach_the_drain_once() {
        let mut sim = animated_player();
        run_until_a_step_raises_names(&mut sim);
        let names = sim.drain_player_raised_names();
        assert_ne!(names, Vec::<String>::new());
        assert!(
            names
                .iter()
                .all(|name| ["FootLeft", "FootRight", "SoundPlay.Step"].contains(&name.as_str())),
            "{names:?}"
        );
        assert_eq!(sim.drain_player_raised_names(), Vec::<String>::new());
    }

    #[test]
    fn a_failed_tick_raises_no_names_from_the_output_it_left_behind() {
        let mut sim = animated_player();
        run_until_a_step_raises_names(&mut sim);
        sim.drain_player_raised_names();
        let animation = sim.player_animation.as_mut().unwrap();
        animation.take_tick_result(Err(AnimatorError::NoSubgraph { situation: "test" }));
        assert_eq!(sim.drain_player_raised_names(), Vec::<String>::new());

        let animation = sim.player_animation.as_mut().unwrap();
        animation.take_tick_result(Ok(()));
        assert_ne!(sim.drain_player_raised_names(), Vec::<String>::new());
    }

    const SEAT_MARKERS: [(f32, &str); 2] = [(0.3, "MarkerA"), (0.6, "MarkerB")];
    const SEAT_MARKERS_SECONDS: f32 = 0.9;

    fn raising_seat() -> SimWorld {
        seated_player(chime_animator_raising(&SEAT_MARKERS))
    }

    /// Runs `seconds` of fixed steps and returns what the furniture queue held after each.
    fn queued_over(sim: &mut SimWorld, seconds: f32) -> Vec<GraphEvent> {
        let mut queued = Vec::new();
        for _ in 0..(seconds / FIXED_DT).round() as usize {
            sim.tick(FIXED_DT);
            queued.extend(sim.drain_furniture_annotations());
        }
        queued
    }

    fn at_the_seat(names: &[&str]) -> Vec<GraphEvent> {
        names
            .iter()
            .map(|name| GraphEvent {
                reference: SEAT.to_owned(),
                name: (*name).to_owned(),
            })
            .collect()
    }

    #[test]
    fn the_annotations_of_the_seat_clip_are_queued_for_the_furniture_in_time_order() {
        let mut sim = raising_seat();

        let queued = queued_over(&mut sim, SEAT_MARKERS_SECONDS);

        assert_eq!(queued, at_the_seat(&["MarkerA", "MarkerB"]));
    }

    #[test]
    fn a_drain_hands_the_annotations_over_once() {
        let mut sim = raising_seat();
        queued_over(&mut sim, SEAT_MARKERS_SECONDS);

        assert_eq!(sim.drain_furniture_annotations(), []);
    }

    #[test]
    fn a_fresh_world_has_queued_nothing() {
        let mut sim = spawned_at(flat_world(), SPAWN_AT);

        assert_eq!(sim.drain_furniture_annotations(), []);
    }

    #[test]
    fn a_player_who_occupies_no_furniture_queues_nothing_though_the_clip_raises() {
        let mut sim = spawned_at(flat_world(), SPAWN_AT);
        sim.install_player_animation(Box::new(PlayerAnimation::new(
            Box::new(chime_animator_raising(&SEAT_MARKERS)),
            HashMap::new(),
            original_settings(),
        )));
        tick(&mut sim, 2);
        sim.begin_furniture_animation(&[]);

        let queued = queued_over(&mut sim, SEAT_MARKERS_SECONDS);

        assert_eq!(queued, []);
        assert!(
            sim.drain_player_raised_names()
                .contains(&"MarkerA".to_owned()),
            "the clip did raise its annotations"
        );
    }

    #[test]
    fn a_graph_event_of_the_seat_graph_is_not_queued_only_the_annotation_text() {
        let mut sim = seated_player(chime_animator_raising_with_event("MarkerA", 0.5));

        let queued = queued_over(&mut sim, SEAT_MARKERS_SECONDS);

        assert_eq!(queued, at_the_seat(&["MarkerA"]));
    }

    #[test]
    fn a_failed_step_queues_nothing_from_the_output_it_left_behind() {
        let mut sim = raising_seat();
        for _ in 0..120 {
            sim.tick(FIXED_DT);
            let animation = sim.player_animation.as_ref().unwrap();
            if animation.animator.raised_annotations().next().is_some() {
                break;
            }
        }
        sim.drain_furniture_annotations();
        let animation = sim.player_animation.as_mut().unwrap();
        assert_ne!(animation.animator.raised_annotations().count(), 0);

        animation.take_tick_result(Err(AnimatorError::NoSubgraph { situation: "test" }));
        assert_eq!(animation.take_step_annotations(), Vec::<String>::new());

        animation.take_tick_result(Ok(()));
        assert_ne!(animation.take_step_annotations(), Vec::<String>::new());
    }

    #[test]
    fn a_paused_world_queues_the_annotations_too() {
        let mut sim = raising_seat();
        let mut queued = Vec::new();
        for _ in 0..(SEAT_MARKERS_SECONDS / FIXED_DT).round() as usize {
            sim.animate_player_while_paused(FIXED_DT);
            queued.extend(sim.drain_furniture_annotations());
        }

        assert_eq!(queued, at_the_seat(&["MarkerA", "MarkerB"]));
    }

    #[test]
    fn the_last_steps_annotation_is_queued_before_the_occupancy_ends() {
        let mut sim = seated_player(chime_animator_raising(&[(CHIME_SECONDS, "MarkerEnd")]));

        let mut last_step = Vec::new();
        let mut left = false;
        for _ in 0..(2.0 * CHIME_SECONDS / FIXED_DT).round() as usize {
            sim.tick(FIXED_DT);
            last_step = sim.drain_furniture_annotations();
            if sim.furniture.current().is_none() {
                left = true;
                break;
            }
        }

        assert!(left, "the single-play clip ended and the player left");
        assert_eq!(
            last_step,
            at_the_seat(&["MarkerEnd"]),
            "queued in the step that freed the player"
        );
    }

    #[test]
    fn the_furniture_animation_is_followed_by_phase_and_its_names_reach_the_drain_in_order() {
        let mut sim = animated_player();
        assert_eq!(sim.player_furniture_phase(), FurniturePhase::Inactive);
        sim.drain_player_raised_names();

        sim.begin_furniture_animation(&["furniture-keyword".to_owned()]);
        frames(&mut sim, 3.0);

        assert_eq!(sim.player_furniture_phase(), FurniturePhase::Ended);
        let names = sim.drain_player_raised_names();
        let after_the_start: Vec<&str> = names
            .iter()
            .map(String::as_str)
            .filter(|name| *name != "CullBone.PipboyBone")
            .collect();
        assert_eq!(
            after_the_start,
            [
                "idleChairSittingNoPerspectiveSwitch",
                "pipboyIdleRoot",
                "ReevaluateGraphState",
                "idleChairGetUp",
            ]
        );

        sim.end_furniture_animation();
        frames(&mut sim, 1.0);
        assert_eq!(sim.player_furniture_phase(), FurniturePhase::Inactive);
    }

    const SEAT: &str = "04A011:Fallout4.esm";

    /// A player seated in `SEAT`, its furniture graph entered by the event the graph declares.
    fn seated_player(animator: ActorAnimator) -> SimWorld {
        seated_player_in(spawned_at(flat_world(), SPAWN_AT), animator, None)
    }

    /// The player of `sim` seated in `SEAT` as `seated_player` does, after a teleport onto `at`
    /// first when given: the seat the furniture activation makes, with the world's props around it.
    fn seated_player_in(mut sim: SimWorld, animator: ActorAnimator, at: Option<Vec3>) -> SimWorld {
        sim.install_player_animation(Box::new(PlayerAnimation::new(
            Box::new(animator),
            HashMap::new(),
            original_settings(),
        )));
        tick(&mut sim, 2);
        if let Some(pos) = at {
            sim.apply(SimCommand::TeleportPlayer { pos });
        }
        sim.apply(SimCommand::SitInFurniture {
            reference: SEAT.to_owned(),
        });
        sim.begin_furniture_animation(&[]);
        sim
    }

    const ROOT_MOTION_YAWS: [f32; 3] = [0.0, 0.7, -2.0];
    /// Long enough for the test furniture clip (one second) to play out and the player to leave.
    const FURNITURE_CLIP_FRAMES_SECONDS: f32 = 1.5;
    /// What the warning about a body kept from the clip's path says, whatever the gap.
    const GAP_WARNING: &str = "game units short of where the clip";
    /// The warning prints the gap with two decimals.
    const LOGGED_GAP_ROUNDING: f32 = 0.01;

    fn seated_facing(animator: ActorAnimator, yaw: f32) -> SimWorld {
        let mut sim = seated_player(animator);
        hold(
            &mut sim,
            PlayerInput {
                yaw,
                ..PlayerInput::default()
            },
        );
        sim
    }

    fn horizontal(v: glam::Vec3) -> Vec2 {
        Vec2::new(v.x, v.z)
    }

    #[test]
    fn the_seats_clip_waits_for_pending_placement_before_moving_the_body() {
        let yaw = 0.7;
        let mut sim = seated_player_in(
            spawned_at(world_with(&[]), ELSEWHERE),
            test_animator(),
            Some(SEAT_POINT),
        );
        hold(
            &mut sim,
            PlayerInput {
                yaw,
                ..PlayerInput::default()
            },
        );
        let before: Vec<_> = sim
            .player_active_clip_states()
            .into_iter()
            .map(|clip| (clip.name, clip.time))
            .collect();
        sim.tick(FIXED_DT / 2.0);
        assert_eq!(sim.stats().steps_last_tick, 0);
        assert!(sim.player_debug().waiting_for_ground);
        let after: Vec<_> = sim
            .player_active_clip_states()
            .into_iter()
            .map(|clip| (clip.name, clip.time))
            .collect();
        assert_eq!(after, before);

        for _ in 0..(FURNITURE_SECONDS / FIXED_DT).round() as usize {
            sim.tick(FIXED_DT);
        }
        let table = Vec3::new(FURNITURE_TABLE_X, FURNITURE_TABLE_UP, FURNITURE_TABLE_Z);
        let asked =
            SEAT_POINT + Vec3::Y * player::CENTER_ABOVE_FEET + world_displacement(table, yaw);
        assert!(
            position(&sim).abs_diff_eq(asked, SAME_PLACE),
            "body {}, table asks {asked}",
            position(&sim)
        );
    }

    #[test]
    fn a_seated_player_is_moved_by_the_furniture_clips_table_turned_onto_the_view() {
        let table = Vec3::new(FURNITURE_TABLE_X, FURNITURE_TABLE_UP, FURNITURE_TABLE_Z);
        for yaw in ROOT_MOTION_YAWS {
            let mut sim = seated_facing(test_animator(), yaw);
            let start = position(&sim);

            frames(&mut sim, FURNITURE_CLIP_FRAMES_SECONDS);

            let moved = horizontal(position(&sim) - start);
            let asked = horizontal(world_displacement(table, yaw));
            assert!(
                moved.abs_diff_eq(asked, SAME_PLACE),
                "yaw {yaw}: moved {moved}, the table asks {asked}"
            );
        }
    }

    /// The greatest height the body reaches above where it started over `seconds`.
    fn peak_height_over(sim: &mut SimWorld, seconds: f32) -> f32 {
        let start = position(sim).y;
        (0..(seconds / FIXED_DT).round() as usize)
            .map(|_| {
                sim.tick(FIXED_DT);
                position(sim).y - start
            })
            .fold(f32::MIN, f32::max)
    }

    #[test]
    fn a_seated_player_is_lifted_by_the_up_column_of_the_furniture_clips_table() {
        let mut sim = seated_facing(test_animator(), 0.0);

        let peak = peak_height_over(&mut sim, FURNITURE_CLIP_FRAMES_SECONDS);

        assert!(
            (peak - FURNITURE_TABLE_UP).abs() < SAME_PLACE,
            "the body rose {peak}, the table lifts by {FURNITURE_TABLE_UP}"
        );
    }

    #[test]
    fn a_furniture_clip_without_a_table_moves_a_seated_player_nowhere() {
        let mut sim = seated_player(seat_test_animator());
        let start = position(&sim);

        frames(&mut sim, 1.0);
        request_the_exit(&mut sim);
        frames(&mut sim, 2.0);

        let moved = horizontal(position(&sim) - start);
        assert!(moved.length() < SAME_PLACE, "{moved}");
    }

    #[test]
    fn a_furniture_clip_asking_for_motion_moves_no_player_who_occupies_no_furniture_and_warns_once()
    {
        let mut sim = animated_player();
        let start = position(&sim);
        let log = SharedBuffer::default();
        let guard = log.capture("warn");

        sim.begin_furniture_animation(&[]);
        frames(&mut sim, FURNITURE_CLIP_FRAMES_SECONDS);
        drop(guard);

        let moved = position(&sim) - start;
        assert!(moved.length() < SAME_PLACE, "{moved}");
        let warnings = log.drain();
        assert_eq!(
            warnings.matches("occupies no furniture").count(),
            1,
            "{warnings}"
        );
    }

    /// What a watched clip did: the warnings it logged and, for the first about the path, the line,
    /// the clip time and the position of that tick.
    struct Watched {
        start: Vec3,
        peak_height: f32,
        warnings: String,
        first_gap_warning: Option<(String, f32, Vec3)>,
    }

    fn watch_the_clip(sim: &mut SimWorld) -> Watched {
        let start = position(sim);
        let log = SharedBuffer::default();
        let guard = log.capture("warn");
        let mut watched = Watched {
            start,
            peak_height: 0.0,
            warnings: String::new(),
            first_gap_warning: None,
        };
        for _ in 0..(FURNITURE_CLIP_FRAMES_SECONDS / FIXED_DT).round() as usize {
            sim.tick(FIXED_DT);
            watched.peak_height = watched.peak_height.max(position(sim).y - start.y);
            let lines = log.drain();
            if watched.first_gap_warning.is_none() && lines.contains(GAP_WARNING) {
                watched.first_gap_warning =
                    Some((lines.clone(), furniture_clip_time(sim), position(sim)));
            }
            watched.warnings.push_str(&lines);
        }
        drop(guard);
        watched
    }

    /// Asserts that the first warning about the path names the gap between what the table asked
    /// by the time of its tick and where the body was then.
    fn assert_the_gap_named_is_the_gap_kept(watched: &Watched, table: Vec3) {
        assert_eq!(
            watched.warnings.matches(GAP_WARNING).count(),
            1,
            "{}",
            watched.warnings
        );
        let (line, clip_time, position_then) =
            watched.first_gap_warning.clone().expect("the warning came");
        let asked_by_then = world_displacement(table * (clip_time / FURNITURE_SECONDS), 0.0);
        let kept_short = (asked_by_then - (position_then - watched.start)).length();
        assert!(
            (logged_gap(&line) - kept_short * UNITS_FROM_ENGINE).abs() <= LOGGED_GAP_ROUNDING,
            "the warning names a gap that is not what the clip asked and the body did not do \
             ({kept_short} engine units kept short at clip time {clip_time}): {line}"
        );
    }

    /// An animated player facing a wall that stands in the way of the furniture clip's table.
    fn player_before_a_wall() -> SimWorld {
        let wall = prop_box(
            "meshes\\wall.glb",
            SPAWN_AT + glam::Vec3::new(1.5, 0.0, 0.0),
            glam::Vec3::new(0.5, 6.0, 6.0),
        );
        let mut sim = spawned_at(world_with(&[wall]), SPAWN_AT);
        sim.install_player_animation(Box::new(test_animation(HashMap::new())));
        tick(&mut sim, 2);
        sim
    }

    /// Sits the player in `SEAT` and starts the test furniture clip, the view at yaw 0.
    fn sit_and_play_the_furniture_clip(sim: &mut SimWorld) {
        sim.apply(SimCommand::SitInFurniture {
            reference: SEAT.to_owned(),
        });
        sim.begin_furniture_animation(&[]);
        hold(sim, PlayerInput::default());
    }

    #[test]
    fn a_wall_in_the_way_of_the_clip_stops_the_body_and_warns_once_with_the_gap() {
        let mut sim = player_before_a_wall();
        sit_and_play_the_furniture_clip(&mut sim);

        let watched = watch_the_clip(&mut sim);

        let table = Vec3::new(FURNITURE_TABLE_X, FURNITURE_TABLE_UP, FURNITURE_TABLE_Z);
        let asked = horizontal(world_displacement(table, 0.0));
        let moved = horizontal(position(&sim) - watched.start);
        assert!(
            moved.x < asked.x - 1.0,
            "the wall stops the body short of {asked}: moved {moved}"
        );
        assert_the_gap_named_is_the_gap_kept(&watched, table);
        assert!(
            watched.warnings.contains(&format!(
                ": touched [\"{}\"]",
                crate::sim::test_world::prop_ref_key(0)
            )),
            "{}",
            watched.warnings
        );
    }

    #[test]
    fn collider_names_deduplicate_references_and_name_unattributed_colliders() {
        let sim = player_before_a_wall();
        let reference = crate::sim::test_world::prop_ref_key(0);
        let colliders = &sim.physics.world.colliders;
        let wall = colliders
            .iter()
            .find(|(_, c)| sim.physics.ref_id_of(c.user_data).as_deref() == Some(&reference))
            .expect("the wall collider")
            .0;
        let unknown = colliders
            .iter()
            .find(|(_, c)| sim.physics.ref_id_of(c.user_data).is_none())
            .expect("an unattributed collider")
            .0;
        assert_eq!(
            player::collider_names(&sim.physics, &[wall, wall, unknown, unknown]),
            [reference, "unattributed".to_owned()]
        );
    }

    /// How much room the test ceiling leaves above the head: less than the table's lift.
    const ROOM_UNDER_THE_CEILING: f32 = 0.2;
    const HEAD_ABOVE_CENTER: f32 = player::HALF_CYLINDER + player::RADIUS;

    #[test]
    fn a_ceiling_in_the_way_of_the_lift_stops_the_body_and_warns_once_with_the_gap() {
        let head = position(&seated_player(test_animator())).y + HEAD_ABOVE_CENTER;
        let ceiling = prop_box(
            "meshes\\ceiling.glb",
            Vec3::new(SPAWN_AT.x, head + ROOM_UNDER_THE_CEILING + 0.5, SPAWN_AT.z),
            Vec3::new(6.0, 0.5, 6.0),
        );
        let mut sim = seated_player_in(
            spawned_at(world_with(&[ceiling]), SPAWN_AT),
            test_animator(),
            None,
        );
        hold(&mut sim, PlayerInput::default());

        let watched = watch_the_clip(&mut sim);

        assert!(
            watched.peak_height < ROOM_UNDER_THE_CEILING,
            "the ceiling stops the lift at the room above the head, {ROOM_UNDER_THE_CEILING}: \
             the body rose {}",
            watched.peak_height
        );
        let table = Vec3::new(FURNITURE_TABLE_X, FURNITURE_TABLE_UP, FURNITURE_TABLE_Z);
        assert_the_gap_named_is_the_gap_kept(&watched, table);
    }

    /// The clip time of the test furniture's clip.
    fn furniture_clip_time(sim: &SimWorld) -> f32 {
        sim.player_active_clip_states()
            .iter()
            .find(|clip| clip.name.as_deref() == Some("Furniture"))
            .expect("the furniture clip plays")
            .time
    }

    /// The gap in game units a gap warning names.
    fn logged_gap(line: &str) -> f32 {
        let after = line
            .split("the player is ")
            .nth(1)
            .expect("the warning's start");
        after
            .split(" game units short")
            .next()
            .and_then(|gap| gap.parse().ok())
            .unwrap_or_else(|| panic!("no gap in the warning: {line}"))
    }

    #[test]
    fn a_wall_that_blocks_the_clip_of_every_stay_is_warned_of_in_every_stay() {
        let mut sim = player_before_a_wall();
        let log = SharedBuffer::default();
        let guard = log.capture("warn");

        let mut warnings_per_stay = Vec::new();
        for _ in 0..2 {
            sit_and_play_the_furniture_clip(&mut sim);
            frames(&mut sim, FURNITURE_CLIP_FRAMES_SECONDS);
            assert_eq!(sim.player_furniture(), None, "the stay ended");
            warnings_per_stay.push(log.drain().matches(GAP_WARNING).count());
        }
        drop(guard);

        assert_eq!(warnings_per_stay, [1, 1]);
    }

    #[test]
    fn a_seated_player_is_moved_by_the_clips_table_while_the_pip_boy_pauses_the_world() {
        let yaw = 0.7;
        let mut sim = seated_facing(test_animator(), yaw);
        let start = position(&sim);

        frames(&mut sim, 0.1);
        assert_eq!(sim.player_furniture_phase(), FurniturePhase::Playing);
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        assert!(sim.world_paused());
        frames(&mut sim, FURNITURE_CLIP_FRAMES_SECONDS);

        let table = Vec3::new(FURNITURE_TABLE_X, FURNITURE_TABLE_UP, FURNITURE_TABLE_Z);
        let moved = horizontal(position(&sim) - start);
        let asked = horizontal(world_displacement(table, yaw));
        assert!(
            moved.abs_diff_eq(asked, SAME_PLACE),
            "moved {moved}, the table asks {asked}"
        );
    }

    #[test]
    fn the_physics_mirror_of_the_player_follows_each_move_of_the_clip_within_the_frame() {
        let mut sim = seated_facing(test_animator(), 0.7);
        let start = position(&sim);

        for _ in 0..(FURNITURE_CLIP_FRAMES_SECONDS / FIXED_DT).round() as usize {
            sim.tick(FIXED_DT);

            let mirror = player_mirror_target(&sim.physics).expect("the player has a mirror");
            assert!(
                mirror.abs_diff_eq(position(&sim), SAME_PLACE),
                "the mirror aims at {mirror}, the player stands at {}",
                position(&sim)
            );
        }

        assert!(
            horizontal(position(&sim) - start).length() > 1.0,
            "the clip moved the player"
        );
    }

    #[test]
    fn a_body_the_clip_pushes_the_player_into_is_reported_as_run_into() {
        let hold_width = crate::sim::player::PLAYER_SHAPE.radius()
            + crate::sim::player::WALKING_LIMITS.offset
            + NPC_SHAPE.radius();
        let body_feet = glam::Vec3::new(SPAWN_AT.x + hold_width + 1.0, 0.0, SPAWN_AT.z);
        let mut sim = flat_world();
        sim.set_solid_npc_bodies(true);
        sim.spawn_npc_body(
            NPC_BODY,
            body_feet,
            0.0,
            NPC_SHAPE,
            crate::sim::player::WALKING_LIMITS,
        );
        let mut sim = spawned_at(sim, SPAWN_AT);
        sim.install_player_animation(Box::new(test_animation(HashMap::new())));
        tick(&mut sim, 5);
        sit_and_play_the_furniture_clip(&mut sim);

        frames(&mut sim, FURNITURE_CLIP_FRAMES_SECONDS);

        let contacts = sim.drain_player_contacts();
        assert!(
            contacts.iter().any(|contact| contact.body == NPC_BODY),
            "{contacts:?}"
        );
    }

    /// Shorter than a fixed step and not a divisor of it: some frames run a fixed step and some
    /// none, and the leftover time the eye interpolates over changes from frame to frame.
    const SHORT_FRAME_SECONDS: f32 = 0.63 * FIXED_DT;
    /// The clip times at either end of the clip, where its frames are left out: the first frames
    /// before the clip plays and the last before the player leaves.
    const CLIP_END_MARGIN_SECONDS: f32 = 0.05;
    const MIN_FRAMES_PER_STRETCH: usize = 10;
    const READ_TOLERANCE: f32 = 1.0e-3;

    /// One drawn frame of a stay on the two-speed clip, with what the sim's readers of the step
    /// velocity could see at its end.
    struct StayFrame {
        clip_time: f32,
        fixed_steps: u32,
        body: glam::Vec3,
        drawn_eye: glam::Vec3,
        /// How far past the eye at the body the next fixed step aims the eye
        /// (`eye_after_next_step`).
        next_step_aim: glam::Vec3,
        /// The velocity the animation step of a frame without a fixed step reads from the player.
        seen_velocity: Vec2,
        /// What the sim's readers take for the travel of the last fixed step: `pos - prev_pos`.
        step_travel: glam::Vec3,
    }

    /// A stay of a seated player on the furniture clip.
    struct Stay {
        start: glam::Vec3,
        /// The eye minus the body before the clip moved anything.
        eye_over_body_at_rest: glam::Vec3,
        frames: Vec<StayFrame>,
    }

    /// The start of a stay at `yaw` on the two-speed clip, and its frames of
    /// `SHORT_FRAME_SECONDS` while the clip plays.
    fn stay_on_the_two_speed_clip(yaw: f32) -> (glam::Vec3, Vec<StayFrame>) {
        let stay = stay_of(seated_facing(two_speed_test_animator(), yaw), yaw);
        (stay.start, stay.frames)
    }

    /// The frames of `SHORT_FRAME_SECONDS` of the seated player of `sim`, whose view looks along
    /// `yaw`, while the furniture clip plays.
    fn stay_of(mut sim: SimWorld, yaw: f32) -> Stay {
        let start = position(&sim);
        let eye_over_body_at_rest = sim.player_eye().expect("the player is placed") - start;
        let mut stay = Vec::new();
        for _ in 0..(FURNITURE_CLIP_FRAMES_SECONDS / SHORT_FRAME_SECONDS) as usize {
            if sim.player_furniture().is_none() {
                break;
            }
            sim.tick(SHORT_FRAME_SECONDS);
            let fixed_steps = sim.stats().steps_last_tick;
            let Some(clip) = sim
                .player_active_clip_states()
                .into_iter()
                .find(|clip| clip.name.as_deref() == Some("Furniture"))
            else {
                continue;
            };
            stay.push(StayFrame {
                clip_time: clip.time,
                fixed_steps,
                body: position(&sim),
                drawn_eye: sim.player_eye().expect("the player is placed"),
                next_step_aim: sim.player.eye_after_next_step(FIXED_DT) - sim.player.eye(),
                seen_velocity: observe(&sim.player, yaw, false, false, &sim.pipboy, false).velocity,
                step_travel: sim.player.pos - sim.player.prev_pos,
            });
        }
        Stay {
            start,
            eye_over_body_at_rest,
            frames: stay,
        }
    }

    fn is_mid_stay(frame: &StayFrame) -> bool {
        (CLIP_END_MARGIN_SECONDS..=FURNITURE_SECONDS - CLIP_END_MARGIN_SECONDS)
            .contains(&frame.clip_time)
    }

    fn mid_stay(stay: &[StayFrame]) -> impl Iterator<Item = &StayFrame> {
        stay.iter().filter(|frame| is_mid_stay(frame))
    }

    /// Every frame of the stretch that `in_stretch` picks draws the eye over the body of that frame.
    fn assert_the_drawn_eye_stands_over_the_body(in_stretch: impl Fn(&StayFrame) -> bool) {
        let (_, stay) = stay_on_the_two_speed_clip(0.7);
        let frames: Vec<_> = mid_stay(&stay).filter(|frame| in_stretch(frame)).collect();

        assert!(
            frames.len() >= MIN_FRAMES_PER_STRETCH,
            "only {} frames",
            frames.len()
        );
        let mut worst_lag = (0.0, 0.0);
        for frame in frames {
            let lag = (horizontal(frame.drawn_eye) - horizontal(frame.body)).length();
            if lag > worst_lag.0 {
                worst_lag = (lag, frame.clip_time);
            }
        }
        assert!(
            worst_lag.0 <= READ_TOLERANCE,
            "the drawn eye trails the body of its frame by up to {} engine units (at clip time {})",
            worst_lag.0,
            worst_lag.1
        );
    }

    #[test]
    fn the_body_of_a_seated_player_stands_where_the_table_puts_it_in_every_frame_of_the_stay() {
        let yaw = 0.7;
        let table = two_speed_table();
        let (start, stay) = stay_on_the_two_speed_clip(yaw);

        let off_the_table: Vec<_> = mid_stay(&stay)
            .filter_map(|frame| {
                let table_puts_the_body_at = horizontal(start)
                    + horizontal(world_displacement(table.at(frame.clip_time), yaw));
                let miss = horizontal(frame.body) - table_puts_the_body_at;
                (miss.length() > READ_TOLERANCE).then_some((
                    frame.clip_time,
                    miss,
                    frame.body.y - start.y,
                ))
            })
            .collect();

        assert!(
            off_the_table.is_empty(),
            "the body is off the table's path in {} frames (clip time, miss, rise); the first \
             five: {:?}",
            off_the_table.len(),
            &off_the_table[..off_the_table.len().min(5)]
        );
    }

    #[test]
    fn the_drawn_eye_of_a_frame_stands_over_the_body_of_that_frame_at_a_slow_stretch_of_the_table()
    {
        assert_the_drawn_eye_stands_over_the_body(|frame| {
            frame.clip_time <= TWO_SPEED_TABLE_SLOW_SECONDS
        });
    }

    #[test]
    fn the_drawn_eye_of_a_frame_stands_over_the_body_of_that_frame_at_a_fast_stretch_of_the_table()
    {
        assert_the_drawn_eye_stands_over_the_body(|frame| {
            frame.clip_time >= TWO_SPEED_TABLE_SLOW_SECONDS + CLIP_END_MARGIN_SECONDS
        });
    }

    /// A stay whose mid-stay frames include some that ran a fixed step and some that ran none, and
    /// in which the clip moved the body.
    fn moving_stay_with_and_without_fixed_steps() -> Vec<StayFrame> {
        let (start, stay) = stay_on_the_two_speed_clip(0.7);
        let frames: Vec<_> = stay.into_iter().filter(is_mid_stay).collect();
        assert!(frames.iter().any(|frame| frame.fixed_steps > 0));
        assert!(frames.iter().any(|frame| frame.fixed_steps == 0));
        let last = frames.last().expect("the stay has frames");
        assert!(
            horizontal(last.body - start).length() > 1.0,
            "the clip did not move the body"
        );
        frames
    }

    /// The clip's move is no travel of the player's own step, which the carry drive reads.
    #[test]
    fn the_aim_of_the_next_fixed_step_stays_at_the_eye_while_the_clip_moves_the_body() {
        for frame in moving_stay_with_and_without_fixed_steps() {
            assert!(
                frame
                    .next_step_aim
                    .abs_diff_eq(glam::Vec3::ZERO, READ_TOLERANCE),
                "at clip time {}: aims {} ahead of the eye",
                frame.clip_time,
                frame.next_step_aim
            );
        }
    }

    /// The clip's move is no velocity of the player, which the animation reads on a frame without
    /// a fixed step.
    #[test]
    fn the_animation_reads_no_velocity_from_the_root_motion_of_the_clip() {
        for frame in moving_stay_with_and_without_fixed_steps() {
            assert!(
                frame.seen_velocity.abs_diff_eq(Vec2::ZERO, READ_TOLERANCE),
                "at clip time {}: reads the velocity {}",
                frame.clip_time,
                frame.seen_velocity
            );
        }
    }

    /// Every frame in the middle of the stay draws the eye where it stands over the body before
    /// the clip moves anything, in all three axes.
    fn assert_the_drawn_eye_stays_over_the_body_in_3d(stay: &Stay) {
        let frames: Vec<_> = mid_stay(&stay.frames).collect();
        assert!(
            frames.len() >= MIN_FRAMES_PER_STRETCH,
            "only {} frames",
            frames.len()
        );
        let off_the_body: Vec<_> = frames
            .iter()
            .filter_map(|frame| {
                let drift = frame.drawn_eye - frame.body - stay.eye_over_body_at_rest;
                (drift.length() > READ_TOLERANCE).then_some((frame.clip_time, drift))
            })
            .collect();
        assert!(
            off_the_body.is_empty(),
            "the drawn eye leaves its place over the body in {} frames (clip time, drift); the \
             first five: {:?}",
            off_the_body.len(),
            &off_the_body[..off_the_body.len().min(5)]
        );
    }

    /// A frame that ran no fixed step leaves the travel of the last step as it was, whatever the
    /// clip moved.
    fn assert_the_clip_leaves_the_travel_of_the_last_step_alone(stay: &Stay) {
        let left_alone: Vec<_> = stay
            .frames
            .windows(2)
            .filter(|pair| pair[1].fixed_steps == 0)
            .filter(|pair| {
                !pair[1]
                    .step_travel
                    .abs_diff_eq(pair[0].step_travel, READ_TOLERANCE)
            })
            .map(|pair| (pair[1].clip_time, pair[0].step_travel, pair[1].step_travel))
            .collect();
        assert!(
            left_alone.is_empty(),
            "frames without a fixed step changed the travel of the last step in {} cases (clip \
             time, travel before, after); the first five: {:?}",
            left_alone.len(),
            &left_alone[..left_alone.len().min(5)]
        );
    }

    #[test]
    fn the_drawn_eye_rises_with_the_body_when_the_clips_table_lifts_it() {
        let yaw = 0.7;
        let stay = stay_of(seated_facing(test_animator(), yaw), yaw);

        let rise = stay
            .frames
            .iter()
            .map(|frame| frame.body.y - stay.start.y)
            .fold(0.0, f32::max);
        assert!(
            rise > FURNITURE_TABLE_UP / 2.0,
            "the clip lifted the body by {rise}, its table by {FURNITURE_TABLE_UP}"
        );
        assert_the_drawn_eye_stays_over_the_body_in_3d(&stay);
        assert_the_clip_leaves_the_travel_of_the_last_step_alone(&stay);
    }

    #[test]
    fn the_drawn_eye_stays_over_the_body_when_a_wall_cuts_the_clips_move_short() {
        let mut sim = player_before_a_wall();
        sit_and_play_the_furniture_clip(&mut sim);
        let stay = stay_of(sim, 0.0);

        let table = Vec3::new(FURNITURE_TABLE_X, FURNITURE_TABLE_UP, FURNITURE_TABLE_Z);
        let asked = horizontal(world_displacement(table, 0.0));
        let moved = horizontal(stay.frames.last().expect("the stay has frames").body - stay.start);
        assert!(
            moved.x < asked.x - 1.0,
            "the wall stops the body short of {asked}: moved {moved}"
        );
        assert_the_drawn_eye_stays_over_the_body_in_3d(&stay);
        assert_the_clip_leaves_the_travel_of_the_last_step_alone(&stay);
    }

    #[test]
    fn a_player_walking_while_seated_keeps_the_travel_of_the_last_step_when_the_clip_moves_the_body()
     {
        let yaw = 0.7;
        let mut sim = seated_facing(two_speed_test_animator(), yaw);
        hold(&mut sim, running(yaw));
        let stay = stay_of(sim, yaw);

        assert!(stay.frames.iter().any(|frame| frame.fixed_steps == 0));
        let without_travel: Vec<_> = mid_stay(&stay.frames)
            .filter(|frame| horizontal(frame.step_travel).length() <= READ_TOLERANCE)
            .map(|frame| frame.clip_time)
            .collect();
        assert!(
            without_travel.is_empty(),
            "the clip's move erased the travel of the player's own step in {} frames; the first \
             five, by clip time: {:?}",
            without_travel.len(),
            &without_travel[..without_travel.len().min(5)]
        );
        assert_the_clip_leaves_the_travel_of_the_last_step_alone(&stay);
    }

    /// A player seated in `SEAT`, which has no collision, at a point a foreign wall reaches into.
    fn seated_in_a_foreign_wall(animator: ActorAnimator) -> SimWorld {
        let world = spawned_at(world_with(&[overlapping_the_seat(), far_away()]), ELSEWHERE);
        seated_player_in(world, animator, Some(SEAT_POINT))
    }

    fn assert_pushed_out_of_the_foreign_wall_and_at_rest(sim: &mut SimWorld) {
        tick(sim, SETTLE_TICKS);
        let first = position(sim);
        tick(sim, SETTLE_TICKS);
        assert!(
            position(sim).distance(first) <= SAME_PLACE,
            "{first} then {}",
            position(sim)
        );
        assert!(
            position(sim).x < SEAT_POINT.x - OVERLAP + SAME_PLACE,
            "{}",
            position(sim)
        );
    }

    fn player_in_the_looping_seat() -> SimWorld {
        let mut sim = seated_player(seat_test_animator());
        frames(&mut sim, 1.0);
        sim
    }

    fn request_the_exit(sim: &mut SimWorld) {
        sim.send_furniture_event(FURNITURE_EXIT_REQUEST);
        sim.apply(SimCommand::BeginFurnitureExit);
    }

    const SEAT_VIEW_YAW: f32 = 0.7;
    const VIEW_TURN: f32 = 1.5;
    const VIEW_PITCH: f32 = 0.3;
    const MIN_MOVING_STEPS: usize = 10;
    const MOVING_STEP: f32 = 1.0e-5;
    const SAME_HEADING: f32 = 1.0e-3;
    /// Long enough for the exit clip of the moving-exit seat to play out and the player to leave.
    const EXIT_RUN_SECONDS: f32 = 1.5 * FURNITURE_EXIT_SECONDS;

    fn looking(yaw: f32) -> PlayerInput {
        PlayerInput {
            yaw,
            pitch: VIEW_PITCH,
            ..PlayerInput::default()
        }
    }

    fn exit_table() -> Vec3 {
        Vec3::new(FURNITURE_TABLE_X, FURNITURE_TABLE_UP, FURNITURE_TABLE_Z)
    }

    fn sit_in_the_moving_exit_seat(sim: &mut SimWorld, yaw: f32) {
        sim.apply(SimCommand::SitInFurniture {
            reference: SEAT.to_owned(),
        });
        sim.begin_furniture_animation(&[]);
        hold(sim, looking(yaw));
        frames(sim, 1.0);
    }

    /// A player seated in the looping seat whose exit clip moves the body, the view at `yaw`.
    fn seated_in_the_moving_exit_seat(yaw: f32) -> SimWorld {
        let mut sim = seated_player(seat_with_a_moving_exit_test_animator());
        hold(&mut sim, looking(yaw));
        frames(&mut sim, 1.0);
        sim
    }

    /// The horizontal step of the body in every tick of the next `seconds`; `before_tick` runs
    /// before the tick it is given the number of.
    fn steps_of_the_next(
        seconds: f32,
        sim: &mut SimWorld,
        mut before_tick: impl FnMut(&mut SimWorld, usize),
    ) -> Vec<Vec2> {
        let mut previous = position(sim);
        (0..(seconds / FIXED_DT).round() as usize)
            .map(|tick| {
                before_tick(sim, tick);
                sim.tick(FIXED_DT);
                let at = position(sim);
                let step = horizontal(at - previous);
                previous = at;
                step
            })
            .collect()
    }

    fn heading_of(step: Vec2) -> f32 {
        step.y.atan2(step.x)
    }

    fn moving(steps: &[Vec2]) -> impl Iterator<Item = (usize, Vec2)> + '_ {
        steps
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, step)| step.length() > MOVING_STEP)
    }

    /// Every moving step of `steps` heads where the exit table turned onto `yaw` points.
    fn assert_the_exit_heads_along_the_table_at(steps: &[Vec2], yaw: f32) {
        let expected = heading_of(horizontal(world_displacement(exit_table(), yaw)));
        let off: Vec<(usize, f32)> = moving(steps)
            .map(|(tick, step)| {
                let turn = heading_of(step) - expected;
                let wrapped = (turn + PI).rem_euclid(TAU) - PI;
                (tick, wrapped)
            })
            .filter(|(_, turn)| turn.abs() > SAME_HEADING)
            .collect();

        assert!(
            moving(steps).count() >= MIN_MOVING_STEPS,
            "the exit clip moved the body in {} ticks",
            moving(steps).count()
        );
        assert!(
            off.is_empty(),
            "{} moving steps head off the table's direction at yaw {yaw} (tick, turn from it in \
             radians); the first five: {:?}",
            off.len(),
            &off[..off.len().min(5)]
        );
    }

    #[test]
    fn a_view_turned_after_the_exit_request_does_not_bend_the_path_of_the_seated_body() {
        let (before, after) = (SEAT_VIEW_YAW, SEAT_VIEW_YAW + VIEW_TURN);
        assert_ne!(before, 0.0);
        assert_ne!(before, VIEW_PITCH);
        let mut sim = seated_in_the_moving_exit_seat(before);
        request_the_exit(&mut sim);
        let turn_at = (FURNITURE_EXIT_SECONDS / 3.0 / FIXED_DT).round() as usize;

        let steps = steps_of_the_next(EXIT_RUN_SECONDS, &mut sim, |sim, tick| {
            if tick == turn_at {
                hold(sim, looking(after));
            }
        });

        assert!(
            moving(&steps[turn_at..]).count() >= MIN_MOVING_STEPS,
            "the exit clip moved the body in too few ticks after the view turned"
        );
        assert_the_exit_heads_along_the_table_at(&steps, before);
    }

    #[test]
    fn the_exit_takes_the_view_the_sim_held_when_the_request_was_applied() {
        let (at_the_request, after) = (SEAT_VIEW_YAW, SEAT_VIEW_YAW + VIEW_TURN);
        assert_ne!(at_the_request, 0.0);
        assert_ne!(at_the_request, VIEW_PITCH);
        let mut sim = seated_in_the_moving_exit_seat(0.2);
        hold(&mut sim, looking(at_the_request));
        request_the_exit(&mut sim);
        hold(&mut sim, looking(after));

        let steps = steps_of_the_next(EXIT_RUN_SECONDS, &mut sim, |_, _| {});

        assert_the_exit_heads_along_the_table_at(&steps, at_the_request);
    }

    #[test]
    fn the_exit_takes_the_view_applied_just_before_the_request() {
        let (earlier, just_before) = (SEAT_VIEW_YAW, SEAT_VIEW_YAW + VIEW_TURN);
        let mut sim = seated_in_the_moving_exit_seat(0.2);
        hold(&mut sim, looking(earlier));
        hold(&mut sim, looking(just_before));
        request_the_exit(&mut sim);

        let steps = steps_of_the_next(EXIT_RUN_SECONDS, &mut sim, |_, _| {});

        assert_the_exit_heads_along_the_table_at(&steps, just_before);
    }

    #[test]
    fn a_view_turned_while_seated_before_the_exit_request_sets_the_direction_of_the_exit() {
        let turned_while_seated = SEAT_VIEW_YAW + VIEW_TURN;
        let mut sim = seated_in_the_moving_exit_seat(SEAT_VIEW_YAW);
        hold(&mut sim, looking(turned_while_seated));
        frames(&mut sim, 0.3);
        request_the_exit(&mut sim);

        let steps = steps_of_the_next(EXIT_RUN_SECONDS, &mut sim, |_, _| {});

        assert_the_exit_heads_along_the_table_at(&steps, turned_while_seated);
    }

    #[test]
    fn a_view_turned_while_the_pip_boy_pauses_the_world_mid_exit_does_not_bend_the_path() {
        let (before, after) = (SEAT_VIEW_YAW, SEAT_VIEW_YAW + VIEW_TURN);
        let mut sim = seated_in_the_moving_exit_seat(before);
        request_the_exit(&mut sim);
        let turn_at = (FURNITURE_EXIT_SECONDS / 3.0 / FIXED_DT).round() as usize;

        let steps = steps_of_the_next(EXIT_RUN_SECONDS, &mut sim, |sim, tick| {
            if tick == turn_at {
                sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
                hold(sim, looking(after));
            }
        });

        assert!(
            moving(&steps[turn_at..]).count() >= MIN_MOVING_STEPS,
            "the exit clip moved the body in too few ticks after the Pip-Boy paused the world"
        );
        assert_the_exit_heads_along_the_table_at(&steps, before);
        assert!(sim.world_paused());
    }

    #[test]
    fn a_second_exit_request_does_not_replace_the_direction_of_the_first() {
        let (first, second) = (SEAT_VIEW_YAW, SEAT_VIEW_YAW + VIEW_TURN);
        let mut sim = seated_in_the_moving_exit_seat(0.2);
        hold(&mut sim, looking(first));
        request_the_exit(&mut sim);
        hold(&mut sim, looking(second));
        sim.apply(SimCommand::BeginFurnitureExit);

        let steps = steps_of_the_next(EXIT_RUN_SECONDS, &mut sim, |_, _| {});

        assert_the_exit_heads_along_the_table_at(&steps, first);
    }

    #[test]
    fn the_direction_of_the_next_exit_is_its_own() {
        let request_yaws = [SEAT_VIEW_YAW, -1.2, 2.2];
        let mut sim = seated_in_the_moving_exit_seat(request_yaws[0]);
        for (stay, yaw) in request_yaws.into_iter().enumerate() {
            if stay > 0 {
                sit_in_the_moving_exit_seat(&mut sim, yaw);
            }
            request_the_exit(&mut sim);
            let ended_by_the_command = stay == 1;
            let steps = steps_of_the_next(EXIT_RUN_SECONDS, &mut sim, |sim, tick| {
                if ended_by_the_command
                    && tick == (0.5 * FURNITURE_EXIT_SECONDS / FIXED_DT) as usize
                {
                    sim.apply(SimCommand::LeaveFurniture);
                    sim.end_furniture_animation();
                }
            });

            let own_direction = if ended_by_the_command {
                &steps[..(0.5 * FURNITURE_EXIT_SECONDS / FIXED_DT) as usize]
            } else {
                &steps[..]
            };
            assert_eq!(sim.player_furniture(), None, "the stay {stay} ended");
            assert_the_exit_heads_along_the_table_at(own_direction, yaw);
        }
    }

    /// What one tick of the leave showed: the phase, the occupancy and the names raised.
    struct LeaveTick {
        phase: FurniturePhase,
        occupied: bool,
        raised: Vec<String>,
    }

    /// Ticks for `seconds`, recording each tick.
    fn leave_ticks(sim: &mut SimWorld, seconds: f32) -> Vec<LeaveTick> {
        (0..(seconds / FIXED_DT).round() as usize)
            .map(|_| {
                sim.tick(FIXED_DT);
                LeaveTick {
                    phase: sim.player_furniture_phase(),
                    occupied: sim.player_furniture().is_some(),
                    raised: sim.drain_player_raised_names(),
                }
            })
            .collect()
    }

    fn first_free_tick(ticks: &[LeaveTick]) -> usize {
        ticks
            .iter()
            .position(|tick| !tick.occupied)
            .expect("the player never left")
    }

    #[test]
    fn the_step_that_sees_the_exit_clip_end_frees_the_leaving_player_and_the_slot_follows_next_step()
     {
        let mut sim = player_in_the_looping_seat();
        let seated_phase = sim.player_furniture_phase();
        request_the_exit(&mut sim);

        let ticks = leave_ticks(&mut sim, 2.0 * FURNITURE_EXIT_SECONDS);

        let leave = first_free_tick(&ticks);
        assert_eq!(seated_phase, FurniturePhase::Starting);
        assert!(
            ticks[..leave]
                .iter()
                .all(|tick| tick.phase != FurniturePhase::Ended),
            "a step saw the end and kept the player"
        );
        assert_eq!(ticks[leave].phase, FurniturePhase::Ended);
        assert_eq!(ticks[leave + 1].phase, FurniturePhase::Inactive);
        let left_after = (leave + 1) as f32 * FIXED_DT;
        assert!(
            (left_after - FURNITURE_EXIT_SECONDS).abs() <= 2.0 * FIXED_DT,
            "left {left_after} s after the request"
        );
    }

    #[test]
    fn the_furniture_graphs_deactivation_event_reaches_the_drain_in_the_step_after_the_leave_once()
    {
        let mut sim = player_in_the_looping_seat();
        sim.drain_player_raised_names();
        request_the_exit(&mut sim);

        let ticks = leave_ticks(&mut sim, 2.0 * FURNITURE_EXIT_SECONDS);

        let leave = first_free_tick(&ticks);
        let raised_at: Vec<usize> = ticks
            .iter()
            .enumerate()
            .flat_map(|(at, tick)| {
                tick.raised
                    .iter()
                    .filter(|name| *name == FURNITURE_DEACTIVATION_EVENT)
                    .map(move |_| at)
            })
            .collect();
        assert_eq!(raised_at, [leave + 1]);
    }

    #[test]
    fn a_looping_seat_without_an_exit_request_keeps_the_player_seated() {
        let mut sim = player_in_the_looping_seat();

        frames(&mut sim, 6.0 * TRANSITION_TIMEOUT_SECONDS);

        assert_eq!(
            sim.player_furniture().map(|occupied| occupied.phase),
            Some(SeatPhase::Seated)
        );
        assert_eq!(sim.player_furniture_phase(), FurniturePhase::Starting);
    }

    #[test]
    fn a_single_play_furniture_frees_the_seated_player_at_its_end_without_an_exit_request() {
        let mut sim = seated_player(test_animator());

        let log = SharedBuffer::default();
        let guard = log.capture("info");
        for _ in 0..(3.0 / FIXED_DT) as usize {
            sim.tick(FIXED_DT);
            if sim.player_furniture().is_none() {
                break;
            }
        }
        assert_eq!(sim.player_furniture(), None);
        assert_eq!(sim.player_furniture_phase(), FurniturePhase::Ended);
        let pos = sim.player.pos;
        sim.tick(FIXED_DT);
        drop(guard);
        let lines = log.drain();
        assert_eq!(lines.matches("the player leaves it").count(), 1, "{lines}");
        assert!(lines.contains(&format!("sim: the furniture animation of {SEAT} ended; the player leaves it, capsule centre {pos:.2}")), "{lines}");
        assert_eq!(sim.player_furniture_phase(), FurniturePhase::Inactive);
    }

    #[test]
    fn a_refused_furniture_at_the_swap_frees_the_player_with_a_warning() {
        let mut sim = seated_player(refused_furniture_test_animator());
        let log = SharedBuffer::default();
        let guard = log.capture("info");
        for _ in 0..10 {
            sim.tick(FIXED_DT);
            if sim.player_furniture().is_none() {
                break;
            }
        }
        let pos = sim.player.pos;
        drop(guard);

        assert_eq!(sim.player_furniture(), None);
        let warnings = log.drain();
        assert_eq!(
            warnings.matches("the player leaves it").count(),
            1,
            "{warnings}"
        );
        assert!(warnings.contains(&format!("sim: the furniture animation of {SEAT} failed; the player leaves it, capsule centre {pos:.2}")), "{warnings}");
    }

    fn release_warning() -> String {
        format!(
            "sim: the furniture exit of {SEAT} was asked for again while its animation never ended; the player leaves it"
        )
    }

    fn ask_for_the_exit_again(sim: &mut SimWorld) {
        sim.release_stalled_furniture_exit();
    }

    #[test]
    fn a_foreign_wall_pushes_the_player_out_after_the_exit_clip_ends() {
        let mut sim = seated_in_a_foreign_wall(seat_test_animator());
        frames(&mut sim, 1.0);
        request_the_exit(&mut sim);
        let ticks = leave_ticks(&mut sim, 2.0 * FURNITURE_EXIT_SECONDS);
        assert!(!ticks[ticks.len() - 1].occupied, "the player never left");

        assert_pushed_out_of_the_foreign_wall_and_at_rest(&mut sim);
    }

    #[test]
    fn a_foreign_wall_pushes_the_player_out_after_a_stalled_exit_is_released() {
        let mut sim = seated_in_a_foreign_wall(looping_exit_test_animator());
        frames(&mut sim, 1.0);
        request_the_exit(&mut sim);
        frames(&mut sim, 6.0 * TRANSITION_TIMEOUT_SECONDS);
        ask_for_the_exit_again(&mut sim);
        assert_eq!(sim.player_furniture(), None);

        assert_pushed_out_of_the_foreign_wall_and_at_rest(&mut sim);
    }

    #[test]
    fn the_first_request_of_a_never_ending_exit_leaves_the_player_leaving_unfreed_and_unwarned() {
        let mut sim = seated_player(looping_exit_test_animator());
        frames(&mut sim, 1.0);
        let log = SharedBuffer::default();
        let guard = log.capture("warn");

        request_the_exit(&mut sim);
        frames(&mut sim, 6.0 * TRANSITION_TIMEOUT_SECONDS);
        drop(guard);

        let occupied = sim.player_furniture().expect("the player was freed");
        assert_eq!(occupied.phase, SeatPhase::Leaving);
        assert_eq!(sim.player_furniture_phase(), FurniturePhase::Starting);
        let warnings = log.drain();
        assert!(!warnings.contains(&release_warning()), "{warnings}");
    }

    #[test]
    fn a_repeated_request_of_a_never_ending_exit_frees_the_player_with_one_warning() {
        let mut sim = seated_player(looping_exit_test_animator());
        frames(&mut sim, 1.0);
        request_the_exit(&mut sim);
        frames(&mut sim, TRANSITION_TIMEOUT_SECONDS);
        let log = SharedBuffer::default();
        let guard = log.capture("warn");

        ask_for_the_exit_again(&mut sim);
        let pos = sim.player.pos;
        frames(&mut sim, 1.0);
        drop(guard);

        assert_eq!(sim.player_furniture(), None);
        let warnings = log.drain();
        assert_eq!(
            warnings.matches("the player leaves it").count(),
            1,
            "{warnings}"
        );
        assert_eq!(
            warnings
                .matches(&format!("{}, capsule centre {pos:.2}", release_warning()))
                .count(),
            1,
            "{warnings}"
        );
    }

    #[test]
    fn a_repeated_request_while_the_exit_clip_plays_frees_nobody_and_writes_no_warning() {
        let mut sim = player_in_the_looping_seat();
        request_the_exit(&mut sim);
        frames(&mut sim, 0.1);
        let log = SharedBuffer::default();
        let guard = log.capture("warn");

        ask_for_the_exit_again(&mut sim);
        drop(guard);

        assert!(sim.player_furniture().is_some());
        let warnings = log.drain();
        assert!(!warnings.contains(&release_warning()), "{warnings}");
    }

    #[test]
    fn without_an_animation_there_is_no_furniture_phase() {
        let mut sim = spawned_at(flat_world(), SPAWN_AT);
        sim.begin_furniture_animation(&["furniture-keyword".to_owned()]);
        sim.end_furniture_animation();
        tick(&mut sim, 2);
        assert_eq!(sim.player_furniture_phase(), FurniturePhase::Inactive);
    }

    #[test]
    fn crouching_steps_in_the_sneak_gait() {
        let mut sim = animated_player();
        hold(
            &mut sim,
            PlayerInput {
                crouch: true,
                sprint: true,
                ..running(0.0)
            },
        );
        let (footsteps, _) = footsteps_and_sounds(&mut sim, 120);
        assert_ne!(footsteps, []);
        assert!(footsteps.iter().all(|event| event.gait == Gait::Sneak));
    }

    #[test]
    fn standing_still_and_pushing_against_a_wall_are_silent() {
        let mut sim = animated_player();
        assert_eq!(footsteps_and_sounds(&mut sim, 120), (vec![], vec![]));

        let wall = prop_box(
            "meshes\\wall.glb",
            glam::Vec3::new(215.0, 10.0, -100.0),
            glam::Vec3::new(5.0, 10.0, 50.0),
        );
        let mut sim = spawned_at(world_with(&[wall]), SPAWN_AT);
        sim.install_player_animation(Box::new(test_animation(HashMap::new())));
        hold(&mut sim, running(0.0));
        tick(&mut sim, 40);
        assert!(position(&sim).x > 205.0, "the player should be at the wall");
        sim.drain_footsteps();
        sim.drain_player_sounds();
        assert_eq!(footsteps_and_sounds(&mut sim, 120), (vec![], vec![]));
    }

    /// Makes the animation report `events` in the next step.
    fn report(sim: &mut SimWorld, events: impl IntoIterator<Item = ActorEvent>) {
        sim.player_animation.as_mut().unwrap().events.extend(events);
    }

    fn gaits(footsteps: &[FootstepEvent]) -> Vec<Gait> {
        footsteps.iter().map(|event| event.gait).collect()
    }

    #[test]
    fn sprinting_sounds_the_sprint_marks_as_sprint_steps_and_the_plain_marks_as_run_steps() {
        let mut sim = animated_player();
        hold(
            &mut sim,
            PlayerInput {
                sprint: true,
                ..PlayerInput::default()
            },
        );
        report(
            &mut sim,
            [
                ActorEvent::Foot(FootMark::SprintLeft),
                ActorEvent::Foot(FootMark::SprintRight),
                ActorEvent::Foot(FootMark::Left),
            ],
        );
        let (footsteps, _) = footsteps_and_sounds(&mut sim, 1);
        assert_eq!(
            tags(&footsteps),
            [
                FootTag::FootSprintLeft,
                FootTag::FootSprintRight,
                FootTag::FootLeft
            ]
        );
        assert_eq!(gaits(&footsteps), [Gait::Sprint, Gait::Sprint, Gait::Run]);
    }

    #[test]
    fn jump_marks_take_the_stance_of_the_moment_and_the_terrain_under_the_soles() {
        let mut sim = animated_player();
        hold(
            &mut sim,
            PlayerInput {
                sprint: true,
                ..PlayerInput::default()
            },
        );
        report(
            &mut sim,
            [
                ActorEvent::Foot(FootMark::JumpUp),
                ActorEvent::Foot(FootMark::JumpDown),
            ],
        );
        let (footsteps, _) = footsteps_and_sounds(&mut sim, 1);
        assert_eq!(tags(&footsteps), [FootTag::JumpUp, FootTag::JumpDown]);
        assert_eq!(gaits(&footsteps), [Gait::Sprint, Gait::Sprint]);
        assert!(
            footsteps
                .iter()
                .all(|event| matches!(event.surface, SurfaceMaterial::Terrain { .. }))
        );

        hold(&mut sim, PlayerInput::default());
        report(&mut sim, [ActorEvent::Foot(FootMark::JumpDown)]);
        let (footsteps, _) = footsteps_and_sounds(&mut sim, 1);
        assert_eq!(gaits(&footsteps), [Gait::Run]);
    }

    #[test]
    fn a_step_after_crouching_mid_cycle_is_a_sneak_step_and_after_standing_up_a_run_step() {
        let mut sim = animated_player();
        let mut step_after = |input: PlayerInput| {
            hold(&mut sim, input);
            tick(&mut sim, 2);
            sim.drain_footsteps();
            report(&mut sim, [ActorEvent::Foot(FootMark::Left)]);
            let (footsteps, _) = footsteps_and_sounds(&mut sim, 1);
            footsteps[0].gait
        };
        assert_eq!(step_after(PlayerInput::default()), Gait::Run);
        assert_eq!(
            step_after(PlayerInput {
                crouch: true,
                ..PlayerInput::default()
            }),
            Gait::Sneak
        );
        assert_eq!(step_after(PlayerInput::default()), Gait::Run);
    }

    #[test]
    fn marks_and_sounds_of_the_paused_world_are_routed_and_the_stance_is_not_the_held_sprint() {
        let mut sim = animated_player();
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        frames(&mut sim, 1.0);
        assert_eq!(sim.stats().steps_last_tick, 0, "the world is paused");
        hold(
            &mut sim,
            PlayerInput {
                sprint: true,
                ..PlayerInput::default()
            },
        );
        report(
            &mut sim,
            [
                ActorEvent::Foot(FootMark::JumpUp),
                ActorEvent::Sound("Clank".to_owned()),
                ActorEvent::PipboyLowered,
            ],
        );
        sim.tick(FIXED_DT);
        assert_eq!(sim.stats().steps_last_tick, 0, "the world is paused");
        let footsteps = sim.drain_footsteps();
        assert_eq!(tags(&footsteps), [FootTag::JumpUp]);
        assert_eq!(gaits(&footsteps), [Gait::Run]);
        assert_eq!(sim.drain_player_sounds(), ["Clank"]);
        assert_eq!(sim.drain_player_anim_events(), [ActorEvent::PipboyLowered]);
    }

    #[test]
    fn the_event_buffer_keeps_its_capacity_after_routing() {
        let mut sim = animated_player();
        report(
            &mut sim,
            std::iter::repeat_n(ActorEvent::Foot(FootMark::Left), 8),
        );
        let capacity = sim.player_animation.as_ref().unwrap().events.capacity();
        tick(&mut sim, 1);
        let events = &sim.player_animation.as_ref().unwrap().events;
        assert_eq!(events.as_slice(), []);
        assert!(events.capacity() >= capacity);
    }

    #[test]
    fn every_foot_mark_has_its_tag() {
        let marks = [
            (FootMark::Left, FootTag::FootLeft),
            (FootMark::Right, FootTag::FootRight),
            (FootMark::SprintLeft, FootTag::FootSprintLeft),
            (FootMark::SprintRight, FootTag::FootSprintRight),
            (FootMark::JumpUp, FootTag::JumpUp),
            (FootMark::JumpDown, FootTag::JumpDown),
        ];
        for (mark, tag) in marks {
            assert_eq!(foot_tag(mark), tag);
        }
    }

    #[test]
    fn the_gait_of_a_foot_mark_follows_its_mark_and_for_jumps_the_stance() {
        use FootTag::{FootLeft, FootRight, FootSprintLeft, FootSprintRight, JumpDown, JumpUp};
        let cases = [
            (FootLeft, false, false, Gait::Run),
            (FootRight, false, true, Gait::Run),
            (FootLeft, true, false, Gait::Sneak),
            (FootSprintLeft, false, true, Gait::Sprint),
            (FootSprintRight, false, false, Gait::Sprint),
            (JumpUp, false, false, Gait::Run),
            (JumpUp, false, true, Gait::Sprint),
            (JumpDown, true, false, Gait::Sneak),
            (JumpDown, false, true, Gait::Sprint),
        ];
        for (tag, sneaking, sprinting, gait) in cases {
            assert_eq!(gait_of(tag, sneaking, sprinting), gait, "{tag:?}");
        }
    }

    #[test]
    fn travel_direction_is_a_clockwise_fraction_of_a_turn_from_the_facing() {
        let yaw = 0.7_f32;
        let forward = Vec2::new(yaw.cos(), yaw.sin());
        let right = Vec2::new(-forward.y, forward.x);
        for (velocity, expected) in [
            (forward, 0.0),
            (right, 0.25),
            (-forward, 0.5),
            (-right, 0.75),
        ] {
            let direction = travel_direction(velocity * 30.0, yaw);
            assert!(
                (direction - expected).abs() < 1e-4,
                "{direction} vs {expected}"
            );
        }
        assert_eq!(travel_direction(Vec2::ZERO, yaw), 0.0);
    }

    /// Drawn frames around 60 Hz that run 0, 1, 0, 2, 0, 1, 2, 0, 1 and 2 fixed steps.
    const UNEVEN_FRAMES: [f32; 10] = [
        0.013, 0.021, 0.011, 0.024, 0.009, 0.019, 0.026, 0.008, 0.017, 0.022,
    ];

    /// The test graph's `fControllerXRaw` and `TurnDeltaSmoothedDamped` after each drawn frame of
    /// `frame_times` while the view turns right at a steady rate.
    fn steady_turn(frame_times: &[f32]) -> Vec<(f32, f32)> {
        const TURN_RATE: f32 = 0.5;
        let mut sim = animated_player();
        let mut yaw = 0.0;
        frame_times
            .iter()
            .map(|&frame_dt| {
                yaw += TURN_RATE * frame_dt;
                hold(
                    &mut sim,
                    PlayerInput {
                        yaw,
                        ..PlayerInput::default()
                    },
                );
                sim.tick(frame_dt);
                let variable = |name| sim.player_graph_variable(name).expect(name);
                (
                    variable("fControllerXRaw"),
                    variable("TurnDeltaSmoothedDamped"),
                )
            })
            .collect()
    }

    /// The test graph's look variables after a drawn frame.
    #[derive(Clone, Copy, Debug)]
    struct LookVariables {
        turn: f32,
        pitch: f32,
        damped_turn: f32,
    }

    /// Runs drawn frames of (seconds, view turn: yaw right and pitch up in radians) and returns
    /// the test graph's look variables after each.
    fn look_frames(frames: impl IntoIterator<Item = (f32, Vec2)>) -> Vec<LookVariables> {
        let mut sim = animated_player();
        let mut look = Vec2::ZERO;
        frames
            .into_iter()
            .map(|(frame_dt, turn)| {
                look += turn;
                hold(
                    &mut sim,
                    PlayerInput {
                        yaw: look.x,
                        pitch: look.y,
                        ..PlayerInput::default()
                    },
                );
                sim.tick(frame_dt);
                let variable = |name| sim.player_graph_variable(name).expect(name);
                LookVariables {
                    turn: variable("fControllerXRaw"),
                    pitch: variable("fControllerYRaw"),
                    damped_turn: variable("TurnDeltaSmoothedDamped"),
                }
            })
            .collect()
    }

    /// Logged in the original's graph: `fControllerXRaw` is 100 times a drawn frame's mouse counts
    /// over 20, whatever the frame's time. Every drawn frame steps the graph once with its own
    /// counts, also the frames that run no fixed step and those that run two.
    #[test]
    fn the_same_counts_in_frames_of_any_time_write_the_same_turn_and_step_the_damper_once_each() {
        let written = look_frames(
            UNEVEN_FRAMES
                .into_iter()
                .map(|frame_dt| (frame_dt, Vec2::new(yaw_of_counts(6.0), 0.0))),
        );
        for (frame, variables) in written.iter().enumerate() {
            assert!(
                (variables.turn - 30.0).abs() < 1e-3,
                "frame {frame}: {variables:?}"
            );
        }
        assert!(
            written
                .windows(2)
                .all(|pair| pair[1].damped_turn > pair[0].damped_turn),
            "the damped turn moves on in every frame: {written:?}"
        );
    }

    /// A view turning at a steady rate turns further in a longer frame, so the frame writes more.
    #[test]
    fn a_steady_turn_rate_writes_a_turn_in_proportion_to_each_frame_time() {
        const TURN_RATE: f32 = 0.5;
        let written = look_frames(
            UNEVEN_FRAMES
                .into_iter()
                .map(|frame_dt| (frame_dt, Vec2::new(TURN_RATE * frame_dt, 0.0))),
        );
        let per_second = TURN_RATE / yaw_of_counts(1.0) * 5.0;
        for (frame_dt, variables) in UNEVEN_FRAMES.into_iter().zip(&written) {
            let expected = per_second * frame_dt;
            assert!(expected < 100.0, "the frame must not clip: {expected}");
            assert!(
                (variables.turn - expected).abs() < 1e-3 * expected,
                "{frame_dt} s: {variables:?}, expected {expected}"
            );
        }
    }

    /// `fControllerXRaw` and `fControllerYRaw` as logged in the original's graph: 100 times the
    /// frame's counts over 20, clamped at ±100; right and up positive; a degree of yaw is 8.82
    /// counts, of pitch 15.75.
    #[test]
    fn the_controller_variables_are_five_per_count_up_to_100_right_and_up_positive() {
        let degrees = f32::to_radians;
        let cases = [
            (Vec2::new(yaw_of_counts(1.0), 0.0), (5.0, 0.0)),
            (Vec2::new(-yaw_of_counts(13.0), 0.0), (-65.0, 0.0)),
            (Vec2::new(yaw_of_counts(20.0), 0.0), (100.0, 0.0)),
            (Vec2::new(degrees(5.0), 0.0), (100.0, 0.0)),
            (Vec2::new(degrees(-5.0), 0.0), (-100.0, 0.0)),
            (Vec2::new(0.0, degrees(1.0)), (0.0, 78.74)),
            (Vec2::new(0.0, -pitch_of_counts(4.0)), (0.0, -20.0)),
            (Vec2::new(0.0, degrees(1.3)), (0.0, 100.0)),
            (Vec2::new(0.0, degrees(-1.3)), (0.0, -100.0)),
        ];
        let written = look_frames(cases.iter().map(|&(turn, _)| (1.0 / 40.0, turn)));
        for ((turn, (x, y)), variables) in cases.iter().zip(&written) {
            assert!(
                (variables.turn - x).abs() < 0.01 && (variables.pitch - y).abs() < 0.01,
                "{turn}: {variables:?}, expected {x} and {y}"
            );
        }
    }

    /// The vanilla trial T270 of the graph probe (`self-animation_turn-reading-3.md`): mouse
    /// counts of its input log in frames of the 25.7 ms the logged damper updates took. Every
    /// frame holds 47 counts or more, so the logged `fControllerXRaw` reads 100 throughout and
    /// `TurnDeltaSmoothedDamped` the logged values at the updates the log caught.
    #[test]
    fn the_counts_of_the_vanilla_trial_t270_write_its_logged_look_variables() {
        const FRAME_SECONDS: f32 = 0.0257;
        const COUNTS: [f32; 33] = [
            71.0, 48.0, 71.0, 48.0, 48.0, 71.0, 48.0, 47.0, 72.0, 48.0, 71.0, 48.0, 48.0, 71.0,
            48.0, 47.0, 72.0, 48.0, 71.0, 48.0, 48.0, 71.0, 48.0, 47.0, 72.0, 48.0, 47.0, 72.0,
            47.0, 48.0, 72.0, 47.0, 72.0,
        ];
        /// (update, logged `TurnDeltaSmoothedDamped`).
        const LOGGED: [(usize, f32); 10] = [
            (2, 19.598),
            (5, 46.297),
            (8, 67.889),
            (11, 84.888),
            (14, 97.854),
            (17, 107.361),
            (24, 119.156),
            (27, 120.945),
            (30, 121.388),
            (33, 120.834),
        ];
        let written = look_frames(
            COUNTS
                .into_iter()
                .map(|counts| (FRAME_SECONDS, Vec2::new(yaw_of_counts(counts), 0.0))),
        );
        for (frame, variables) in written.iter().enumerate() {
            assert_eq!(variables.turn, 100.0, "frame {frame}: {variables:?}");
        }
        for (update, logged) in LOGGED {
            let damped = written[update - 1].damped_turn;
            assert!(
                (damped - logged).abs() < 1e-3,
                "update {update}: {damped}, logged {logged}"
            );
        }
    }

    /// The look sway rises over the same number of frames at any frame rate in the original
    /// (hold-out capture, `self-animation_turn-reading-2.md` section 2: R22-30 / R22 = 1.30,
    /// against 1.33 for one update per frame and 1.00 for updates per second). The damper's own
    /// step response reaches 90 % at its 13th update and peaks at 1.21 times the input at its 30th.
    #[test]
    fn the_look_damper_reaches_90_percent_after_13_drawn_frames_and_peaks_at_frame_30_at_any_frame_rate()
     {
        for frame_dt in [0.024, 1.0 / 30.0] {
            let written = steady_turn(&[frame_dt; 60]);
            let share: Vec<f32> = written.iter().map(|(turn, damped)| damped / turn).collect();
            assert!(share[11] < 0.9, "{frame_dt} s frames: {share:?}");
            assert!(share[12] >= 0.9, "{frame_dt} s frames: {share:?}");
            let (peak_frame, peak) = share
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .expect("frames");
            assert_eq!(peak_frame + 1, 30, "{frame_dt} s frames: {share:?}");
            assert!((peak - 1.21).abs() < 0.01, "{frame_dt} s frames: {peak}");
        }
    }

    #[test]
    fn the_first_view_and_a_frame_without_time_measure_no_turn() {
        let mut motion = LookMotion::default();
        motion.observe(Vec2::new(1.0, 0.2), FIXED_DT);
        assert_eq!(
            (motion.turn, motion.rate),
            (Vec2::ZERO, Vec2::ZERO),
            "nothing to compare the first view with"
        );
        motion.observe(Vec2::new(1.1, 0.2), 0.0);
        assert_eq!(
            (motion.turn, motion.rate),
            (Vec2::ZERO, Vec2::ZERO),
            "no time, no turn"
        );
        motion.observe(Vec2::new(1.2, 0.1), 0.1);
        assert!(
            motion.turn.abs_diff_eq(Vec2::new(0.2, -0.1), 1e-5)
                && motion.rate.abs_diff_eq(Vec2::new(2.0, -1.0), 1e-4),
            "the turn of the frame without time counts towards the next: {motion:?}"
        );
    }

    #[test]
    fn the_sim_measures_the_turn_over_each_drawn_frame() {
        let mut sim = animated_player();
        for (frame, frame_dt) in UNEVEN_FRAMES.into_iter().enumerate() {
            hold(
                &mut sim,
                PlayerInput {
                    yaw: 0.5 * (frame + 1) as f32,
                    ..PlayerInput::default()
                },
            );
            sim.tick(frame_dt);
            let rate = sim.player_turn_rate().expect("animated player");
            if frame > 0 {
                assert!(
                    (rate - 0.5 / frame_dt).abs() < 1e-2,
                    "{rate} at frame {frame}"
                );
            }
        }
    }

    #[test]
    fn a_turn_across_the_wrap_point_is_the_short_way_round() {
        assert!((wrap_angle(0.1 - (TAU - 0.1)) - 0.2).abs() < 1e-5);
        assert!((wrap_angle(-0.3) + 0.3).abs() < 1e-6);
        assert!((wrap_angle(PI) - PI).abs() < 1e-6);
    }

    #[test]
    fn while_the_player_is_not_placed_the_pipboy_is_up_while_open() {
        let mut sim = flat_world();
        sim.install_player_animation(Box::new(test_animation(HashMap::new())));
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Up);
        sim.tick(FIXED_DT);
        assert_eq!(sim.stats().steps_last_tick, 0, "the world is paused");
        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Down);
    }

    #[test]
    fn a_later_raise_gets_the_whole_fallback_time_again() {
        let mut sim = pipboy_up();
        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        assert_eq!(frames(&mut sim, 1.0), [ActorEvent::PipboyLowered]);
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        sim.tick(FIXED_DT);
        assert_eq!(sim.pipboy_presence(), PipBoyPresence::Raising);
        let animation = sim.player_animation.as_deref_mut().unwrap();
        let events = animation.events.len();
        animation.follow_presence(events, RAISE_TIMEOUT_SECONDS - 2.0 * FIXED_DT);
        assert_eq!(
            animation.presence,
            PipBoyPresence::Raising,
            "the first raise's time does not count towards the second"
        );
    }

    /// The clip time of the test graph's idle clip.
    fn idle_clip_time(sim: &SimWorld) -> f32 {
        sim.player_active_clip_states()
            .iter()
            .find(|clip| clip.name.as_deref() == Some("Idle"))
            .expect("the idle clip plays")
            .time
    }

    /// Past the cap a frame moves the player by the time its fixed steps ran, so the animation
    /// advances by that time as well, not by the longer frame.
    #[test]
    fn a_frame_longer_than_the_fixed_steps_may_run_advances_the_animation_by_the_time_they_ran() {
        let mut sim = animated_player();
        let before = idle_clip_time(&sim);
        sim.tick(0.2);
        assert_eq!(sim.stats().steps_last_tick, MAX_SUBSTEPS_PER_TICK);
        let advanced = idle_clip_time(&sim) - before;
        let simulated = MAX_SUBSTEPS_PER_TICK as f32 * FIXED_DT;
        assert!(
            (advanced - simulated).abs() < 1e-4,
            "the animation advanced {advanced} s, the simulation {simulated} s"
        );
    }

    /// Footsteps the walk makes over `distance` units at frames of `frame_dt` seconds.
    fn footsteps_over_distance(frame_dt: f32, distance: f32) -> usize {
        let mut sim = animated_player();
        sim.drain_footsteps();
        let start = position(&sim);
        hold(&mut sim, running(0.0));
        let mut footsteps = 0;
        for _ in 0..10_000 {
            sim.tick(frame_dt);
            footsteps += sim.drain_footsteps().len();
            if position(&sim).distance(start) >= distance {
                return footsteps;
            }
        }
        panic!("the player did not walk {distance} units at frames of {frame_dt} s");
    }

    /// Below 15 fps the movement slows down; the feet must slow down with it, or they slide.
    #[test]
    fn footsteps_per_distance_stay_the_same_below_15_fps() {
        let distance = 120.0;
        let at_60_fps = footsteps_over_distance(1.0 / 60.0, distance);
        assert!(at_60_fps >= 4, "the walk makes {at_60_fps} footsteps");
        for frame_dt in [0.1, 0.2] {
            let slow = footsteps_over_distance(frame_dt, distance);
            assert!(
                slow.abs_diff(at_60_fps) <= 1,
                "{slow} footsteps at frames of {frame_dt} s, {at_60_fps} at 60 fps"
            );
        }
    }

    /// The graph's jump state, entered by the `jumpStart` the animation sends for a launch.
    fn jumping(sim: &SimWorld) -> bool {
        sim.player_active_states()
            .is_some_and(|states| states.iter().any(|state| &**state == "Jump"))
    }

    /// A launch in the first of a frame's two fixed steps must reach the graph as the launch in
    /// the second does; which of the two the jump falls on depends on when the key went down.
    #[test]
    fn a_jump_launched_in_any_fixed_step_of_a_frame_reaches_the_graph_in_that_frame() {
        for steps_before_the_key in [0, 1] {
            let mut sim = animated_player();
            tick(&mut sim, steps_before_the_key);
            hold(
                &mut sim,
                PlayerInput {
                    jump: true,
                    ..PlayerInput::default()
                },
            );
            let mut launch_frame = None;
            for frame in 0..10 {
                sim.tick(2.0 * FIXED_DT);
                if jumping(&sim) {
                    launch_frame = Some(frame);
                    break;
                }
            }
            let launch_frame = launch_frame.unwrap_or_else(|| {
                panic!(
                    "{steps_before_the_key} steps before the key: the jump never reached the graph"
                )
            });
            assert!(
                launch_frame <= 2,
                "{steps_before_the_key} steps before the key: the jump reached the graph in frame {launch_frame}"
            );
        }
    }

    /// The sprint widens the view only while the player sprints: the Pip-Boy session ends it at the
    /// open although the keys stay held, and it resumes once the arm is down and the keys are
    /// still held.
    #[test]
    fn the_sprint_widening_follows_the_player_acting_on_the_held_keys_through_the_pipboy() {
        let mut sim = animated_player();
        hold(
            &mut sim,
            PlayerInput {
                sprint: true,
                ..running(0.0)
            },
        );
        sim.tick(FIXED_DT);
        assert!(sim.player_sprints_forward());

        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        assert!(!sim.player_sprints_forward(), "the open stills the player");
        frames(&mut sim, 1.0);
        assert!(!sim.player_sprints_forward(), "the Pip-Boy is up");

        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        assert!(!sim.player_sprints_forward(), "the arm is not down yet");
        frames(&mut sim, 1.0);
        assert!(sim.player_sprints_forward(), "the keys are still held");
    }

    #[test]
    fn a_sprint_without_forward_movement_does_not_widen_the_view() {
        let mut sim = animated_player();
        hold(
            &mut sim,
            PlayerInput {
                sprint: true,
                ..PlayerInput::default()
            },
        );
        assert!(!sim.player_sprints_forward());
    }

    #[test]
    fn a_long_frame_steps_the_players_animation_by_four_fixed_steps() {
        let step = frame_step(0.3).expect("a frame with time steps the animation");

        assert!((step - 4.0 / 60.0).abs() < 1e-6, "stepped by {step} s");
    }
}
