//! One running behavior: per-node state, variable values, and the tick that turns time, variables
//! and events into a pose.

use std::collections::HashMap;
use std::sync::Arc;

use super::clips::{BehaviorResolver, ClipSource};
use super::compile::{CompileError, compile_swapped};
use super::graph::{CompiledBehavior, NodeId, NodeKind};
use super::names::{EventId, NameTable, Value, VariableError, VariableId, VariableStore};
use super::report::{GraphReport, Issue};
use super::runtime::{
    Annotation, Ctx, NodeData, NodeState, SubGraph, TickScratch, active_state_path,
    deactivate_unreached, generate, handle_event, visit,
};
use crate::anim::skeleton::Trs;
use crate::utils::warn_once;

/// Rounds of re-delivering events the graph raised within one tick; events raised in the last
/// round wait for the next tick.
const MAX_EVENT_ROUNDS: usize = 8;

#[derive(Clone, Debug)]
pub struct AnimOutput {
    pub local_pose: Vec<Trs>,
    pub annotations: Vec<Annotation>,
    /// Events the graph raised this tick, in order.
    pub graph_events: Vec<EventId>,
    /// Names of the dominant active states from the root state machine down.
    pub active_state_path: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum SwapError {
    #[error("the root graph has no BSBehaviorGraphSwapGenerator")]
    NoSwapNode,
    #[error("behavior {0:?} could not be resolved")]
    UnresolvedBehavior(String),
    #[error(transparent)]
    Unusable(CompileError),
}

pub struct BehaviorInstance {
    behavior: Arc<CompiledBehavior>,
    states: Vec<NodeState>,
    variables: VariableStore,
    /// The root's names extended by every swapped-in graph.
    names: NameTable,
    /// Graphs compiled for swapping, by normalized behavior name.
    swap_cache: HashMap<String, Arc<CompiledBehavior>>,
    clip_report: GraphReport,
    /// Events raised too late in the previous tick to be delivered in it.
    pending: Vec<EventId>,
    pass: u32,
    scratch: TickScratch,
}

impl BehaviorInstance {
    pub fn new(behavior: Arc<CompiledBehavior>, clips: &mut dyn ClipSource) -> Self {
        let states = new_states(&behavior);
        let variables = behavior.initial_values.clone();
        let names = behavior.names.clone();
        let mut instance = Self {
            behavior,
            states,
            variables,
            names,
            swap_cache: HashMap::new(),
            clip_report: GraphReport::default(),
            pending: Vec::new(),
            pass: 0,
            scratch: TickScratch::default(),
        };
        instance.bind_clips(clips);
        instance
    }

    /// Resolves the root graph's clip generators again, e.g. after the animation set changed.
    /// Playing clips keep their time. Swapped-in graphs are bound by [`Self::swap_graph`].
    pub fn bind_clips(&mut self, clips: &mut dyn ClipSource) {
        self.clip_report = bind_clip_states(&self.behavior, &mut self.states, clips);
    }

    /// Fills every `BSBehaviorGraphSwapGenerator` of the root graph with `raw_behavior_name`,
    /// whose clips `clips` resolves. Compiled graphs are cached per name, so swapping back and
    /// forth only rebinds clips. The swap takes effect at the next tick as a hard switch: the old
    /// graph deactivates and the new one starts fresh, reading variables written in that tick.
    /// Returns the swapped graph's load and clip issues.
    pub fn swap_graph(
        &mut self,
        raw_behavior_name: &str,
        behaviors: &mut dyn BehaviorResolver,
        clips: &mut dyn ClipSource,
    ) -> Result<GraphReport, SwapError> {
        let swap_nodes: Vec<usize> = self
            .behavior
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| matches!(node.kind, NodeKind::GraphSwap))
            .map(|(index, _)| index)
            .collect();
        if swap_nodes.is_empty() {
            return Err(SwapError::NoSwapNode);
        }
        let compiled = self.compiled_swap(raw_behavior_name, behaviors)?;
        let mut report = compiled.report.clone();
        let mut states = new_states(&compiled);
        report.extend(&bind_clip_states(&compiled, &mut states, clips));
        for index in swap_nodes {
            if let NodeData::Swap(swap) = &mut self.states[index].data {
                swap.next = Some(SubGraph {
                    behavior: Arc::clone(&compiled),
                    states: states.clone(),
                });
            }
        }
        Ok(report)
    }

    fn compiled_swap(
        &mut self,
        raw_behavior_name: &str,
        behaviors: &mut dyn BehaviorResolver,
    ) -> Result<Arc<CompiledBehavior>, SwapError> {
        let key = raw_behavior_name.replace('\\', "/").to_lowercase();
        if let Some(compiled) = self.swap_cache.get(&key) {
            return Ok(Arc::clone(compiled));
        }
        let file = behaviors
            .behavior(raw_behavior_name)
            .ok_or_else(|| SwapError::UnresolvedBehavior(raw_behavior_name.to_owned()))?;
        let compiled = Arc::new(
            compile_swapped(
                &file,
                &self.behavior,
                &self.names,
                &self.variables,
                behaviors,
            )
            .map_err(SwapError::Unusable)?,
        );
        self.names = compiled.names.clone();
        self.variables = compiled.initial_values.clone();
        self.swap_cache.insert(key, Arc::clone(&compiled));
        Ok(compiled)
    }

