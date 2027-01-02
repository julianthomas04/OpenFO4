//! One running behavior: per-node state, variable values, and the tick that turns time, variables
//! and events into a pose.

use std::collections::HashMap;
use std::sync::Arc;

use super::clips::{BehaviorResolver, BoundClip, ClipSource};
use super::compile::{CompileError, compile_swapped};
use super::graph::{CompiledBehavior, NodeId, NodeKind};
use super::names::{EventId, NameTable, Value, VariableError, VariableId, VariableStore};
use super::report::{GraphReport, Issue};
use super::runtime::{
    ActiveClip, Annotation, Ctx, GraphPlace, Handover, NodeData, NodeState, PendingSwap,
    RootMotionStep, SubGraph, TickScratch, active_state_path, active_state_tag,
    deactivate_unreached, generate, handle_event, marker_events, visit,
};
use crate::anim::skeleton::Trs;
use crate::random::{RandomSource, SplitMix64};
use crate::utils::{first_time, warn_once};

/// The longest step one tick takes. An engine guard, not game data: a longer frame is a stall or a
/// caller bug, and stepping integrators (damping, timers) across it would overflow or jump.
const MAX_TICK_SECONDS: f32 = 10.0;

/// Rounds of re-delivering events the graph raised within one tick; events raised in the last
/// round wait for the next tick.
const MAX_EVENT_ROUNDS: usize = 8;

#[derive(Clone, Debug, Default)]
pub struct AnimOutput {
    pub local_pose: Vec<Trs>,
    pub annotations: Vec<Annotation>,
    /// The single-play clips with a root motion table that played this tick, in node order, with
    /// the clip times they went between.
    pub root_motion: Vec<RootMotionStep>,
    /// Events the graph raised this tick, in order.
    pub graph_events: Vec<EventId>,
    /// Names of the dominant active states from the root state machine down.
    pub active_state_path: Vec<Arc<str>>,
    /// The state the active `BSiStateTaggingGenerator` of the highest priority tags (`iState`);
    /// `None` while none is active.
    pub tagged_state: Option<i32>,
}

/// Which annotations [`AnimOutput::raised_names`] lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotationFilter {
    /// The player must switch to world behaviour graphs' "without event" filter once
    /// `Annotation.event` exists, or a name raised as both is delivered twice.
    All,
}

impl AnimOutput {
    /// What the tick raised, as the raw names scripts register for: first every graph event in the
    /// order it was raised, then the kept annotations' texts in time order.
    pub fn raised_names<'a>(
        &'a self,
        names: &'a NameTable,
        annotations: AnnotationFilter,
    ) -> impl Iterator<Item = &'a str> + 'a {
        let events = self.graph_events.iter().map(|&id| names.event_name(id));
        let texts = self
            .annotations
            .iter()
            .filter(move |_| match annotations {
                AnnotationFilter::All => true,
            })
            .map(|annotation| annotation.text.as_str());
        events.chain(texts)
    }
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

/// How the graph a swap replaces gives way to the new one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SwapBlend<'e> {
    /// The new graph replaces the old at once.
    Immediate,
    /// The old graph plays on, neither receiving nor raising events, while its pose fades
    /// linearly into the new graph's over the given seconds; zero or less switches at once.
    Linear(f32),
    /// The old graph gives way as the transition the named event takes in the new graph says,
    /// once the caller has sent the event: it plays on while its pose fades into the new graph's
    /// over that transition's blend, as the state the transition leaves would. Without such a
    /// transition, or with an event no graph knows, the new graph replaces the old at once.
    EntryTransition(&'e str),
}

/// What a channel shows that no generator animates in a tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UnanimatedChannels {
    /// The reference pose.
    #[default]
    Rest,
    /// The value the instance showed last; the reference pose before the first tick.
    HoldLast,
}

impl UnanimatedChannels {
    /// The pose such channels keep: `last` when they hold, none when they return to rest.
    fn held(self, last: &[Trs]) -> Option<&[Trs]> {
        match self {
            Self::Rest => None,
            Self::HoldLast => Some(last),
        }
    }
}

