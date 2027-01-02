//! Which graph fills the actor's swap slot (unarmed, a weapon's, the Pip-Boy's, a furniture's) and
//! the graph-driven transitions between them: a weapon is drawn and sheathed by its graph, the
//! Pip-Boy is raised and lowered by its graph, and only then does the slot change. A furniture's
//! graph takes the slot when asked and gives it back when the actor leaves.

use super::bindings::GraphBindings;
use super::furniture::{FurnitureEnd, FurniturePhase, FurnitureProgress};
use super::inputs::ActorCommand;
use super::outputs::{ActorEvent, WeaponStance};
use super::swap::StartOrder;
use crate::anim::behavior::Annotation;

/// Longest a graph-driven transition may take; past it the transition completes without the
/// graph's event, so a graph that never raises it cannot hold the slot forever. This limit is ours,
/// not derived from graph data.
pub(crate) const TRANSITION_TIMEOUT_SECONDS: f32 = 5.0;

/// What the animator does to the graph slot this tick.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum SlotAction {
    Swap(SwapRequest),
    /// An event for the graph in the slot, delivered this tick.
    Send(&'static str),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct SwapRequest {
    pub target: SwapTarget,
    /// What the draw state handover variable holds when the swap takes effect.
    pub draw_sync: DrawSync,
    /// Sent in the tick the swap takes effect, once the swapped-in graph runs and before the
    /// tick's pose is built. A furniture swap carries none: the animator derives the event that
    /// enters the furniture from the furniture graph it selects.
    pub then_send: Option<&'static str>,
    /// Where in that tick `then_send` reaches the new graph.
    pub start_order: StartOrder,
    pub fade: SwapFade,
}

/// How the graph in the slot gives way to the new one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum SwapFade {
    /// As the transition `then_send` takes in the new graph says; at once without an event.
    EntryTransition,
    /// Plays on and fades linearly into the new graph over the given seconds; zero switches at
    /// once.
    Linear(f32),
}

/// What the draw state handover variable (`iSyncWeaponDrawState`) is made to hold for a swap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DrawSync {
    /// Left as it is.
    Keep,
    /// Written, and kept written every tick afterwards.
    Write(i32),
    /// Put back to the initial value the graphs declare, and no longer written. The graph that
    /// swaps back in then starts in the state its own start state binding picks for that value,
    /// as when a graph without the variable (the Pip-Boy's) stood in between.
    Initial,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum SwapTarget {
    Unarmed,
    Weapon { keywords: Vec<String> },
    Pipboy,
    Furniture(FurnitureRequest),
}

/// A furniture with the keywords of its record (form keys). Its graph names the event that enters
/// it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct FurnitureRequest {
    pub keywords: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Unarmed,
    /// The weapon of this equip serial.
    Weapon(u64),
    Pipboy,
    Furniture,
}

/// What the loadout reads from the graphs after a tick.
pub(super) trait GraphState {
    /// The longest any active single-play clip still plays, in seconds; `None` without one.
    fn single_play_left(&self) -> Option<f32>;
    /// Whether the graphs are in a state they leave on the event `name`.
    fn in_state_left_on(&self, name: &str) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Steady,
    Drawing {
        elapsed: f32,
    },
    Sheathing {
        elapsed: f32,
    },
    /// The sheathe ended; the unarmed graph goes in next.
    Sheathed,
    /// The Pip-Boy was told to raise and has not reported it raised.
    Raising {
        elapsed: f32,
    },
    Lowering {
        elapsed: f32,
    },
    /// The Pip-Boy graph asked to leave; the graph it replaced goes back in next, blending in
    /// over `blend_seconds`.
    Lowered {
        blend_seconds: f32,
    },
}

#[derive(Clone, Debug)]
struct Weapon {
    /// Tells equips apart, also two equips of the same weapon.
    serial: u64,
    keywords: Vec<String>,
    /// False once its graph failed to swap in; it is not tried again.
    animatable: bool,
    equip_complete: bool,
}

