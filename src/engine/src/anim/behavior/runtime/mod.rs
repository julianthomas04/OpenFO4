//! Per-node runtime: activation tracking, event delivery, time advance and the bottom-up pose
//! build. Every pass marks the nodes it reaches; active nodes a pass did not reach are deactivated.

mod blender;
mod clip;
mod earlier;
mod fade;
mod layered;
mod modifiers;
mod pose_buf;
mod query;
mod state_machine;
mod swap;

use super::graph::{CompiledBehavior, NodeId, NodeKind, Role};
use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::Arc;

use super::format::PlaybackMode;
use super::names::{EventId, MaskId, PointerTarget, StoreRefused, Value, ValueSlot, VariableStore};
use crate::anim::clip::Clip;
use crate::anim::pose_ops::BoneWeights;
use crate::anim::skeleton::Trs;
use crate::random::RandomSource;
use crate::utils::{debug_once, warn_once};
use clip::Crossed;
pub(super) use clip::{ClipState, marker_events};
pub(super) use pose_buf::{PoseBuf, PosePool};
pub use query::ActiveClip;
pub(super) use query::{
    View, active_clips, active_state_path, active_state_tag, entered_path, in_state_left_on,
    is_blending, plays_forwards, takes_event_without_condition,
};
pub(super) use swap::{Handover, PendingSwap, SubGraph, SwapState};

/// A clip marker crossed this tick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Annotation {
    pub text: String,
    /// Name of the clip the marker belongs to.
    pub clip: String,
    /// The graph event the marker raised: only the markers of a sequence generator's clip raise
    /// one, when the text names an event ignoring ASCII case (see [`marker_events`]).
    pub event: Option<EventId>,
}

/// How far a single-play clip with a root motion table went in a tick: the table gives the body
/// the difference of its values at the two clip times.
#[derive(Clone, Debug)]
pub struct RootMotionStep {
    pub clip: Arc<Clip>,
    pub from: f32,
    pub to: f32,
}

#[derive(Clone, Debug)]
pub(super) enum NodeData {
    None,
    Clip(ClipState),
    StateMachine(state_machine::MachineState),
    Selector(state_machine::SelectorState),
    Blender(blender::BlenderState),
    Modifier(modifiers::ModifierState),
    Swap(SwapState),
    Cyclic(layered::CyclicState),
}

#[derive(Clone, Debug)]
pub(super) struct NodeState {
    pub active: bool,
    last_pass: u32,
    /// The pass that last advanced the node. A pass can reach a node without advancing it (a
    /// synced blend starts a child at the shared phase first), so this is kept apart from
    /// `last_pass`.
    last_advanced_pass: u32,
    /// The tick a modifier last ran in: modifiers run at most once per tick, however many
    /// event rounds the tick takes.
    last_run_tick: u64,
    /// The event delivery this node last handled (see [`Ctx::delivery`]).
    last_delivery: u64,
    /// Bindings stop updating `params` while set (a frozen cyclic blend).
    inputs_frozen: bool,
    /// Current values of the bindable members.
    pub params: Vec<f32>,
    pub data: NodeData,
}

impl NodeState {
    pub fn new(kind: &NodeKind, params: &[f32]) -> Self {
        let data = match kind {
            NodeKind::Clip(_) | NodeKind::Sequence(_) => NodeData::Clip(ClipState::default()),
            NodeKind::StateMachine(_) => {
                NodeData::StateMachine(state_machine::MachineState::default())
            }
            NodeKind::Selector(_) => NodeData::Selector(state_machine::SelectorState::default()),
            NodeKind::Blender(_) => NodeData::Blender(blender::BlenderState::default()),
            NodeKind::GraphSwap => NodeData::Swap(SwapState::default()),
            NodeKind::CyclicBlendTransition { .. } => {
                NodeData::Cyclic(layered::CyclicState::default())
            }
            kind if kind.role() == Role::Modifier => {
                NodeData::Modifier(modifiers::ModifierState::new(kind))
            }
            _ => NodeData::None,
        };
        Self {
            active: false,
            last_pass: 0,
            last_advanced_pass: 0,
            last_run_tick: 0,
            last_delivery: 0,
            inputs_frozen: false,
            params: params.to_vec(),
            data,
        }
    }