pub struct BehaviorInstance {
    behavior: Arc<CompiledBehavior>,
    unanimated: UnanimatedChannels,
    /// The last tick's pose, which the channels no generator animates keep in
    /// [`UnanimatedChannels::HoldLast`].
    held_pose: Vec<Trs>,
    states: Vec<NodeState>,
    variables: VariableStore,
    /// Each variable's initial value, as the first graph that declares it gives it.
    initial_values: Vec<Value>,
    /// The root's names extended by every swapped-in graph.
    names: NameTable,
    /// Graphs compiled for swapping, by normalized behavior name.
    swap_cache: HashMap<String, Arc<CompiledBehavior>>,
    clip_report: GraphReport,
    pass: u32,
    /// Counts ticks, so modifiers can run once per tick.
    tick: u64,
    /// Counts event deliveries, so a node handles each event once.
    delivery: u64,
    scratch: TickScratch,
    /// Decides the graph's random choices (random start states); owned so that two instances
    /// never draw from one sequence.
    rng: Box<dyn RandomSource + Send>,
    /// Events the next tick delivers after its first pass, once a graph swapped in runs.
    after_advance: Vec<EventId>,
}

impl BehaviorInstance {
    /// `seed` fixes every random choice the graph makes: equal seeds replay the same choices, so
    /// instances that should differ (actors) are given different seeds.
    pub fn new(behavior: Arc<CompiledBehavior>, seed: u64, clips: &mut dyn ClipSource) -> Self {
        let states = new_states(&behavior);
        let variables = behavior.initial_values.clone();
        let initial_values = all_values(&variables);
        let names = behavior.names.clone();
        let held_pose = behavior.rest_pose.clone();
        let mut instance = Self {
            behavior,
            unanimated: UnanimatedChannels::Rest,
            held_pose,
            states,
            variables,
            initial_values,
            names,
            swap_cache: HashMap::new(),
            clip_report: GraphReport::default(),
            tick: 0,
            delivery: 0,
            pass: 0,
            scratch: TickScratch::default(),
            rng: Box::new(SplitMix64::new(seed)),
            after_advance: Vec::new(),
        };
        instance.bind_clips(clips);
        instance
    }

    /// Sets what the channels no generator animates show from the next tick on; held channels
    /// start from the reference pose.
    pub fn set_unanimated_channels(&mut self, unanimated: UnanimatedChannels) {
        self.unanimated = unanimated;
        self.held_pose.clone_from(&self.behavior.rest_pose);
    }