#[derive(Debug)]
pub(super) struct Loadout {
    weapon: Option<Weapon>,
    drawn: bool,
    pipboy_wanted: bool,
    /// Seconds the Pip-Boy's lowering clip still plays, blending out, after its graph left the
    /// slot; the arm counts as down once it has played out.
    lowering_left: Option<f32>,
    /// False once the Pip-Boy graph failed to swap in; the Pip-Boy then raises and lowers at once.
    pipboy_available: bool,
    /// The furniture the actor was asked to use, until it is asked to leave.
    furniture_wanted: Option<FurnitureRequest>,
    /// A graph event for the furniture graph in the slot, sent at the next plan.
    furniture_event: Option<&'static str>,
    furniture: FurnitureProgress,
    leaving_furniture: bool,
    furniture_exit_failed: bool,
    slot: Slot,
    /// The slot the Pip-Boy or the furniture replaced.
    before_overlay: Slot,
    phase: Phase,
    weapon_visible: bool,
    next_serial: u64,
}

impl Loadout {
    /// An actor with the unarmed graph in its slot.
    pub fn unarmed() -> Self {
        Self {
            weapon: None,
            drawn: false,
            pipboy_wanted: false,
            lowering_left: None,
            pipboy_available: true,
            furniture_wanted: None,
            furniture_event: None,
            furniture: FurnitureProgress::Inactive,
            leaving_furniture: false,
            furniture_exit_failed: false,
            slot: Slot::Unarmed,
            before_overlay: Slot::Unarmed,
            phase: Phase::Steady,
            weapon_visible: false,
            next_serial: 0,
        }
    }

    pub fn command(&mut self, command: &ActorCommand, out: &mut Vec<ActorEvent>) {
        match command {
            ActorCommand::Draw => self.drawn = true,
            ActorCommand::Sheathe => self.drawn = false,
            ActorCommand::Equip { keywords } => {
                self.weapon = Some(Weapon {
                    serial: self.next_serial,
                    keywords: keywords.clone(),
                    animatable: true,
                    equip_complete: false,
                });
                self.next_serial += 1;
                self.drawn = true;
            }
            ActorCommand::Unequip => self.weapon = None,
            ActorCommand::EnterFurniture { keywords } => self.want_furniture(FurnitureRequest {
                keywords: keywords.clone(),
            }),
            ActorCommand::LeaveFurniture => self.release_furniture(),
            ActorCommand::FurnitureEvent(event) => self.want_furniture_event(event),
            ActorCommand::PipboyOpen | ActorCommand::PipboyClose
                if self.slot == Slot::Furniture =>
            {
                tracing::debug!("animation: {command:?} ignored while the actor uses furniture");
                out.push(ActorEvent::PipboyCommandIgnored);
            }
            ActorCommand::PipboyOpen | ActorCommand::PipboyClose if self.pipboy_arm_moving() => {
                tracing::debug!("animation: {command:?} ignored while the Pip-Boy arm moves");
            }
            ActorCommand::PipboyOpen => {
                if !self.pipboy_wanted && !self.pipboy_available {
                    out.push(ActorEvent::PipboyRaised);
                }
                self.pipboy_wanted = true;
            }
            ActorCommand::PipboyClose => {
                if self.pipboy_wanted && !self.pipboy_available {
                    out.push(ActorEvent::PipboyLowered);
                }
                self.pipboy_wanted = false;
            }
            ActorCommand::Jump => {}
        }
    }

    /// Vanilla ignores a Pip-Boy open or close given while the arm raises or lowers (capture
    /// `game-harness_selfanim-pipboy-timing-capture.md`, trials T2 and T3), so no such press is
    /// held back or queued.
    fn pipboy_arm_moving(&self) -> bool {
        self.lowering_left.is_some()
            || self.slot == Slot::Pipboy
                && matches!(self.phase, Phase::Raising { .. } | Phase::Lowering { .. })
    }