    /// The state of a fresh, inactive instance of the same node, bound to the same clip. `None`
    /// for a graph swap, whose swapped-in graph cannot be started afresh from here.
    fn restarted(&self, kind: &NodeKind, params: &[f32]) -> Option<Self> {
        let mut fresh = Self::new(kind, params);
        match (&self.data, &mut fresh.data) {
            (NodeData::Swap(_), _) => return None,
            (NodeData::Clip(running), NodeData::Clip(clip)) => clip.bind_like(running),
            _ => {}
        }
        Some(fresh)
    }
}

/// Buffers one tick fills.
#[derive(Debug, Default)]
pub(super) struct TickScratch {
    /// Raised and not yet delivered.
    pub raised: Vec<EventId>,
    /// The round of events being delivered.
    pub delivering: Vec<EventId>,
    /// Everything raised this tick, in order.
    pub all_raised: Vec<EventId>,
    /// Everything delivered this tick; expressions can test for an event.
    pub delivered: Vec<EventId>,
    pub annotations: Vec<Annotation>,
    pub root_motion: Vec<RootMotionStep>,
    pub pool: PosePool,
    /// (behavior, node, topic) warnings already logged by this instance.
    warned: RefCell<HashSet<(usize, NodeId, &'static str)>>,
    /// Marker indices one clip crossed in its current advance.
    crossed_markers: Vec<usize>,
    /// Per-joint "animated" flags of the clip being sampled.
    animated: Vec<bool>,
}

/// How much tick output existed at some point, so output produced after it can be discarded.
#[derive(Clone, Copy, Debug)]
struct OutputMark {
    raised: usize,
    all_raised: usize,
    annotations: usize,
    root_motion: usize,
}

/// Where a graph runs in the tree of swaps; only the graph a swap currently shows moves a body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GraphPlace {
    /// The instance's root graph, outside every swap.
    Root,
    /// The graph a swap shows now, and the graphs inside it that no swap fades out.
    Current,
    /// A graph a blended swap replaced and fades out, and everything inside it.
    Outgoing,
}

impl GraphPlace {
    /// The place of the graph a swap node in a graph at self shows now.
    pub(super) fn shown_below(self) -> Self {
        match self {
            Self::Outgoing => Self::Outgoing,
            Self::Root | Self::Current => Self::Current,
        }
    }
}

pub(super) struct Ctx<'a> {
    pub behavior: &'a CompiledBehavior,
    pub states: &'a mut [NodeState],
    pub vars: &'a mut VariableStore,
    pub scratch: &'a mut TickScratch,
    /// The instance's random source, shared by every graph swapped into it.
    /// `'static`, so the context stays covariant in `'a`.
    pub rng: &'a mut (dyn RandomSource + 'static),
    pub pass: u32,
    /// Identifies the tick; starts at 1.
    pub tick: u64,
    /// Identifies the delivery of one event from the root. A node that several active parents
    /// reach (vanilla's weapon graph puts its default state machine under the default state and
    /// under every jump blend) is one node and handles each event once.
    pub delivery: u64,
    /// False in a tick's activation pass, which only starts nodes; modifiers run later.
    pub run_modifiers: bool,
    /// True only in a tick's time-advancing pass. Bound members take their variables once per
    /// tick and when their node activates, not again in the event rounds after it: a member bound
    /// to a variable a modifier writes later in the tick keeps last tick's value whether or not the
    /// graph raised an event, as vanilla's look sway shows (no frozen frame at a graph event).
    pub copy_inputs: bool,
    /// The pose the instance last showed, when channels no generator animates hold it; `None`
    /// when they return to the reference pose.
    pub held: Option<&'a [Trs]>,
    pub place: GraphPlace,
}

