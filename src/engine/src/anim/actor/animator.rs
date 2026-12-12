use std::collections::HashSet;
use std::sync::Arc;

use super::bindings::GraphBindings;
use super::inputs::{ActorCommand, LocomotionSignals};
use super::loadout::{Loadout, SlotAction, SwapRequest, SwapTarget};
use super::locomotion::LocomotionTracker;
use super::outputs::{self, ActorEvent};
use crate::anim::behavior::format::VariableType;
use crate::anim::behavior::{
    AnimOutput, BehaviorInstance, BehaviorResolver, CompiledBehavior, EventId, NameTable,
    SwapError, Value, VariableError, VariableId,
};
use crate::anim::pose_ops;
use crate::anim::skeleton::{Skeleton, Trs};
use crate::anim::subgraphs::{
    PathClipSource, Perspective, Situation, SubgraphClips, SubgraphSelector,
};
use crate::utils::warn_once;

/// Where an actor's subgraphs and clips come from.
pub struct AnimatorAssets {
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
/// [`ActorEvent`]s. Keeps the last two poses so a renderer can interpolate between ticks.
///
/// Root motion is not applied: the horizontal translation of every root joint stays at its rest
/// value (the actor's collision body leads), the vertical part animates. Model space is Y-up.
pub struct ActorAnimator {
    instance: BehaviorInstance,
    assets: AnimatorAssets,
    bindings: GraphBindings,
    loadout: Loadout,
    locomotion: LocomotionTracker,
    /// The weapon draw handover value, written every tick once a weapon graph was swapped in.
    draw_sync: Option<i32>,
    /// Events for the graph swapped in this tick; it only runs from the next one.
    deferred: Vec<&'static str>,
    /// Graphs whose load report was logged.
    reported_graphs: HashSet<String>,
    previous_pose: Vec<Trs>,
    current_pose: Vec<Trs>,
    /// Rest translation of every joint without a parent.
    roots: Vec<(usize, glam::Vec3)>,
    /// Reused by every tick of the behavior instance.
    output: AnimOutput,
    active_state_path: Vec<Arc<str>>,
}

impl ActorAnimator {
    /// Starts `root` (a graph with a subgraph swap node) with the actor's unarmed subgraph in it.
    pub fn new(
        root: Arc<CompiledBehavior>,
        mut assets: AnimatorAssets,
        bindings: GraphBindings,
    ) -> Result<Self, AnimatorError> {
        let skeleton = Arc::clone(root.skeleton());
        let instance =
            BehaviorInstance::new(root, &mut SubgraphClips::new(assets.clips.as_mut(), &[]));
        instance.clip_report().log("root graph");
        let rest = skeleton.rest_pose().to_vec();
        let mut animator = Self {
            instance,
            assets,
            bindings,
            loadout: Loadout::unarmed(),
            locomotion: LocomotionTracker::default(),
            draw_sync: None,
            deferred: Vec::new(),
            reported_graphs: HashSet::new(),
            previous_pose: rest.clone(),
            current_pose: rest,
            roots: root_joints(&skeleton),
            output: AnimOutput::default(),
            active_state_path: Vec::new(),
        };
        animator.swap_in(&SwapTarget::Unarmed)?;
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
        let mut jump = false;
        for command in commands {
            jump |= *command == ActorCommand::Jump;
            self.loadout.command(command, events);
        }
        let mut slot_events = std::mem::take(&mut self.deferred);
        match self.loadout.plan(&self.bindings, events) {
            Some(SlotAction::Send(event)) => slot_events.push(event),
            Some(SlotAction::Swap(request)) => self.swap(&request, events),
            None => {}
        }

        let mut writes = Vec::new();
        let mut locomotion_events = Vec::new();
        self.locomotion.update(
            &self.bindings,
            signals,
            jump,
            dt,
            &mut writes,
            &mut locomotion_events,
        );
        writes.extend_from_slice(self.bindings.constants);
        if let Some(sync) = self.draw_sync {
            writes.push((self.bindings.weapon.draw_state_sync, sync as f32));
        }
        let names = self.instance.names();
        let typed = typed_writes(names, &writes);
        let mut event_ids = known_events(names, &locomotion_events);
        for &event in &slot_events {
            match names.event_id(event) {
                Some(id) => event_ids.push(id),
                None => warn_once(&format!("actor-unknown-event:{event}"), || {
                    format!("animation: no loaded graph knows the event '{event}'; not sent")
                }),
            }
        }

        self.instance
            .tick_into(dt, &typed, &event_ids, &mut self.output)?;
        let output = &self.output;
        let names = self.instance.names();
        let raised: Vec<&str> = output
            .graph_events
            .iter()
            .map(|&id| names.event_name(id))
            .collect();
        let annotations: Vec<&str> = output
            .annotations
            .iter()
            .map(|annotation| annotation.text.as_str())
            .collect();
        self.loadout
            .observe(&self.bindings, &raised, &annotations, dt, events);
        outputs::translate(
            &self.bindings.annotations,
            &output.annotations,
            &raised,
            events,
        );

        std::mem::swap(&mut self.previous_pose, &mut self.current_pose);
        self.current_pose.clone_from(&output.local_pose);
        for &(joint, rest) in &self.roots {
            let translation = &mut self.current_pose[joint].translation;
            translation.x = rest.x;
            translation.z = rest.z;
        }
        self.active_state_path.clone_from(&output.active_state_path);
        Ok(())
    }