    /// Whether the Pip-Boy graph is in the slot and has not yet asked to give it back. It asks
    /// while its lowering clip still plays, so this ends before the arm counts as down.
    pub fn pipboy_holds_slot(&self) -> bool {
        self.slot == Slot::Pipboy && !matches!(self.phase, Phase::Lowered { .. })
    }

    /// The next step towards what the commands asked for, if the slot can take one now.
    pub fn plan(
        &mut self,
        bindings: &GraphBindings,
        out: &mut Vec<ActorEvent>,
    ) -> Option<SlotAction> {
        if self.slot == Slot::Furniture {
            if self.furniture_wanted.is_none() {
                return (!self.furniture_exit_failed).then(|| self.leave_furniture());
            }
            return self.furniture_event.take().map(SlotAction::Send);
        }
        if self.furniture_wanted.is_some() && self.can_enter_furniture() {
            return self.enter_furniture(out);
        }
        if self.pipboy_wanted && self.pipboy_available {
            return self.raise_pipboy(bindings, out);
        }
        if self.slot == Slot::Pipboy {
            return match self.phase {
                Phase::Lowering { .. } => None,
                Phase::Lowered { blend_seconds } => {
                    Some(self.leave_pipboy(bindings, blend_seconds, out))
                }
                _ => {
                    self.phase = Phase::Lowering { elapsed: 0.0 };
                    Some(SlotAction::Send(bindings.pipboy.close))
                }
            };
        }
        match self.phase {
            Phase::Sheathed => {
                self.phase = Phase::Steady;
                self.slot = Slot::Unarmed;
                return Some(swap(
                    SwapTarget::Unarmed,
                    DrawSync::Keep,
                    Some(bindings.weapon.base_state),
                ));
            }
            Phase::Steady => {}
            _ => return None,
        }
        let wanted = self.wanted_weapon().map(|weapon| weapon.serial);
        match self.slot {
            Slot::Unarmed => wanted.map(|serial| self.start_draw(serial, bindings, out)),
            Slot::Weapon(serial) if wanted != Some(serial) => {
                out.push(ActorEvent::HolsterStarted);
                self.phase = Phase::Sheathing { elapsed: 0.0 };
                Some(SlotAction::Send(bindings.weapon.unequip))
            }
            Slot::Weapon(_) | Slot::Pipboy | Slot::Furniture => None,
        }
    }