impl<'a> Ctx<'a> {
    /// What a channel no generator animates shows: the held pose, or else the reference pose.
    pub fn base(&self) -> &'a [Trs] {
        self.held.unwrap_or(&self.behavior.rest_pose)
    }

    fn kind(&self, id: NodeId) -> &'a NodeKind {
        &self.behavior.node(id).kind
    }

    fn state(&mut self, id: NodeId) -> &mut NodeState {
        &mut self.states[id.index()]
    }

    fn param(&self, id: NodeId, param: usize) -> f32 {
        self.states[id.index()].params[param]
    }

    pub fn raise(&mut self, event: EventId) {
        self.scratch.raised.push(event);
        self.scratch.all_raised.push(event);
    }

    fn raise_all(&mut self, events: &[EventId]) {
        for &event in events {
            self.raise(event);
        }
    }

    fn output_mark(&self) -> OutputMark {
        OutputMark {
            raised: self.scratch.raised.len(),
            all_raised: self.scratch.all_raised.len(),
            annotations: self.scratch.annotations.len(),
            root_motion: self.scratch.root_motion.len(),
        }
    }

    fn discard_output_since(&mut self, mark: OutputMark) {
        self.discard_events_since(mark);
        self.scratch.annotations.truncate(mark.annotations);
        self.scratch.root_motion.truncate(mark.root_motion);
    }

    fn discard_events_since(&mut self, mark: OutputMark) {
        self.scratch.raised.truncate(mark.raised);
        self.scratch.all_raised.truncate(mark.all_raised);
    }

    fn event_delivered(&self, event: EventId) -> bool {
        self.scratch.delivered.contains(&event)
    }

    /// Writes output `output` of node `id` to every variable bound to it.
    fn write_output(&mut self, id: NodeId, output: usize, value: f32) {
        let behavior = self.behavior;
        for binding in &behavior.node(id).outputs {
            if binding.output == output {
                self.store(id, binding.target, value);
            }
        }
    }

    /// Writes a value node `id` computed into a variable; a NaN or infinity is refused.
    fn store(&mut self, id: NodeId, slot: ValueSlot, value: f32) {
        if let Err(StoreRefused::NonFinite) = self.vars.set_scalar(slot, value) {
            self.warn_node(id, "non-finite", || {
                format!("computed {value}; the variable keeps its value")
            });
        }
    }

    /// Logs a warning about node `id` once per topic. Repeats are filtered per instance without
    /// building the message or its key, so a misconfigured node costs nothing per tick.
    fn warn_node(&self, id: NodeId, topic: &'static str, message: impl FnOnce() -> String) {
        let behavior = std::ptr::from_ref(self.behavior) as usize;
        if !self
            .scratch
            .warned
            .borrow_mut()
            .insert((behavior, id, topic))
        {
            return;
        }
        let label = &self.behavior.node(id).label;
        let file = self.behavior.file_of(id);
        warn_once(&format!("behavior-{topic}:{file}:{}", label.id), || {
            format!("behavior: {file}: {label}: {}", message())
        });
    }

    /// The variable bound to output `output`, if any.
    fn output_slot(&self, id: NodeId, output: usize) -> Option<ValueSlot> {
        self.behavior
            .node(id)
            .outputs
            .iter()
            .find(|binding| binding.output == output)
            .map(|binding| binding.target)
    }

    fn mask(
        &self,
        static_mask: Option<MaskId>,
        binding: Option<ValueSlot>,
    ) -> Option<&'a BoneWeights> {
        let bound = binding.and_then(|slot| match self.vars.get(slot) {
            Value::Pointer(Some(PointerTarget::BoneWeights(mask))) => Some(mask),
            _ => None,
        });
        let behavior = self.behavior;
        bound
            .or(static_mask)
            .map(|mask| &behavior.masks[mask.0 as usize])
    }

    fn warn_unsupported(&self, id: NodeId) {
        self.warn_node(id, "unsupported", || {
            "not supported; it yields no pose or effect".to_owned()
        });
    }

    pub fn view(&self) -> View<'_> {
        View {
            behavior: self.behavior,
            states: self.states,
        }
    }

    fn apply_inputs(&mut self, id: NodeId) {
        if self.states[id.index()].inputs_frozen {
            return;
        }
        let behavior = self.behavior;
        for binding in &behavior.node(id).inputs {
            if let Some(value) = binding.value_in(self.vars) {
                self.states[id.index()].params[binding.param] = value;
            }
        }
    }
}

