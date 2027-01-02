use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use glam::Vec3;

use super::bindings::GraphBindings;
use super::furniture::{
    EXIT_REQUEST_EVENT, FORCE_FIRST_PERSON, FurniturePhase, forces_first_person,
};
use super::furniture_entry::{
    EntryRefusal, FurnitureEntry, check_entered_clip, compile_furniture, entry_in,
};
use super::furniture_motion::furniture_displacement;
use super::inputs::{ActorCommand, LocomotionSignals};
use super::loadout::{
    DrawSync, FurnitureRequest, GraphState, Loadout, SlotAction, SwapFade, SwapRequest, SwapTarget,
};
use super::locomotion::LocomotionTracker;
use super::outputs::{self, ActorEvent, WeaponStance};
use super::swap::{StartOrder, StartPass};
use crate::anim::behavior::format::VariableType;
use crate::anim::behavior::{
    ActiveClip, AnimOutput, AnnotationFilter, BehaviorInstance, BehaviorResolver, ClipSource,
    CompiledBehavior, EventId, NameTable, SwapBlend, SwapError, Value, VariableError, VariableId,
};
use crate::anim::skeleton::{Skeleton, Trs};
use crate::anim::subgraphs::{
    PathClipSource, Perspective, Situation, SubgraphClips, SubgraphSelector,
};
use crate::utils::warn_once;

/// Where an actor's subgraphs and clips come from.
pub struct AnimatorAssets {
    /// Seeds the actor's graph choices; actors that should animate differently need different seeds.
    pub seed: u64,
    pub selector: SubgraphSelector,
    pub perspective: Perspective,
    /// Form keys of the actor's keywords, which pick subgraph variants.
    pub actor_keywords: Vec<String>,
    pub behaviors: Box<dyn BehaviorResolver + Send>,
    pub clips: Box<dyn PathClipSource + Send>,
}