    /// Reads what the graph raised and which annotations its clips crossed this tick, and the
    /// state `graph` is in after it.
    ///
    /// A draw ends once the weapon graph is in the state it leaves on `unequip`, its ready state:
    /// before it the graphs drop a holster. The events of the draws differ by graph: the gun
    /// graph's fast draw raises `shown` twice before that state, the melee graph's only once, on
    /// entering it.
    ///
    /// The Pip-Boy graph asks to leave before its lowering clip ends. Its graph is replaced then,
    /// with the clip blending out over the time it has left, and the arm counts as down once that
    /// clip has played out, as vanilla's view follows the clip to its end.
    pub fn observe<'e>(
        &mut self,
        bindings: &GraphBindings,
        graph_events: &(impl Iterator<Item = &'e str> + Clone),
        annotations: &[Annotation],
        graph: &impl GraphState,
        dt: f32,
        out: &mut Vec<ActorEvent>,
    ) {
        let raised = |name: &str| graph_events.clone().any(|event| event == name);
        if let Some(left) = self.lowering_left {
            let left = left - dt;
            self.lowering_left = if left <= 0.0 {
                out.push(ActorEvent::PipboyLowered);
                None
            } else {
                Some(left)
            };
        }
        match self.phase {
            Phase::Drawing { elapsed } => {
                if raised(bindings.weapon.shown) {
                    self.show_weapon(out);
                }
                let elapsed = elapsed + dt;
                if graph.in_state_left_on(bindings.weapon.unequip)
                    || timed_out("weapon draw", elapsed)
                {
                    self.complete_equip(out);
                    self.phase = Phase::Steady;
                } else {
                    self.phase = Phase::Drawing { elapsed };
                }
            }
            Phase::Sheathing { elapsed } => {
                if bindings.weapon.hidden.iter().any(|&name| raised(name)) {
                    self.hide_weapon(out);
                }
                let elapsed = elapsed + dt;
                if raised(bindings.weapon.base_state) || timed_out("weapon sheathe", elapsed) {
                    self.hide_weapon(out);
                    self.phase = Phase::Sheathed;
                } else {
                    self.phase = Phase::Sheathing { elapsed };
                }
            }
            Phase::Raising { elapsed } => {
                let elapsed = elapsed + dt;
                self.phase =
                    if raised(bindings.pipboy.raised) || timed_out("Pip-Boy raise", elapsed) {
                        Phase::Steady
                    } else {
                        Phase::Raising { elapsed }
                    };
            }
            Phase::Lowering { elapsed } => {
                let elapsed = elapsed + dt;
                let lowered = bindings.pipboy.lowered;
                let asked_to_leave = raised(lowered)
                    || annotations
                        .iter()
                        .any(|annotation| annotation.text == lowered);
                self.phase = if asked_to_leave {
                    let clip_left = graph.single_play_left().unwrap_or(0.0).max(0.0);
                    if clip_left > 0.0 {
                        self.lowering_left = Some(clip_left);
                    } else {
                        out.push(ActorEvent::PipboyLowered);
                    }
                    Phase::Lowered {
                        blend_seconds: clip_left,
                    }
                } else if timed_out("Pip-Boy lowering", elapsed) {
                    out.push(ActorEvent::PipboyLowered);
                    Phase::Lowered { blend_seconds: 0.0 }
                } else {
                    Phase::Lowering { elapsed }
                };
            }
            Phase::Steady | Phase::Sheathed | Phase::Lowered { .. } => {}
        }
        if self.slot == Slot::Pipboy && raised(bindings.pipboy.raised) {
            out.push(ActorEvent::PipboyRaised);
        }
        if self.slot == Slot::Furniture {
            self.furniture =
                self.furniture
                    .observe(FurnitureEnd::ClipEnd, graph.single_play_left(), dt);
        }
    }

    /// The swap `target` could not be done; the graph that was in the slot keeps running.
    pub fn swap_failed(&mut self, target: &SwapTarget, out: &mut Vec<ActorEvent>) {
        self.phase = Phase::Steady;
        if self.leaving_furniture {
            self.leaving_furniture = false;
            self.furniture_exit_failed = true;
            self.slot = Slot::Furniture;
            self.furniture = FurnitureProgress::Failed;
            tracing::warn!(
                "animation: failed to restore the unarmed graph after furniture; furniture graph remains"
            );
            return;
        }
        match target {
            SwapTarget::Pipboy => {
                self.pipboy_available = false;
                self.restore_before_overlay(out);
                out.push(ActorEvent::PipboyRaised);
            }
            SwapTarget::Furniture(_) => {
                self.furniture_wanted = None;
                self.furniture_event = None;
                self.furniture = FurnitureProgress::Failed;
                self.restore_before_overlay(out);
            }
            SwapTarget::Weapon { .. } => {
                if let Some(weapon) = &mut self.weapon {
                    weapon.animatable = false;
                }
                self.hide_weapon(out);
                self.slot = Slot::Unarmed;
            }
            SwapTarget::Unarmed => self.slot = Slot::Unarmed,
        }
    }

    pub fn swap_succeeded(&mut self) {
        self.leaving_furniture = false;
    }

    /// Puts the slot back to what an overlay (the Pip-Boy, a furniture) replaced, whose graph
    /// kept running because the overlay's did not swap in.
    fn restore_before_overlay(&mut self, out: &mut Vec<ActorEvent>) {
        self.slot = self.before_overlay;
        if matches!(self.slot, Slot::Weapon(_)) {
            self.show_weapon(out);
        }
    }