/// Marks `id` reached and activates it if needed (see [`ensure_active`]), then advances it by `dt`
/// unless this pass advanced it already: a node that several active parents reach advances once,
/// as the run cycle under vanilla's running jump keeps its ground rate in the air.
pub(super) fn visit(ctx: &mut Ctx<'_>, id: NodeId, dt: f32) {
    let pass = ctx.pass;
    let state = &ctx.states[id.index()];
    let advanced = state.active && state.last_advanced_pass == pass;
    ensure_active(ctx, id);
    if !advanced {
        ctx.state(id).last_advanced_pass = pass;
        advance(ctx, id, dt);
    }
}

/// Marks `id` reached; applies its bindings in the time-advancing pass, and activates it with
/// fresh bindings if it was inactive.
fn ensure_active(ctx: &mut Ctx<'_>, id: NodeId) {
    let pass = ctx.pass;
    ctx.state(id).last_pass = pass;
    let activating = !ctx.state(id).active;
    if ctx.copy_inputs || activating {
        ctx.apply_inputs(id);
    }
    if activating {
        ctx.state(id).active = true;
        activate(ctx, id);
    }
}

fn activate(ctx: &mut Ctx<'_>, id: NodeId) {
    let behavior = ctx.behavior;
    match &behavior.node(id).kind {
        NodeKind::Clip(_) | NodeKind::Sequence(_) => {
            let state = ctx.state(id);
            if let NodeData::Clip(clip) = &mut state.data {
                clip.activate(&state.params);
            }
        }
        NodeKind::StateMachine(machine) => state_machine::activate_machine(ctx, id, machine),
        NodeKind::Selector(selector) => state_machine::activate_selector(ctx, id, selector),
        NodeKind::Blender(_) => blender::activate(ctx, id),
        NodeKind::Unsupported => ctx.warn_unsupported(id),
        NodeKind::PoseRefinement => {
            let label = &behavior.node(id).label;
            let file = behavior.file_of(id);
            debug_once(
                &format!("behavior-pose-refinement:{file}:{}", label.id),
                || format!("behavior: {file}: {label} runs as a no-op"),
            );
        }
        kind if kind.role() == Role::Modifier => modifiers::activate(ctx, id, kind),
        _ => {}
    }
}

pub(super) fn deactivate(ctx: &mut Ctx<'_>, id: NodeId) {
    if !ctx.state(id).active {
        return;
    }
    ctx.state(id).active = false;
    let behavior = ctx.behavior;
    match &behavior.node(id).kind {
        NodeKind::GraphSwap => swap::deactivate_swapped(ctx, id),
        NodeKind::StateMachine(_) => state_machine::end_earlier_instances(ctx, id),
        NodeKind::CyclicBlendTransition { blender, .. } => {
            layered::deactivate_cyclic(ctx, id, *blender);
        }
        NodeKind::PoseRefinement => {}
        kind if kind.role() == Role::Modifier => modifiers::deactivate(ctx, id, kind),
        _ => {}
    }
}

/// Deactivates `id` and everything below it, so the next visit starts it afresh.
fn reset_subtree(ctx: &mut Ctx<'_>, id: NodeId) {
    for node in subtree(ctx.behavior, id) {
        deactivate(ctx, node);
    }
}

/// `id` and every node below it that a visit of it can reach, each once, parents first.
fn subtree(behavior: &CompiledBehavior, id: NodeId) -> Vec<NodeId> {
    let mut seen = vec![false; behavior.nodes.len()];
    let mut nodes = Vec::new();
    let mut pending = vec![id];
    while let Some(node) = pending.pop() {
        if std::mem::replace(&mut seen[node.index()], true) {
            continue;
        }
        nodes.push(node);
        let children = behavior
            .node(node)
            .kind
            .references()
            .into_iter()
            .filter_map(|(_, child, role)| {
                matches!(
                    role,
                    Role::Generator | Role::Modifier | Role::State | Role::BlenderChild
                )
                .then_some(child)
            });
        let first = pending.len();
        pending.extend(children);
        pending[first..].reverse();
    }
    nodes
}