#[derive(Debug, thiserror::Error)]
pub enum AnimatorError {
    #[error("no {situation} subgraph applies to the actor")]
    NoSubgraph { situation: &'static str },
    #[error("the furniture graph '{graph}' names no entry: {refusal}")]
    FurnitureEntryRefused {
        graph: String,
        refusal: EntryRefusal,
    },
    #[error("the {situation} subgraph '{graph}' cannot be swapped in: {source}")]
    Swap {
        situation: &'static str,
        graph: String,
        source: Box<SwapError>,
    },
    #[error(transparent)]
    Variable(#[from] VariableError),
}

/// Animates one actor from its behavior graph: maps the actor's locomotion and commands onto the
/// graph's variables and events through [`GraphBindings`], swaps the subgraph the situation calls
/// for (unarmed, weapon, Pip-Boy) when the graphs allow it, and reports what the animation did as
/// [`ActorEvent`]s. The pose is the last tick's.
///
/// The pose's root joints keep their rest horizontal translation and only animate vertically: the
/// actor's collision body leads. The one exception to the body leading is furniture: while it holds
/// the swap slot, the root motion table of its clip moves the body, reported by
/// [`Self::take_root_motion`] and never in the pose. Model space is Y-up.
pub struct ActorAnimator {
    instance: BehaviorInstance,
    assets: AnimatorAssets,
    bindings: GraphBindings,
    loadout: Loadout,
    locomotion: LocomotionTracker,
    /// The weapon draw handover value, written every tick once a weapon graph was swapped in.
    draw_sync: Option<i32>,
    /// Graphs whose load report was logged.
    reported_graphs: HashSet<String>,
    current_pose: Vec<Trs>,
    /// What the furniture clip's root motion table asks of the body since it was last taken.
    root_motion: Vec3,
    /// The clip, by its name in the pack, that the furniture graph in the swap slot enters.
    furniture_enter_clip: Option<Arc<str>>,
    /// Rest translation of every joint without a parent.
    roots: Vec<(usize, glam::Vec3)>,
    active_state_path: Vec<Arc<str>>,
    /// Movement type names by the state the graphs' state tags select them with.
    movement_types: HashMap<i32, Arc<str>>,
    buffers: TickBuffers,
    start_pass: StartPass,
}

/// What one tick builds, kept so ticks do not allocate.
#[derive(Default)]
struct TickBuffers {
    output: AnimOutput,
    slot_events: Vec<&'static str>,
    writes: Vec<(&'static str, f32)>,
    locomotion_events: Vec<&'static str>,
    typed: Vec<(VariableId, Value)>,
    event_ids: Vec<EventId>,
}

impl ActorAnimator {
    /// Starts `root` (a graph with a subgraph swap node) with the actor's unarmed subgraph in it.
    pub fn new(
        root: Arc<CompiledBehavior>,
        mut assets: AnimatorAssets,
        bindings: GraphBindings,
    ) -> Result<Self, AnimatorError> {
        let skeleton = Arc::clone(root.skeleton());
        let movement_types = movement_types_by_state(&root, bindings.movement_type_prefix);
        let instance = BehaviorInstance::new(
            root,
            assets.seed,
            &mut SubgraphClips::new(assets.clips.as_mut(), &[]),
        );
        instance.clip_report().log("root graph");
        let rest = skeleton.rest_pose().to_vec();
        let mut animator = Self {
            instance,
            assets,
            bindings,
            loadout: Loadout::unarmed(),
            locomotion: LocomotionTracker::default(),
            draw_sync: None,
            reported_graphs: HashSet::new(),
            current_pose: rest,
            root_motion: Vec3::ZERO,
            furniture_enter_clip: None,
            roots: root_joints(&skeleton),
            active_state_path: Vec::new(),
            movement_types,
            buffers: TickBuffers::default(),
            start_pass: StartPass::default(),
        };
        animator.swap_in(&SwapTarget::Unarmed, SwapBlend::Immediate)?;
        Ok(animator)
    }

    /// Advances by `dt` seconds with this tick's locomotion and commands; what the animation did
    /// is appended to `events`.
    pub fn tick(
        &mut self,
        dt: f32,
        signals: &LocomotionSignals,
        commands: &[ActorCommand],
        events: &mut Vec<ActorEvent>,
    ) -> Result<(), AnimatorError> {
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        let mut jump = false;
        for command in commands {
            jump |= *command == ActorCommand::Jump;
            self.loadout.command(command, events);
        }
        self.buffers.slot_events.clear();
        match self.loadout.plan(&self.bindings, events) {
            Some(SlotAction::Send(event)) => self.buffers.slot_events.push(event),
            Some(SlotAction::Swap(request)) => self.swap(&request, events),
            None => {}
        }

        let buffers = &mut self.buffers;
        buffers.writes.clear();
        buffers.locomotion_events.clear();
        self.locomotion.update(
            &self.bindings,
            signals,
            jump,
            dt,
            &mut buffers.writes,
            &mut buffers.locomotion_events,
        );
        buffers.writes.extend_from_slice(self.bindings.constants);
        if let Some(sync) = self.draw_sync {
            buffers
                .writes
                .push((self.bindings.weapon.draw_state_sync, sync as f32));
        }
        let names = self.instance.names();
        typed_writes(names, &buffers.writes, &mut buffers.typed);
        known_events(names, &buffers.locomotion_events, &mut buffers.event_ids);
        for &event in &buffers.slot_events {
            match names.event_id(event) {
                Some(id) => buffers.event_ids.push(id),
                None => warn_unknown_event(event),
            }
        }

        self.start_pass.run(&mut self.instance, &buffers.typed)?;
        self.instance
            .tick_into(dt, &buffers.typed, &buffers.event_ids, &mut buffers.output)?;
        self.start_pass.lead(&mut buffers.output);
        let output = &buffers.output;
        let names = self.instance.names();
        let raised = output.graph_events.iter().map(|&id| names.event_name(id));
        self.loadout.observe(
            &self.bindings,
            &raised,
            &output.annotations,
            &self.instance,
            dt,
            events,
        );
        outputs::translate(
            &self.bindings.annotations,
            &output.annotations,
            raised,
            events,
        );

        self.root_motion += furniture_displacement(
            &output.root_motion,
            self.loadout.furniture_slot_phase(),
            self.furniture_enter_clip.as_deref(),
        );
        self.current_pose.clone_from(&output.local_pose);
        for &(joint, rest) in &self.roots {
            let translation = &mut self.current_pose[joint].translation;
            translation.x = rest.x;
            translation.z = rest.z;
        }
        self.active_state_path.clone_from(&output.active_state_path);
        Ok(())
    }

    /// The raw names the last tick raised: graph events, then annotations.
    pub fn raised_names(&self, annotations: AnnotationFilter) -> impl Iterator<Item = &str> + '_ {
        self.buffers
            .output
            .raised_names(self.instance.names(), annotations)
    }

    /// The texts of the clip markers the last tick crossed, in time order: every marker, whether
    /// or not it also raised a graph event.
    pub fn raised_annotations(&self) -> impl Iterator<Item = &str> + '_ {
        self.buffers
            .output
            .annotations
            .iter()
            .map(|annotation| annotation.text.as_str())
    }

    /// How far the root motion table of the furniture's clip asks the body to move since the last
    /// call, as (x, up, z) in engine units along the model's right, up and backward axes; zero
    /// unless furniture holds the slot. Ticks that nobody took the displacement after add up.
    pub fn take_root_motion(&mut self) -> Vec3 {
        std::mem::take(&mut self.root_motion)
    }

    /// The clip the furniture graph in the swap slot enters, by its name in the pack: the
    /// single-play clip its entry rule names, where it binds.
    #[cfg(test)]
    pub fn furniture_enter_clip(&self) -> Option<&str> {
        self.furniture_enter_clip.as_deref()
    }

    /// The local pose of the last tick.
    pub fn current_pose(&self) -> &[Trs] {
        &self.current_pose
    }

    pub fn skeleton(&self) -> &Arc<Skeleton> {
        self.instance.behavior().skeleton()
    }

    /// Whether a weapon is equipped and drawn, as the commands so far ask.
    pub fn weapon_stance(&self) -> WeaponStance {
        self.loadout.stance()
    }

    /// Whether the Pip-Boy graph is in the swap slot after the last tick and has not yet asked to
    /// leave it (`ReevaluateGraphState` in the first-person graphs); false once it asked, while
    /// its lowering clip still plays out.
    pub fn pipboy_holds_slot(&self) -> bool {
        self.loadout.pipboy_holds_slot()
    }

    /// Where the furniture animation is after the last tick. The slot keeps the end of a
    /// furniture's clip until the actor is told to leave.
    pub fn furniture_phase(&self) -> FurniturePhase {
        self.loadout.furniture_phase()
    }

    /// The scalar value of the graph variable `name` after the last tick; `None` when no loaded
    /// graph declares it or it holds no scalar.
    pub fn variable(&self, name: &str) -> Option<f32> {
        let id = self.instance.names().variable_id(name)?;
        self.instance.variables().variable(id).as_scalar()
    }

    /// Names of the active clip generators after the last tick.
    #[cfg(test)]
    pub fn active_clips(&self) -> Vec<String> {
        self.instance.active_clips()
    }

    /// Names of the events the graph raised in the last tick, in order.
    #[cfg(test)]
    pub fn graph_events(&self) -> Vec<String> {
        let names = self.instance.names();
        self.buffers
            .output
            .graph_events
            .iter()
            .map(|&event| names.event_name(event).to_owned())
            .collect()
    }

    /// Replaces the graph selector, so a test can make the swaps that follow fail or succeed.
    #[cfg(test)]
    pub fn replace_selector(&mut self, selector: SubgraphSelector) {
        self.assets.selector = selector;
    }

    /// The active clip generators after the last tick, with their clip times.
    pub fn active_clip_states(&self) -> Vec<ActiveClip> {
        self.instance.active_clip_states()
    }

    /// The name of the movement type the graphs tagged in the last tick; `None` without a tag. A
    /// tag no root variable names is reported once and counts as none.
    pub fn movement_type(&self) -> Option<&Arc<str>> {
        let state = self.buffers.output.tagged_state?;
        let name = self.movement_types.get(&state);
        if name.is_none() {
            warn_once(&format!("actor-movement-state:{state}"), || {
                format!(
                    "animation: the graph tags state {state}, which no movement type variable names"
                )
            });
        }
        name
    }

    /// Names of the dominant active states after the last tick, from the root down.
    pub fn active_state_path(&self) -> &[Arc<str>] {
        &self.active_state_path
    }

    fn swap(&mut self, request: &SwapRequest, events: &mut Vec<ActorEvent>) {
        match self.swap_in_request(request) {
            Ok(then_send) => {
                self.loadout.swap_succeeded();
                self.apply_draw_sync(request.draw_sync);
                if let Some(event) = then_send {
                    match (self.instance.names().event_id(&event), request.start_order) {
                        (Some(id), StartOrder::AfterFirstAdvance) => {
                            self.instance.raise_after_advance(id);
                        }
                        (Some(id), StartOrder::BeforeFirstAdvance) => self.start_pass.schedule(id),
                        (None, _) => warn_unknown_event(&event),
                    }
                }
            }
            Err(error) => {
                if let SwapTarget::Furniture(FurnitureRequest { keywords }) = &request.target {
                    tracing::warn!(
                        "animation: the furniture with keywords {keywords:?} cannot be animated: {error}"
                    );
                }
                warn_once(&format!("actor-swap:{error}"), || {
                    format!("animation: {error}; the current graph keeps playing")
                });
                self.loadout.swap_failed(&request.target, events);
            }
        }
    }

    fn apply_draw_sync(&mut self, sync: DrawSync) {
        match sync {
            DrawSync::Keep => {}
            DrawSync::Write(value) => self.draw_sync = Some(value),
            DrawSync::Initial => {
                self.draw_sync = None;
                let name = self.bindings.weapon.draw_state_sync;
                let reset = self
                    .instance
                    .names()
                    .variable_id(name)
                    .map(|id| self.instance.reset_variable(id));
                if !matches!(reset, Some(Ok(true))) {
                    warn_once(&format!("actor-draw-sync-reset:{name}"), || {
                        format!(
                            "animation: variable '{name}' could not be put back to its initial value ({reset:?}); the weapon graph starts in the state the last value picks"
                        )
                    });
                }
            }
        }
    }

    /// Swaps in the graph `request` asks for and returns the event to send to it: the request's,
    /// or for a furniture the one its graph's entry rule names.
    fn swap_in_request(
        &mut self,
        request: &SwapRequest,
    ) -> Result<Option<Arc<str>>, AnimatorError> {
        let chosen = self.choose_graph(&request.target)?;
        let (then_send, enter_clip) = match &request.target {
            SwapTarget::Furniture(_) => {
                let entry = self.furniture_entry_for_swap(&chosen.graph)?;
                let enter_clip = self.entered_clip_name(&chosen, entry.entered_clip.as_deref());
                (Some(entry.event), enter_clip)
            }
            _ => (request.then_send.map(Arc::from), None),
        };
        let blend = match (request.fade, &then_send) {
            (SwapFade::EntryTransition, Some(event)) => SwapBlend::EntryTransition(event),
            (SwapFade::EntryTransition, None) => SwapBlend::Immediate,
            (SwapFade::Linear(seconds), _) => SwapBlend::Linear(seconds),
        };
        self.swap_in_chosen(&chosen, blend)?;
        self.furniture_enter_clip = enter_clip;
        if let (SwapTarget::Furniture(_), Some(event)) = (&request.target, &then_send) {
            tracing::debug!(
                "sim: furniture graph {}: entered by '{event}'",
                chosen.graph
            );
        }
        Ok(then_send)
    }

    /// What the furniture with these keywords says about entering it, asked before the actor
    /// moves: the entry rule's answer, and a refusal when the single-play clip the entry plays
    /// cannot be bound or never ends. The swap asks the rule of the same graph.
    pub fn furniture_entry(&mut self, keywords: &[String]) -> Result<FurnitureEntry, EntryRefusal> {
        let target = SwapTarget::Furniture(FurnitureRequest {
            keywords: keywords.to_vec(),
        });
        let chosen =
            self.choose_graph(&target)
                .map_err(|error| EntryRefusal::NoFurnitureSubgraph {
                    cause: error.to_string(),
                })?;
        let compiled = self.compiled_furniture(&chosen.graph)?;
        let entry = entry_in(&compiled, EXIT_REQUEST_EVENT)?;
        check_entered_clip(
            &compiled,
            &mut SubgraphClips::new(self.assets.clips.as_mut(), &chosen.anim_paths),
        )?;
        Ok(entry)
    }

    /// What the entry rule derives from the furniture graph `graph`.
    fn furniture_entry_in(&mut self, graph: &str) -> Result<FurnitureEntry, EntryRefusal> {
        entry_in(&self.compiled_furniture(graph)?, EXIT_REQUEST_EVENT)
    }

    fn compiled_furniture(&mut self, graph: &str) -> Result<CompiledBehavior, EntryRefusal> {
        let file = self.assets.behaviors.behavior(None, graph).ok_or_else(|| {
            EntryRefusal::GraphNotLoaded {
                graph: graph.to_owned(),
            }
        })?;
        let identity = self.assets.behaviors.identity(None, graph);
        compile_furniture(
            &file,
            identity,
            self.instance.behavior().skeleton(),
            self.assets.behaviors.as_mut(),
        )
    }

    /// What the entry rule derives from the furniture graph `graph`, refused the way the swap
    /// refuses it.
    fn furniture_entry_for_swap(&mut self, graph: &str) -> Result<FurnitureEntry, AnimatorError> {
        self.furniture_entry_in(graph)
            .map_err(|refusal| AnimatorError::FurnitureEntryRefused {
                graph: graph.to_owned(),
                refusal,
            })
    }

    /// The name in the pack of the clip the raw animation name `entered` binds to in the graph
    /// `chosen`, bound the way the graph's clip generators bind it; `None` where the entry plays
    /// no clip, or none that binds.
    fn entered_clip_name(
        &mut self,
        chosen: &ChosenGraph,
        entered: Option<&str>,
    ) -> Option<Arc<str>> {
        let bound =
            SubgraphClips::new(self.assets.clips.as_mut(), &chosen.anim_paths).clip(entered?)?;
        Some(Arc::from(bound.clip.name()))
    }

    fn swap_in(&mut self, target: &SwapTarget, blend: SwapBlend<'_>) -> Result<(), AnimatorError> {
        let chosen = self.choose_graph(target)?;
        self.swap_in_chosen(&chosen, blend)
    }

    fn choose_graph(&self, target: &SwapTarget) -> Result<ChosenGraph, AnimatorError> {
        let (situation, label) = match target {
            SwapTarget::Unarmed => (Situation::Unarmed, "unarmed"),
            SwapTarget::Weapon { keywords } => (Situation::Weapon { keywords }, "weapon"),
            SwapTarget::Pipboy => (Situation::Pipboy, "Pip-Boy"),
            SwapTarget::Furniture(FurnitureRequest { keywords }) => {
                if !forces_first_person(keywords) {
                    tracing::debug!(
                        "animation: furniture {keywords:?} lacks the keyword {FORCE_FIRST_PERSON}; animated in first person all the same"
                    );
                }
                (Situation::Furniture { keywords }, "furniture")
            }
        };
        let subgraph = self
            .assets
            .selector
            .select(
                self.assets.perspective,
                situation,
                &self.assets.actor_keywords,
            )
            .ok_or(AnimatorError::NoSubgraph { situation: label })?;
        Ok(ChosenGraph {
            graph: subgraph.behavior_graph.clone(),
            anim_paths: subgraph.anim_paths.clone(),
            situation: label,
        })
    }

    fn swap_in_chosen(
        &mut self,
        chosen: &ChosenGraph,
        blend: SwapBlend<'_>,
    ) -> Result<(), AnimatorError> {
        let ChosenGraph {
            graph,
            anim_paths,
            situation,
        } = chosen;
        let report = self
            .instance
            .swap_graph_blending(
                graph,
                self.assets.behaviors.as_mut(),
                &mut SubgraphClips::new(self.assets.clips.as_mut(), anim_paths),
                blend,
            )
            .map_err(|source| AnimatorError::Swap {
                situation,
                graph: graph.clone(),
                source: Box::new(source),
            })?;
        if self.reported_graphs.insert(graph.clone()) {
            report.log(graph);
        }
        Ok(())
    }
}

/// The subgraph the selector picked for a swap.
struct ChosenGraph {
    graph: String,
    anim_paths: Vec<String>,
    situation: &'static str,
}

/// The movement type names of `root`'s variables called `prefix` plus a name, by the state each
/// holds initially. Of two names for one state the first declared is kept.
fn movement_types_by_state(root: &CompiledBehavior, prefix: &str) -> HashMap<i32, Arc<str>> {
    let mut by_state = HashMap::new();
    for (id, variable) in root.names().variables() {
        let Some(name) = variable.strip_prefix(prefix) else {
            continue;
        };
        let Some(Value::Int(state)) = root.initial_value(id) else {
            warn_once(&format!("actor-movement-variable:{variable}"), || {
                format!(
                    "animation: movement type variable '{variable}' holds no integer state; ignored"
                )
            });
            continue;
        };
        if let Some(kept) = by_state.get(&state) {
            warn_once(&format!("actor-movement-duplicate:{variable}"), || {
                format!(
                    "animation: movement type variable '{variable}' repeats state {state} of '{kept}'; ignored"
                )
            });
            continue;
        }
        by_state.insert(state, Arc::from(name));
    }
    by_state
}

impl GraphState for BehaviorInstance {
    fn single_play_left(&self) -> Option<f32> {
        BehaviorInstance::single_play_left(self)
    }