    /// Takes the slot's current graph out of play for an overlay: the weapon in hand is hidden and
    /// the slot remembered.
    fn begin_overlay(&mut self, overlay: Slot, out: &mut Vec<ActorEvent>) {
        self.hide_weapon(out);
        self.before_overlay = self.slot;
        self.slot = overlay;
    }

    /// The furniture phase while the furniture's graph is the one in the swap slot, which is when
    /// its clips are the ones that play there; [`FurniturePhase::Inactive`] while another graph
    /// holds the slot, even if furniture is already asked for. The furniture's entry transition
    /// takes no time (see `furniture_entry`), so its graph shows at full weight from the swap on.
    pub fn furniture_slot_phase(&self) -> FurniturePhase {
        if self.slot == Slot::Furniture {
            self.furniture.phase()
        } else {
            FurniturePhase::Inactive
        }
    }

    pub fn furniture_phase(&self) -> FurniturePhase {
        match (self.furniture, &self.furniture_wanted) {
            (FurnitureProgress::Inactive, Some(_)) => FurniturePhase::Starting,
            (progress, _) => progress.phase(),
        }
    }

    fn want_furniture(&mut self, request: FurnitureRequest) {
        if self.slot == Slot::Furniture || self.furniture_wanted.is_some() {
            tracing::warn!(
                "animation: asked to use furniture while another entry is pending or active; ignored"
            );
            return;
        }
        self.furniture_wanted = Some(request);
        self.furniture_exit_failed = false;
        self.furniture = FurnitureProgress::Inactive;
    }

    /// An event for the furniture graph is kept while the entry it follows is still waiting for
    /// the slot, and sent once the furniture graph runs in it.
    fn want_furniture_event(&mut self, event: &'static str) {
        if self.slot != Slot::Furniture && self.furniture_wanted.is_none() {
            tracing::warn!(
                "animation: the furniture event '{event}' came outside the furniture slot; dropped"
            );
            return;
        }
        if let Some(pending) = self.furniture_event.replace(event) {
            tracing::warn!(
                "animation: the furniture event '{event}' replaces '{pending}', which was not sent yet"
            );
        }
    }

    fn release_furniture(&mut self) {
        self.furniture_event = None;
        self.furniture_wanted = None;
        self.furniture_exit_failed = false;
        if self.slot != Slot::Furniture {
            self.furniture = FurnitureProgress::Inactive;
        }
    }

    /// Furniture waits for the Pip-Boy arm and for a weapon draw or holster to be over.
    fn can_enter_furniture(&self) -> bool {
        self.phase == Phase::Steady
            && self.slot != Slot::Pipboy
            && self.lowering_left.is_none()
            && !(self.pipboy_wanted && self.pipboy_available)
    }

    fn enter_furniture(&mut self, out: &mut Vec<ActorEvent>) -> Option<SlotAction> {
        let Some(request) = self.furniture_wanted.clone() else {
            tracing::warn!(
                "animation: cannot enter furniture: the pending furniture request is missing"
            );
            return None;
        };
        self.begin_overlay(Slot::Furniture, out);
        self.furniture = FurnitureProgress::Starting { elapsed: 0.0 };
        let mut action = swap(SwapTarget::Furniture(request), DrawSync::Keep, None);
        if let SlotAction::Swap(request) = &mut action {
            request.start_order = StartOrder::BeforeFirstAdvance;
        }
        Some(action)
    }

    /// The unarmed graph replaces the furniture's at once; a weapon that is wanted meanwhile is
    /// drawn by the ordinary path afterwards.
    fn leave_furniture(&mut self) -> SlotAction {
        self.slot = Slot::Unarmed;
        self.furniture = FurnitureProgress::Inactive;
        self.leaving_furniture = true;
        swap(SwapTarget::Unarmed, DrawSync::Keep, None)
    }

