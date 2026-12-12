//! One running behavior: per-node state, variable values, and the tick that turns time, variables
//! and events into a pose.

use std::sync::Arc;

use super::clips::ClipSource;
use super::graph::{CompiledBehavior, NodeId, NodeKind};
use super::names::{EventId, Value, VariableError, VariableId, VariableStore};
use super::report::{GraphReport, Issue};
use super::runtime::{
    Annotation, Ctx, NodeData, NodeState, TickScratch, active_state_path, deactivate_unreached,
    generate, handle_event, visit,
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

pub struct BehaviorInstance {
    behavior: Arc<CompiledBehavior>,
    states: Vec<NodeState>,
    variables: VariableStore,
    clip_report: GraphReport,
    /// Events raised too late in the previous tick to be delivered in it.
    pending: Vec<EventId>,
    pass: u32,
    scratch: TickScratch,
}

impl BehaviorInstance {
    pub fn new(behavior: Arc<CompiledBehavior>, clips: &mut dyn ClipSource) -> Self {
        let states = behavior
            .nodes
            .iter()
            .map(|node| NodeState::new(&node.kind, &node.params))
            .collect();
        let variables = behavior.initial_values.clone();
        let mut instance = Self {
            behavior,
            states,
            variables,
            clip_report: GraphReport::default(),
            pending: Vec::new(),
            pass: 0,
            scratch: TickScratch::default(),
        };
        instance.bind_clips(clips);
        instance
    }

    /// Resolves every clip generator's animation again, e.g. after the animation set changed.
    /// Playing clips keep their time.
    pub fn bind_clips(&mut self, clips: &mut dyn ClipSource) {
        let behavior = Arc::clone(&self.behavior);
        let joint_count = behavior.joint_count();
        self.clip_report = GraphReport::default();
        for (index, node) in behavior.nodes.iter().enumerate() {
            let NodeKind::Clip(clip) = &node.kind else {
                continue;
            };
            let NodeData::Clip(state) = &mut self.states[index].data else {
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
                        self.clip_report.push(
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
                self.clip_report.push(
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
        let mut path = Vec::new();
        active_state_path(&ctx, root, &mut path);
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