/// Deactivates every active node the current pass did not reach.
pub(super) fn deactivate_unreached(ctx: &mut Ctx<'_>) {
    for index in 0..ctx.states.len() {
        let state = &ctx.states[index];
        if state.active && state.last_pass != ctx.pass {
            deactivate(ctx, NodeId(index as u32));
        }
    }
}

/// What a clip raised a graph event from.
#[derive(Clone, Copy)]
enum EventSource {
    /// A trigger of the clip generator.
    Trigger,
    /// A text key of a sequence generator's clip that names a graph event.
    Annotation,
}

impl EventSource {
    fn label(self) -> &'static str {
        match self {
            Self::Trigger => "trigger",
            Self::Annotation => "annotation",
        }
    }
}

/// Logs a graph event a clip raised, with the clip time it sits at. The behavior cannot name the
/// object or actor it runs for, so the line names the graph file whose clip raised it.
fn log_raised(behavior: &CompiledBehavior, event: EventId, clip_time: f32, source: EventSource) {
    tracing::debug!(
        "anim: behavior {}: raised '{}' at clip time {clip_time:.3} s ({})",
        behavior.graph_files[0],
        behavior.names.event_name(event),
        source.label()
    );
}

fn advance(ctx: &mut Ctx<'_>, id: NodeId, dt: f32) {
    let behavior = ctx.behavior;
    match &behavior.node(id).kind {
        kind @ (NodeKind::Clip(_) | NodeKind::Sequence(_)) => {
            let state = &mut ctx.states[id.index()];
            let NodeData::Clip(clip) = &mut state.data else {
                return;
            };
            let Some(playback) = clip.playback(kind) else {
                return;
            };
            let moves_a_body_here = ctx.place == GraphPlace::Current;
            let scratch = &mut *ctx.scratch;
            scratch.crossed_markers.clear();
            let time_before = clip.time;
            clip.advance(playback, &state.params, dt, &mut |crossed| match crossed {
                Crossed::Trigger { event, time } => {
                    log_raised(behavior, event, time, EventSource::Trigger);
                    scratch.raised.push(event);
                    scratch.all_raised.push(event);
                }
                Crossed::Marker(marker) => scratch.crossed_markers.push(marker),
            });
            if let Some(bound) = &clip.bound {
                for &marker in &scratch.crossed_markers {
                    let event = clip.marker_event(marker);
                    if let Some(event) = event {
                        let time = bound.clip.markers()[marker].time;
                        log_raised(behavior, event, time, EventSource::Annotation);
                        scratch.raised.push(event);
                        scratch.all_raised.push(event);
                    }
                    scratch.annotations.push(Annotation {
                        text: bound.clip.markers()[marker].text.clone(),
                        clip: bound.clip.name().to_owned(),
                        event,
                    });
                }
                let moves_a_body = moves_a_body_here
                    && dt > 0.0
                    && playback.mode == PlaybackMode::SinglePlay
                    && bound.clip.root_motion().is_some();
                if moves_a_body {
                    scratch.root_motion.push(RootMotionStep {
                        clip: Arc::clone(&bound.clip),
                        from: time_before,
                        to: clip.time,
                    });
                }
            }
        }
        NodeKind::StateMachine(machine) => state_machine::advance_machine(ctx, id, machine, dt),
        NodeKind::Selector(selector) => state_machine::advance_selector(ctx, id, selector, dt),
        NodeKind::Blender(node) => blender::advance(ctx, id, node, dt),
        NodeKind::BoneSwitch { default, children } => {
            if let Some(default) = *default {
                visit(ctx, default, dt);
            }
            for &child in children {
                visit(ctx, child, 0.0);
                if let NodeKind::BoneSwitchChild(data) = ctx.kind(child)
                    && let Some(generator) = data.generator
                {
                    visit(ctx, generator, dt);
                }
            }
        }
        NodeKind::ModifierGenerator {
            modifier,
            generator,
        } => {
            if let Some(generator) = *generator {
                visit(ctx, generator, dt);
            }
            if let Some(modifier) = *modifier {
                visit(ctx, modifier, dt);
            }
        }
        NodeKind::Wrapper {
            generator: Some(generator),
            ..
        } => visit(ctx, *generator, dt),
        NodeKind::GraphSwap => swap::advance_swapped(ctx, id, dt),
        NodeKind::OffsetAnimation {
            default,
            offset_clip,
        } => layered::advance_offset(ctx, id, *default, *offset_clip, dt),
        NodeKind::CyclicBlendTransition { blender, .. } => {
            layered::advance_cyclic(ctx, id, *blender, dt);
        }
        NodeKind::PoseRefinement => {}
        kind if kind.role() == Role::Modifier => modifiers::advance(ctx, id, kind, dt),
        _ => {}
    }
}