    /// Names of the root graph and of every graph swapped in so far; ids in [`AnimOutput`] and
    /// in [`Self::variables`] refer to this table.
    pub fn names(&self) -> &NameTable {
        &self.names
    }

    /// Animations that could not be bound; their generators yield no pose.
    pub fn clip_report(&self) -> &GraphReport {
        &self.clip_report
    }

    pub fn behavior(&self) -> &Arc<CompiledBehavior> {
        &self.behavior
    }

    pub fn variables(&self) -> &VariableStore {
        &self.variables
    }

    /// Applies `variable_writes`, delivers `events_in`, advances by `dt` seconds and builds the
    /// pose. A write of the wrong kind fails the tick before anything changes.
    pub fn tick(
        &mut self,
        dt: f32,
        variable_writes: &[(VariableId, Value)],
        events_in: &[EventId],
    ) -> Result<AnimOutput, VariableError> {
        for &(id, value) in variable_writes {
            self.variables.check_variable(id, value)?;
        }
        for &(id, value) in variable_writes {
            self.variables.set_variable(id, value)?;
        }
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        let behavior = Arc::clone(&self.behavior);
        let root = behavior.root;
        self.scratch.raised.clear();
        self.scratch.all_raised.clear();
        self.scratch.delivered.clear();
        self.scratch.annotations.clear();
        let mut queue = std::mem::take(&mut self.pending);
        queue.extend_from_slice(events_in);

        let mut ctx = Ctx {
            behavior: &behavior,
            states: &mut self.states,
            vars: &mut self.variables,
            scratch: &mut self.scratch,
            pass: self.pass,
        };
        if !ctx.states[root.index()].active {
            run_pass(&mut ctx, root, 0.0);
            queue.append(&mut ctx.scratch.raised);
        }
        deliver(&mut ctx, root, queue);
        run_pass(&mut ctx, root, dt);
        for _ in 0..MAX_EVENT_ROUNDS {
            let raised = std::mem::take(&mut ctx.scratch.raised);
            if raised.is_empty() {
                break;
            }
            deliver(&mut ctx, root, raised);
            run_pass(&mut ctx, root, 0.0);
        }
        let leftover = std::mem::take(&mut ctx.scratch.raised);
        if !leftover.is_empty() {
            warn_once(
                &format!("behavior-event-rounds:{}", behavior.graph_files[0]),
                || {
                    format!(
                        "behavior: {}: events still raised after {MAX_EVENT_ROUNDS} rounds; the rest wait for the next tick",
                        behavior.graph_files[0]
                    )
                },
            );
        }

        let mut pose = ctx.scratch.pool.take(&behavior.rest_pose);
        generate(&mut ctx, root, &mut pose);
        if let Err(error) = pose.resolve_additive(&behavior.rest_pose) {
            warn_once(
                &format!("behavior-root-additive:{}", behavior.graph_files[0]),
                || {
                    format!(
                        "behavior: {}: additive root output failed to apply: {error}",
                        behavior.graph_files[0]
                    )
                },
            );
        }
        let mut path = Vec::new();
        active_state_path(ctx.view(), root, &mut path);
        self.pass = ctx.pass;
        self.pending = leftover;
        Ok(AnimOutput {
            local_pose: pose.local,
            annotations: std::mem::take(&mut self.scratch.annotations),
            graph_events: std::mem::take(&mut self.scratch.all_raised),
            active_state_path: path,
        })
    }
}

fn new_states(behavior: &CompiledBehavior) -> Vec<NodeState> {
    behavior
        .nodes
        .iter()
        .map(|node| NodeState::new(&node.kind, &node.params))
        .collect()
}

/// Binds the clip generators of `behavior` in `states` and reports what could not be bound.
fn bind_clip_states(
    behavior: &CompiledBehavior,
    states: &mut [NodeState],
    clips: &mut dyn ClipSource,
) -> GraphReport {
    let mut report = GraphReport::default();
    let joint_count = behavior.joint_count();
    for (index, node) in behavior.nodes.iter().enumerate() {
        let NodeKind::Clip(clip) = &node.kind else {
            continue;
        };
        let NodeData::Clip(state) = &mut states[index].data else {
            continue;
        };
        let file = behavior.file_of(NodeId(index as u32));
        let animation = clip.animation.as_deref().unwrap_or_default();
        let bound = clip
            .animation
            .as_deref()
            .and_then(|name| clips.clip(name))
            .filter(|bound| {
                let joints = bound.binding.joint_count();
                if joints != joint_count {
                    report.push(
                        file,
                        Some(node.label.clone()),
                        Issue::ClipSkeletonMismatch {
                            animation: animation.to_owned(),
                            joints,
                            expected: joint_count,
                        },
                    );
                }
                joints == joint_count
            });
        if bound.is_none() {
            report.push(
                file,
                Some(node.label.clone()),
                Issue::UnresolvedClip {
                    animation: animation.to_owned(),
                },
            );
        }
        let time = state.time;
        state.bind(bound);
        state.time = time;
    }
    report
}

fn run_pass(ctx: &mut Ctx<'_>, root: NodeId, dt: f32) {
    ctx.pass = ctx.pass.wrapping_add(1);
    visit(ctx, root, dt);
    deactivate_unreached(ctx);
}

fn deliver(ctx: &mut Ctx<'_>, root: NodeId, events: Vec<EventId>) {
    for event in events {
        ctx.scratch.delivered.push(event);
        handle_event(ctx, root, event);
    }
}