    fn raise_pipboy(
        &mut self,
        bindings: &GraphBindings,
        out: &mut Vec<ActorEvent>,
    ) -> Option<SlotAction> {
        if self.slot == Slot::Pipboy {
            return match self.phase {
                Phase::Lowered { .. } => {
                    self.phase = Phase::Raising { elapsed: 0.0 };
                    Some(SlotAction::Send(bindings.pipboy.open))
                }
                _ => None,
            };
        }
        self.begin_overlay(Slot::Pipboy, out);
        self.phase = Phase::Raising { elapsed: 0.0 };
        Some(swap(
            SwapTarget::Pipboy,
            DrawSync::Keep,
            Some(bindings.pipboy.open),
        ))
    }

    /// Puts back the weapon that was drawn before the Pip-Boy, redrawn by the graph's fast draw, or
    /// starts what the commands asked for meanwhile; the new graph blends in over `blend_seconds`.
    fn leave_pipboy(
        &mut self,
        bindings: &GraphBindings,
        blend_seconds: f32,
        out: &mut Vec<ActorEvent>,
    ) -> SlotAction {
        let mut action = self.replace_pipboy(bindings, out);
        if let SlotAction::Swap(request) = &mut action {
            request.fade = SwapFade::Linear(blend_seconds);
            // The draw handover variable already starts the weapon graph in its draw state, so the
            // equip event would only restart that state and play its annotations a second time.
            request.then_send = None;
        }
        action
    }

    fn replace_pipboy(
        &mut self,
        bindings: &GraphBindings,
        out: &mut Vec<ActorEvent>,
    ) -> SlotAction {
        self.phase = Phase::Steady;
        let wanted = self.wanted_weapon().map(|weapon| weapon.serial);
        let comes_back = matches!(
            (self.before_overlay, wanted),
            (Slot::Weapon(before), Some(serial)) if before == serial
        );
        if matches!(self.before_overlay, Slot::Weapon(_)) && !comes_back {
            out.push(ActorEvent::HolsterStarted);
        }
        match (self.before_overlay, wanted) {
            (Slot::Weapon(before), Some(serial)) if before == serial => {
                self.slot = Slot::Weapon(serial);
                self.show_weapon(out);
                self.complete_equip(out);
                // The gun graph's fast draw ignores `unEquip` like the normal draw, so a holster
                // asked for meanwhile waits for its end.
                self.phase = Phase::Drawing { elapsed: 0.0 };
                swap(self.weapon_target(), DrawSync::Initial, None)
            }
            (_, Some(serial)) => self.start_draw(serial, bindings, out),
            (_, None) => {
                self.slot = Slot::Unarmed;
                swap(SwapTarget::Unarmed, DrawSync::Keep, None)
            }
        }
    }

    fn start_draw(
        &mut self,
        serial: u64,
        bindings: &GraphBindings,
        out: &mut Vec<ActorEvent>,
    ) -> SlotAction {
        out.push(ActorEvent::DrawStarted);
        self.slot = Slot::Weapon(serial);
        self.phase = Phase::Drawing { elapsed: 0.0 };
        swap(
            self.weapon_target(),
            DrawSync::Write(bindings.weapon.draw_sync_normal),
            Some(bindings.weapon.equip),
        )
    }

    /// What the commands so far ask for: the graphs follow within a few ticks.
    pub fn stance(&self) -> WeaponStance {
        match (&self.weapon, self.drawn) {
            (None, _) => WeaponStance::NoWeapon,
            (Some(_), false) => WeaponStance::Holstered,
            (Some(_), true) => WeaponStance::Drawn,
        }
    }

    fn weapon_target(&self) -> SwapTarget {
        SwapTarget::Weapon {
            keywords: self
                .weapon
                .as_ref()
                .map_or_else(Vec::new, |weapon| weapon.keywords.clone()),
        }
    }