/// Delivers `event` to `id` and its active descendants.
pub(super) fn handle_event(ctx: &mut Ctx<'_>, id: NodeId, event: EventId) {
    let delivery = ctx.delivery;
    let state = &mut ctx.states[id.index()];
    if !state.active || std::mem::replace(&mut state.last_delivery, delivery) == delivery {
        return;
    }
    let behavior = ctx.behavior;
    match &behavior.node(id).kind {
        NodeKind::StateMachine(machine) => {
            state_machine::machine_event(ctx, id, machine, event);
        }
        NodeKind::Selector(selector) => state_machine::selector_event(ctx, id, selector, event),
        NodeKind::Blender(node) => blender::deliver_event(ctx, node, event),
        NodeKind::BoneSwitch { default, children } => {
            if let Some(default) = *default {
                handle_event(ctx, default, event);
            }
            for &child in children {
                if let NodeKind::BoneSwitchChild(data) = ctx.kind(child)
                    && let Some(generator) = data.generator
                {
                    handle_event(ctx, generator, event);
                }
            }
        }
        NodeKind::ModifierGenerator {
            modifier,
            generator,
        } => {
            for child in generator.iter().chain(modifier.iter()) {
                handle_event(ctx, *child, event);
            }
        }
        NodeKind::Wrapper {
            generator: Some(generator),
            ..
        }
        | NodeKind::OffsetAnimation {
            default: Some(generator),
            ..
        } => handle_event(ctx, *generator, event),
        NodeKind::GraphSwap => swap::deliver_event(ctx, id, event),
        NodeKind::CyclicBlendTransition {
            blender,
            freeze,
            cross_blend,
            ..
        } => layered::cyclic_event(ctx, id, *blender, *freeze, *cross_blend, event),
        NodeKind::PoseRefinement => {}
        kind if kind.role() == Role::Modifier => modifiers::handle_event(ctx, id, kind, event),
        _ => {}
    }
}

/// Moves a synchronizable generator to `phase` (0..1) of its cycle.
fn set_phase(ctx: &mut Ctx<'_>, id: NodeId, phase: f32) {
    let behavior = ctx.behavior;
    match &behavior.node(id).kind {
        NodeKind::Clip(_) | NodeKind::Sequence(_) => {
            let state = &mut ctx.states[id.index()];
            if let NodeData::Clip(clip) = &mut state.data {
                clip.set_phase(&state.params, phase);
            }
        }
        NodeKind::StateMachine(machine) => {
            let current = match &ctx.states[id.index()].data {
                NodeData::StateMachine(data) => data.fades.current(),
                _ => None,
            };
            if let Some(generator) = current
                .and_then(|state| state_machine::state_generator(ctx.behavior, machine, state))
            {
                set_phase(ctx, generator, phase);
            }
        }
        NodeKind::Blender(node) => blender::set_phase(ctx, id, node, phase),
        NodeKind::ModifierGenerator {
            generator: Some(generator),
            ..
        }
        | NodeKind::Wrapper {
            generator: Some(generator),
            ..
        }
        | NodeKind::OffsetAnimation {
            default: Some(generator),
            ..
        }
        | NodeKind::CyclicBlendTransition {
            blender: Some(generator),
            ..
        } => set_phase(ctx, *generator, phase),
        NodeKind::GraphSwap => {
            swap::with_swapped(ctx, id, |sub, root| set_phase(sub, root, phase));
        }
        _ => {}
    }
}