    /// Scripts the graph's random choices; the seed given to [`Self::new`] no longer matters.
    #[cfg(test)]
    pub fn replace_random_source(&mut self, rng: impl RandomSource + Send + 'static) {
        self.rng = Box::new(rng);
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
    /// Every variable the new graph does not declare goes back to its initial value now, and again
    /// once a replaced graph that plays on through a blend stops, as vanilla's weapon graph finds
    /// `iSyncWeaponDrawState` at its initial value after the Pip-Boy graph, which does not declare
    /// it, stood in between.
    /// Returns the swapped graph's load and clip issues.
    pub fn swap_graph(
        &mut self,
        raw_behavior_name: &str,
        behaviors: &mut dyn BehaviorResolver,
        clips: &mut dyn ClipSource,
    ) -> Result<GraphReport, SwapError> {
        self.swap_graph_blending(raw_behavior_name, behaviors, clips, SwapBlend::Immediate)
    }

    /// [`Self::swap_graph`], with the old graph giving way as `blend` says.
    pub fn swap_graph_blending(
        &mut self,
        raw_behavior_name: &str,
        behaviors: &mut dyn BehaviorResolver,
        clips: &mut dyn ClipSource,
        blend: SwapBlend<'_>,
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
        let handover = self.handover(blend);
        let resets = self.undeclared_initials(&compiled);
        self.reset(&resets);
        let mut report = compiled.report.clone();
        let mut states = new_states(&compiled);
        report.extend(&bind_clip_states(&compiled, &mut states, clips));
        for index in swap_nodes {
            if let NodeData::Swap(swap) = &mut self.states[index].data {
                swap.next = Some(PendingSwap {
                    graph: SubGraph {
                        behavior: Arc::clone(&compiled),
                        states: states.clone(),
                    },
                    handover,
                    resets: Arc::clone(&resets),
                });
            }
        }
        Ok(report)
    }

    fn handover(&self, blend: SwapBlend<'_>) -> Handover {
        match blend {
            SwapBlend::Immediate => Handover::Immediate,
            SwapBlend::Linear(seconds) => Handover::Linear(seconds),
            SwapBlend::EntryTransition(name) => {
                if let Some(event) = self.names.event_id(name) {
                    return Handover::EntryTransition(event);
                }
                warn_once(&format!("behavior-swap-entry:{name}"), || {
                    format!(
                        "behavior: no loaded graph knows the entry event '{name}'; the swap switches at once"
                    )
                });
                Handover::Immediate
            }
        }
    }

    fn compiled_swap(
        &mut self,
        raw_behavior_name: &str,
        behaviors: &mut dyn BehaviorResolver,
    ) -> Result<Arc<CompiledBehavior>, SwapError> {
        let key = behaviors.identity(None, raw_behavior_name);
        if let Some(compiled) = self.swap_cache.get(&key) {
            return Ok(Arc::clone(compiled));
        }
        let file = behaviors
            .behavior(None, raw_behavior_name)
            .ok_or_else(|| SwapError::UnresolvedBehavior(raw_behavior_name.to_owned()))?;
        let compiled = Arc::new(
            compile_swapped(
                &file,
                &key,
                &self.behavior,
                &self.names,
                &self.variables,
                behaviors,
            )
            .map_err(SwapError::Unusable)?,
        );
        if first_time(&format!("behavior-swap-payloads:{key}")) {
            compiled.log_dropped_payloads(raw_behavior_name);
        }
        self.names = compiled.names.clone();
        self.variables = compiled.initial_values.clone();
        // Variables new to the instance hold their declared initial values in the fresh store.
        let known = self.initial_values.len();
        self.initial_values
            .extend(all_values(&self.variables).into_iter().skip(known));
        self.swap_cache.insert(key, Arc::clone(&compiled));
        Ok(compiled)
    }

    /// The initial value of every variable `incoming` does not declare.
    fn undeclared_initials(&self, incoming: &CompiledBehavior) -> Arc<[(VariableId, Value)]> {
        self.initial_values
            .iter()
            .enumerate()
            .map(|(index, &initial)| (VariableId(index as u32), initial))
            .filter(|(id, _)| incoming.declared_variables.binary_search(id).is_err())
            .collect()
    }

    fn reset(&mut self, resets: &[(VariableId, Value)]) {
        for &(id, initial) in resets {
            if let Err(error) = self.variables.set_variable(id, initial) {
                warn_once(&format!("behavior-swap-reset:{}", id.0), || {
                    format!(
                        "behavior: variable '{}' cannot go back to its initial value on a swap: {error}",
                        self.names.variable_name(id)
                    )
                });
            }
        }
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

    /// The active clip generators, across swapped-in graphs.
    pub fn active_clip_states(&self) -> Vec<ActiveClip> {
        let mut clips = Vec::new();
        super::runtime::active_clips(
            super::runtime::View {
                behavior: &self.behavior,
                states: &self.states,
            },
            &mut clips,
        );
        clips
    }

    /// Names of the active clip generators, across swapped-in graphs; unnamed clips are left out.
    #[cfg(test)]
    pub fn active_clips(&self) -> Vec<String> {
        self.active_clip_states()
            .into_iter()
            .filter_map(|clip| clip.name)
            .collect()
    }

    /// The longest any active single-play clip still plays, in seconds; `None` without one.
    pub fn single_play_left(&self) -> Option<f32> {
        self.active_clip_states()
            .into_iter()
            .filter_map(|clip| clip.single_play_left)
            .reduce(f32::max)
    }

    /// Whether the running graphs are in a state they leave on `event`: the current state of an
    /// active state machine, across swapped-in graphs, has a transition on it, its own or a
    /// wildcard of the machine. Transition conditions are not considered.
    pub fn in_state_left_on(&self, event: EventId) -> bool {
        super::runtime::in_state_left_on(
            super::runtime::View {
                behavior: &self.behavior,
                states: &self.states,
            },
            event,
        )
    }

    /// Whether a state machine or selector, across swapped-in graphs, is still cross-fading
    /// between two children: the pose is changing even when every clip holds its end.
    pub fn is_blending(&self) -> bool {
        super::runtime::is_blending(super::runtime::View {
            behavior: &self.behavior,
            states: &self.states,
        })
    }

    pub fn variables(&self) -> &VariableStore {
        &self.variables
    }

    /// Puts the variable back to the initial value the root graph declares for it, as a graph
    /// that starts without anyone having written the variable would read it. Returns whether the
    /// root graph declares the variable; a variable only a swapped-in graph declares is left as
    /// it is.
    pub fn reset_variable(&mut self, id: VariableId) -> Result<bool, VariableError> {
        let Some(initial) = self.behavior.initial_values.get_variable(id) else {
            return Ok(false);
        };
        self.variables.set_variable(id, initial)?;
        Ok(true)
    }

    /// Delivers `event` in the next tick after its first pass, in the event rounds that follow
    /// it: a graph just swapped in starts running in that pass, so the event reaches it before
    /// the tick's pose is built, as an event raised by the graph itself would.
    pub fn raise_after_advance(&mut self, event: EventId) {
        self.after_advance.push(event);
    }

    /// Applies `variable_writes`, delivers `events_in`, advances by `dt` seconds and builds the
    /// pose. A write of the wrong kind or a non-finite value fails the tick before anything
    /// changes. Allocates a fresh output; per-frame callers should use [`Self::tick_into`].
    pub fn tick(
        &mut self,
        dt: f32,
        variable_writes: &[(VariableId, Value)],
        events_in: &[EventId],
    ) -> Result<AnimOutput, VariableError> {
        let mut output = AnimOutput::default();
        self.tick_into(dt, variable_writes, events_in, &mut output)?;
        Ok(output)
    }

    /// [`Self::tick`] into a caller-owned output whose buffers are reused from tick to tick.
    pub fn tick_into(
        &mut self,
        dt: f32,
        variable_writes: &[(VariableId, Value)],
        events_in: &[EventId],
        out: &mut AnimOutput,
    ) -> Result<(), VariableError> {
        for &(id, value) in variable_writes {
            self.variables.check_variable(id, value)?;
        }
        for &(id, value) in variable_writes {
            self.variables.set_variable(id, value)?;
        }
        let dt = if dt.is_finite() {
            dt.clamp(0.0, MAX_TICK_SECONDS)
        } else {
            0.0
        };
        let behavior = Arc::clone(&self.behavior);
        let root = behavior.root;
        self.tick += 1;
        // `raised` keeps what the last tick could not deliver; it goes first.
        self.scratch.all_raised.clear();
        self.scratch.delivered.clear();
        self.scratch.annotations.clear();
        self.scratch.root_motion.clear();
        self.scratch.raised.extend_from_slice(events_in);

        let mut ctx = Ctx {
            behavior: &behavior,
            states: &mut self.states,
            vars: &mut self.variables,
            scratch: &mut self.scratch,
            rng: &mut *self.rng,
            pass: self.pass,
            tick: self.tick,
            delivery: self.delivery,
            run_modifiers: false,
            copy_inputs: false,
            held: self.unanimated.held(&self.held_pose),
            place: GraphPlace::Root,
        };
        if !ctx.states[root.index()].active {
            run_pass(&mut ctx, root, 0.0);
        }
        ctx.run_modifiers = true;
        deliver_raised(&mut ctx, root);
        ctx.copy_inputs = true;
        run_pass(&mut ctx, root, dt);
        ctx.copy_inputs = false;
        ctx.scratch.raised.append(&mut self.after_advance);
        for _ in 0..MAX_EVENT_ROUNDS {
            if ctx.scratch.raised.is_empty() {
                break;
            }
            deliver_raised(&mut ctx, root);
            run_pass(&mut ctx, root, 0.0);
        }
        if !ctx.scratch.raised.is_empty() {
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

        let base = ctx.base();
        let mut pose = ctx.scratch.pool.take(base);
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
        out.local_pose.clear();
        out.local_pose.extend_from_slice(&pose.local);
        ctx.scratch.pool.give(pose);
        out.active_state_path.clear();
        active_state_path(ctx.view(), root, &mut out.active_state_path);
        out.tagged_state = active_state_tag(ctx.view()).map(|tag| tag.state);
        self.pass = ctx.pass;
        self.delivery = ctx.delivery;
        out.annotations.clear();
        std::mem::swap(&mut out.annotations, &mut self.scratch.annotations);
        out.root_motion.clear();
        std::mem::swap(&mut out.root_motion, &mut self.scratch.root_motion);
        out.graph_events.clear();
        std::mem::swap(&mut out.graph_events, &mut self.scratch.all_raised);
        if self.unanimated == UnanimatedChannels::HoldLast {
            self.held_pose.copy_from_slice(&out.local_pose);
        }
        Ok(())
    }
}

fn all_values(store: &VariableStore) -> Vec<Value> {
    (0..store.variable_count())
        .map(|index| store.variable(VariableId(index as u32)))
        .collect()
}

fn new_states(behavior: &CompiledBehavior) -> Vec<NodeState> {
    behavior
        .nodes
        .iter()
        .map(|node| NodeState::new(&node.kind, &node.params))
        .collect()
}

/// Why a clip generator's animation cannot be bound to the skeleton of its graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ClipBindFault {
    #[error("the clip source has no such animation")]
    NotFound,
    #[error("the animation has {found} joints and the skeleton {expected}")]
    JointCountMismatch { found: usize, expected: usize },
}

impl ClipBindFault {
    fn issue_of(self, animation: String) -> Issue {
        match self {
            Self::NotFound => Issue::UnresolvedClip { animation },
            Self::JointCountMismatch { found, expected } => Issue::ClipSkeletonMismatch {
                animation,
                joints: found,
                expected,
            },
        }
    }
}

impl CompiledBehavior {
    /// The clip `animation` names, bound the way a clip generator of this graph binds it: it must
    /// come from `clips` and have the graph's joint count.
    pub fn bind_clip(
        &self,
        animation: Option<&str>,
        clips: &mut dyn ClipSource,
    ) -> Result<BoundClip, ClipBindFault> {
        let bound = animation
            .and_then(|name| clips.clip(name))
            .ok_or(ClipBindFault::NotFound)?;
        let found = bound.binding.joint_count();
        let expected = self.joint_count();
        if found == expected {
            Ok(bound)
        } else {
            Err(ClipBindFault::JointCountMismatch { found, expected })
        }
    }
}

/// Binds the clip generators of `behavior` in `states` and reports what could not be bound.
fn bind_clip_states(
    behavior: &CompiledBehavior,
    states: &mut [NodeState],
    clips: &mut dyn ClipSource,
) -> GraphReport {
    let mut report = GraphReport::default();
    for (index, node) in behavior.nodes.iter().enumerate() {
        let requested = match &node.kind {
            NodeKind::Clip(clip) => clip.animation.as_deref(),
            NodeKind::Sequence(sequence) => sequence.sequence.as_deref(),
            _ => continue,
        };
        let NodeData::Clip(state) = &mut states[index].data else {
            continue;
        };
        let file = behavior.file_of(NodeId(index as u32));
        let bound = match behavior.bind_clip(requested, clips) {
            Ok(bound) => Some(bound),
            Err(fault) => {
                let animation = requested.unwrap_or_default().to_owned();
                report.push(file, Some(node.label.clone()), fault.issue_of(animation));
                None
            }
        };
        let raises_events = matches!(node.kind, NodeKind::Sequence(_));
        let marker_events = match &bound {
            Some(bound) if raises_events => marker_events(&bound.clip, &behavior.names),
            _ => Vec::new(),
        };
        let time = state.time;
        state.bind(bound, marker_events);
        state.time = time;
    }
    report
}

fn run_pass(ctx: &mut Ctx<'_>, root: NodeId, dt: f32) {
    ctx.pass = ctx.pass.wrapping_add(1);
    visit(ctx, root, dt);
    deactivate_unreached(ctx);
}

/// Delivers everything raised so far; what the delivery raises waits for the next round.
fn deliver_raised(ctx: &mut Ctx<'_>, root: NodeId) {
    std::mem::swap(&mut ctx.scratch.raised, &mut ctx.scratch.delivering);
    for index in 0..ctx.scratch.delivering.len() {
        let event = ctx.scratch.delivering[index];
        ctx.delivery += 1;
        ctx.scratch.delivered.push(event);
        handle_event(ctx, root, event);
    }
    ctx.scratch.delivering.clear();
}