    fn in_state_left_on(&self, name: &str) -> bool {
        self.names()
            .event_id(name)
            .is_some_and(|event| BehaviorInstance::in_state_left_on(self, event))
    }
}

fn warn_unknown_event(event: &str) {
    warn_once(&format!("actor-unknown-event:{event}"), || {
        format!("animation: no loaded graph knows the event '{event}'; not sent")
    });
}

fn root_joints(skeleton: &Skeleton) -> Vec<(usize, glam::Vec3)> {
    skeleton
        .parents()
        .iter()
        .enumerate()
        .filter(|(_, parent)| parent.is_none())
        .map(|(joint, _)| (joint, skeleton.rest_pose()[joint].translation))
        .collect()
}

/// The writes of variables some loaded graph declares, each as the type it declares. Bindings
/// name variables of every graph of a family, so a name the loaded graphs lack is skipped.
/// Converts `writes` to the graph's variable types into `out`. A name no graph declares is
/// skipped; a non-finite value is dropped with a warning, so one bad signal cannot stop the tick
/// after the commands and locomotion edges were already taken in.
fn typed_writes(
    names: &NameTable,
    writes: &[(&'static str, f32)],
    out: &mut Vec<(VariableId, Value)>,
) {
    out.clear();
    for &(name, value) in writes {
        let Some(id) = names.variable_id(name) else {
            continue;
        };
        if !value.is_finite() {
            warn_once(&format!("actor-non-finite:{name}"), || {
                format!("animation: variable '{name}' would be set to {value}; not written")
            });
            continue;
        }
        let typed = match names.variable_type(id) {
            VariableType::Bool => Value::Bool(value != 0.0),
            VariableType::Int8 | VariableType::Int16 | VariableType::Int32 => {
                Value::Int(value.round() as i32)
            }
            VariableType::Real => Value::Real(value),
            other => {
                warn_once(&format!("actor-variable-type:{name}"), || {
                    format!("animation: variable '{name}' is {other:?}, not a number; not written")
                });
                continue;
            }
        };
        out.push((id, typed));
    }
}

fn known_events(names: &NameTable, events: &[&'static str], out: &mut Vec<EventId>) {
    out.clear();
    out.extend(events.iter().filter_map(|&name| names.event_id(name)));
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::anim::behavior::tests::{Graph, TestBehaviors, compiled};

    #[test]
    fn movement_types_are_named_by_the_prefixed_integer_variables_first_declared_per_state() {
        let mut graph = Graph::new("Behaviors/Root.hkx");
        graph.variable("iState_PlayerDefault", "int32", json!(0));
        graph.variable("iState_PlayerPistol", "int32", json!(9));
        graph.variable("iState_Repeated", "int32", json!(9));
        graph.variable("iState_Real", "real", json!(3.0));
        graph.variable("iStateOther", "int32", json!(4));
        let swap = graph.node("BSBehaviorGraphSwapGenerator", Some("Swap"), json!({}));
        let root = compiled(&graph.file(swap), &mut TestBehaviors::default());

        let by_state = movement_types_by_state(&root, "iState_");

        assert_eq!(
            by_state,
            HashMap::from([
                (0, Arc::from("PlayerDefault")),
                (9, Arc::from("PlayerPistol"))
            ])
        );
    }
}