/// Writes the pose of generator `id` into `out` (reset to [`Ctx::base`], covering nothing).
pub(super) fn generate(ctx: &mut Ctx<'_>, id: NodeId, out: &mut PoseBuf) {
    let behavior = ctx.behavior;
    let rest = &behavior.rest_pose;
    let base = ctx.base();
    match &behavior.node(id).kind {
        NodeKind::Clip(_) | NodeKind::Sequence(_) => generate_clip(ctx, id, out),
        NodeKind::StateMachine(machine) => state_machine::generate_machine(ctx, id, machine, out),
        NodeKind::Selector(selector) => state_machine::generate_selector(ctx, id, selector, out),
        NodeKind::Blender(node) => blender::generate_blend(ctx, id, node, out),
        NodeKind::BoneSwitch { default, children } => {
            if let Some(default) = *default {
                generate_absolute(ctx, default, out);
            }
            for &child in children {
                let NodeKind::BoneSwitchChild(data) = ctx.kind(child) else {
                    continue;
                };
                let Some(generator) = data.generator else {
                    continue;
                };
                let mut child_pose = ctx.scratch.pool.take(base);
                generate_absolute(ctx, generator, &mut child_pose);
                if let Some(mask) = ctx.mask(data.mask, data.mask_binding) {
                    report_pose_error(ctx, id, out.overlay(&child_pose, mask));
                }
                ctx.scratch.pool.give(child_pose);
            }
        }
        NodeKind::ModifierGenerator {
            generator: Some(generator),
            ..
        }
        | NodeKind::Wrapper {
            generator: Some(generator),
            ..
        } => generate(ctx, *generator, out),
        NodeKind::ReferencePose => out.reference(rest),
        NodeKind::GraphSwap => swap::generate_swapped(ctx, id, out),
        NodeKind::OffsetAnimation {
            default,
            offset_clip,
        } => layered::generate_offset(ctx, id, *default, *offset_clip, out),
        NodeKind::CyclicBlendTransition { blender, curve, .. } => {
            layered::generate_cyclic(ctx, id, *blender, *curve, out);
        }
        _ => {}
    }
}

/// Like [`generate`], with a delta output applied to the reference pose: for consumers that
/// need a full pose.
fn generate_absolute(ctx: &mut Ctx<'_>, id: NodeId, out: &mut PoseBuf) {
    generate(ctx, id, out);
    let result = out.resolve_additive(&ctx.behavior.rest_pose);
    report_pose_error(ctx, id, result);
}

fn generate_clip(ctx: &mut Ctx<'_>, id: NodeId, out: &mut PoseBuf) {
    let base = ctx.base();
    let NodeData::Clip(clip) = &mut ctx.states[id.index()].data else {
        return;
    };
    let (Some(bound), Some(cursors)) = (&clip.bound, &mut clip.cursors) else {
        return;
    };
    if let Some(mode) = bound.additive {
        out.identity_delta(mode);
    }
    let animated = &mut ctx.scratch.animated;
    animated.resize(out.local.len(), false);
    let sampled = crate::anim::sampler::sample_reporting_animated(
        &bound.clip,
        &bound.binding,
        cursors,
        clip.time,
        &mut out.local,
        animated,
    );
    match sampled {
        Ok(()) => {
            for (coverage, &animated) in out.coverage.iter_mut().zip(animated.iter()) {
                *coverage = if animated { 1.0 } else { 0.0 };
            }
        }
        Err(error) => {
            out.reset(base);
            ctx.warn_node(id, "sample", || format!("cannot sample its clip: {error}"));
        }
    }
}

fn report_pose_error(
    ctx: &Ctx<'_>,
    id: NodeId,
    result: Result<(), crate::anim::pose_ops::PoseOpError>,
) {
    if let Err(error) = result {
        ctx.warn_node(id, "blend", || format!("cannot blend: {error}"));
    }
}