    /// The local pose `alpha` of the way from the previous tick's pose to this tick's.
    pub fn pose(&self, alpha: f32, out: &mut Vec<Trs>) {
        out.clear();
        out.extend_from_slice(&self.current_pose);
        pose_ops::blend(out, &self.previous_pose, &self.current_pose, alpha)
            .expect("both poses follow the behavior's skeleton");
    }

    /// The local pose of the last tick.
    pub fn current_pose(&self) -> &[Trs] {
        &self.current_pose
    }

    pub fn skeleton(&self) -> &Arc<Skeleton> {
        self.instance.behavior().skeleton()
    }

    /// Names of the dominant active states after the last tick, from the root down.
    pub fn active_state_path(&self) -> &[Arc<str>] {
        &self.active_state_path
    }

    fn swap(&mut self, request: &SwapRequest, events: &mut Vec<ActorEvent>) {
        match self.swap_in(&request.target) {
            Ok(()) => {
                if let Some(sync) = request.draw_sync {
                    self.draw_sync = Some(sync);
                }
                self.deferred.extend(request.then_send);
            }
            Err(error) => {
                warn_once(&format!("actor-swap:{error}"), || {
                    format!("animation: {error}; the current graph keeps playing")
                });
                self.loadout.swap_failed(&request.target, events);
            }
        }
    }

    fn swap_in(&mut self, target: &SwapTarget) -> Result<(), AnimatorError> {
        let (situation, label) = match target {
            SwapTarget::Unarmed => (Situation::Unarmed, "unarmed"),
            SwapTarget::Weapon { keywords } => (Situation::Weapon { keywords }, "weapon"),
            SwapTarget::Pipboy => (Situation::Pipboy, "Pip-Boy"),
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
        let graph = subgraph.behavior_graph.clone();
        let anim_paths = subgraph.anim_paths.clone();
        let report = self
            .instance
            .swap_graph(
                &graph,
                self.assets.behaviors.as_mut(),
                &mut SubgraphClips::new(self.assets.clips.as_mut(), &anim_paths),
            )
            .map_err(|source| AnimatorError::Swap {
                situation: label,
                graph: graph.clone(),
                source: Box::new(source),
            })?;
        if self.reported_graphs.insert(graph.clone()) {
            report.log(&graph);
        }
        Ok(())
    }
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
fn typed_writes(names: &NameTable, writes: &[(&'static str, f32)]) -> Vec<(VariableId, Value)> {
    writes
        .iter()
        .filter_map(|&(name, value)| {
            let id = names.variable_id(name)?;
            let typed = match names.variable_type(id) {
                VariableType::Bool => Value::Bool(value != 0.0),
                VariableType::Int8 | VariableType::Int16 | VariableType::Int32 => {
                    Value::Int(value.round() as i32)
                }
                VariableType::Real => Value::Real(value),
                other => {
                    warn_once(&format!("actor-variable-type:{name}"), || {
                        format!(
                            "animation: variable '{name}' is {other:?}, not a number; not written"
                        )
                    });
                    return None;
                }
            };
            Some((id, typed))
        })
        .collect()
}

fn known_events(names: &NameTable, events: &[&'static str]) -> Vec<EventId> {
    events
        .iter()
        .filter_map(|&name| names.event_id(name))
        .collect()
}