    fn wanted_weapon(&self) -> Option<&Weapon> {
        self.weapon
            .as_ref()
            .filter(|weapon| self.drawn && weapon.animatable)
    }

    fn complete_equip(&mut self, out: &mut Vec<ActorEvent>) {
        self.show_weapon(out);
        if let Some(weapon) = &mut self.weapon
            && !weapon.equip_complete
        {
            weapon.equip_complete = true;
            out.push(ActorEvent::EquipComplete);
        }
    }

    fn show_weapon(&mut self, out: &mut Vec<ActorEvent>) {
        if !self.weapon_visible {
            self.weapon_visible = true;
            out.push(ActorEvent::WeaponShown);
        }
    }

    fn hide_weapon(&mut self, out: &mut Vec<ActorEvent>) {
        if self.weapon_visible {
            self.weapon_visible = false;
            out.push(ActorEvent::WeaponHidden);
        }
    }
}

fn swap(target: SwapTarget, draw_sync: DrawSync, then_send: Option<&'static str>) -> SlotAction {
    SlotAction::Swap(SwapRequest {
        target,
        draw_sync,
        then_send,
        start_order: StartOrder::AfterFirstAdvance,
        fade: SwapFade::EntryTransition,
    })
}

pub(super) fn timed_out(transition: &str, elapsed: f32) -> bool {
    let timed_out = elapsed > TRANSITION_TIMEOUT_SECONDS;
    if timed_out {
        tracing::warn!(
            "animation: the {transition} did not end within {TRANSITION_TIMEOUT_SECONDS} s; treating the transition as complete"
        );
    }
    timed_out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::test_support::SharedBuffer;

    #[test]
    fn failed_furniture_exit_keeps_the_furniture_slot_and_reports_failure() {
        use super::super::first_person::FIRST_PERSON_BINDINGS;
        let mut loadout = Loadout::unarmed();
        loadout.slot = Slot::Furniture;
        loadout.furniture = FurnitureProgress::Ended;
        loadout.leave_furniture();
        loadout.swap_failed(&SwapTarget::Unarmed, &mut Vec::new());
        assert_eq!(loadout.slot, Slot::Furniture);
        assert_eq!(loadout.furniture_phase(), FurniturePhase::Failed);
        assert!(
            loadout
                .plan(&FIRST_PERSON_BINDINGS, &mut Vec::new())
                .is_none()
        );
        loadout.command(&ActorCommand::LeaveFurniture, &mut Vec::new());
        assert!(matches!(
            loadout.plan(&FIRST_PERSON_BINDINGS, &mut Vec::new()),
            Some(SlotAction::Swap(SwapRequest {
                target: SwapTarget::Unarmed,
                ..
            }))
        ));
        loadout.swap_succeeded();
        assert_eq!(loadout.furniture_phase(), FurniturePhase::Inactive);
        assert_eq!(loadout.slot, Slot::Unarmed);
    }

    #[test]
    fn a_second_pending_entry_does_not_replace_the_first() {
        let request = |keyword: &str| FurnitureRequest {
            keywords: vec![keyword.to_owned()],
        };
        let mut loadout = Loadout::unarmed();
        loadout.want_furniture(request("first"));
        loadout.want_furniture(request("second"));
        assert_eq!(loadout.furniture_wanted, Some(request("first")));
        assert_eq!(loadout.furniture_phase(), FurniturePhase::Starting);
    }

    #[test]
    fn entering_without_a_pending_request_does_not_change_the_slot() {
        let mut loadout = Loadout::unarmed();
        let log = SharedBuffer::default();
        let guard = log.capture("warn");
        assert_eq!(loadout.enter_furniture(&mut Vec::new()), None);
        drop(guard);
        assert_eq!(loadout.slot, Slot::Unarmed);
        assert_eq!(loadout.furniture_phase(), FurniturePhase::Inactive);
        assert!(
            log.drain()
                .contains("the pending furniture request is missing"),
            "the refusal is not logged"
        );
    }
}
