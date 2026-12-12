//! Per-node runtime: activation tracking, event delivery, time advance and the bottom-up pose
//! build. Every pass marks the nodes it reaches; active nodes a pass did not reach are deactivated.

mod blender;
mod clip;
mod fade;
mod layered;
mod modifiers;
mod pose_buf;
mod query;
mod state_machine;
mod swap;

use super::graph::{CompiledBehavior, NodeId, NodeKind, Role};
use super::names::{EventId, MaskId, PointerTarget, Value, ValueSlot, VariableStore};
use crate::anim::pose_ops::BoneWeights;
use crate::utils::{debug_once, warn_once};
pub(super) use clip::ClipState;
pub(super) use pose_buf::{PoseBuf, PosePool};
pub(super) use query::{View, active_state_path};
pub(super) use swap::{SubGraph, SwapState};

/// A clip marker crossed this tick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Annotation {
    pub text: String,
    /// Name of the clip the marker belongs to.
    pub clip: String,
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
    /// Bindings stop updating `params` while set (a frozen cyclic blend).
    inputs_frozen: bool,
    /// Current values of the bindable members.
    pub params: Vec<f32>,
    pub data: NodeData,
}

impl NodeState {
    pub fn new(kind: &NodeKind, params: &[f32]) -> Self {
        let data = match kind {
            NodeKind::Clip(_) => NodeData::Clip(ClipState::default()),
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
            inputs_frozen: false,
            params: params.to_vec(),
            data,
        }
    }
}

/// Buffers one tick fills.
#[derive(Debug, Default)]
pub(super) struct TickScratch {
    /// Raised and not yet delivered.
    pub raised: Vec<EventId>,
    /// Everything raised this tick, in order.
    pub all_raised: Vec<EventId>,
    /// Everything delivered this tick; expressions can test for an event.
    pub delivered: Vec<EventId>,
    pub annotations: Vec<Annotation>,
    pub pool: PosePool,
}

/// How much tick output existed at some point, so output produced after it can be discarded.
#[derive(Clone, Copy, Debug)]
struct OutputMark {
    raised: usize,
    all_raised: usize,
    annotations: usize,
}

pub(super) struct Ctx<'a> {
    pub behavior: &'a CompiledBehavior,
    pub states: &'a mut [NodeState],
    pub vars: &'a mut VariableStore,
    pub scratch: &'a mut TickScratch,
    pub pass: u32,
}

impl<'a> Ctx<'a> {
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
        }
    }

    fn discard_output_since(&mut self, mark: OutputMark) {
        self.scratch.raised.truncate(mark.raised);
        self.scratch.all_raised.truncate(mark.all_raised);
        self.scratch.annotations.truncate(mark.annotations);
    }

    fn event_delivered(&self, event: EventId) -> bool {
        self.scratch.delivered.contains(&event)
    }

    /// Writes output `output` of node `id` to every variable bound to it.
    fn write_output(&mut self, id: NodeId, output: usize, value: f32) {
        let behavior = self.behavior;
        for binding in &behavior.node(id).outputs {
            if binding.output == output {
                self.vars.set_scalar(binding.target, value);
            }
        }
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
        let label = &self.behavior.node(id).label;
        let file = self.behavior.file_of(id);
        warn_once(&format!("behavior-unsupported:{file}:{}", label.id), || {
            format!("behavior: {file}: {label} is not supported and yields no pose or effect")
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
            if let Some(value) = self.vars.get(binding.source).as_scalar() {
                self.states[id.index()].params[binding.param] = value;
            }
        }
    }
}

/// Marks `id` reached, applies its bindings, activates it if needed, then advances it by `dt`.
pub(super) fn visit(ctx: &mut Ctx<'_>, id: NodeId, dt: f32) {
    ensure_active(ctx, id);
    advance(ctx, id, dt);
}

/// Marks `id` reached and applies its bindings; activates it if it was inactive.
fn ensure_active(ctx: &mut Ctx<'_>, id: NodeId) {
    let pass = ctx.pass;
    ctx.state(id).last_pass = pass;
    ctx.apply_inputs(id);
    if !ctx.state(id).active {
        ctx.state(id).active = true;
        activate(ctx, id);
    }
}

fn activate(ctx: &mut Ctx<'_>, id: NodeId) {
    let behavior = ctx.behavior;
    match &behavior.node(id).kind {
        NodeKind::Clip(_) => {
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
    deactivate(ctx, id);
    let behavior = ctx.behavior;
    for (_, child, role) in behavior.node(id).kind.references() {
        if matches!(
            role,
            Role::Generator | Role::Modifier | Role::State | Role::BlenderChild
        ) {
            reset_subtree(ctx, child);
        }
    }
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

fn advance(ctx: &mut Ctx<'_>, id: NodeId, dt: f32) {
    let behavior = ctx.behavior;
    match &behavior.node(id).kind {
        NodeKind::Clip(node) => {
            let state = &mut ctx.states[id.index()];
            let NodeData::Clip(clip) = &mut state.data else {
                return;
            };
            let fired = clip.advance(node, &state.params, dt);
            if let Some(bound) = &clip.bound {
                for marker in fired.markers {
                    ctx.scratch.annotations.push(Annotation {
                        text: bound.clip.markers()[marker].text.clone(),
                        clip: bound.clip.name().to_owned(),
                    });
                }
            }
            ctx.raise_all(&fired.events);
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
    if !ctx.states[id.index()].active {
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
            let generators: Vec<NodeId> = default
                .iter()
                .copied()
                .chain(children.iter().filter_map(|&child| match ctx.kind(child) {
                    NodeKind::BoneSwitchChild(data) => data.generator,
                    _ => None,
                }))
                .collect();
            for generator in generators {
                handle_event(ctx, generator, event);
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
        }
        | NodeKind::OffsetAnimation {
            default: Some(generator),
            ..
        } => handle_event(ctx, *generator, event),
        NodeKind::GraphSwap => {
            swap::with_swapped(ctx, id, |sub, root| handle_event(sub, root, event));
        }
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
        NodeKind::Clip(_) => {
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

/// Writes the pose of generator `id` into `out` (reset to the reference pose, covering nothing).
pub(super) fn generate(ctx: &mut Ctx<'_>, id: NodeId, out: &mut PoseBuf) {
    let behavior = ctx.behavior;
    let rest = &behavior.rest_pose;
    match &behavior.node(id).kind {
        NodeKind::Clip(_) => generate_clip(ctx, id, out),
        NodeKind::StateMachine(machine) => state_machine::generate_machine(ctx, id, machine, out),
        NodeKind::Selector(selector) => state_machine::generate_selector(ctx, id, selector, out),
        NodeKind::Blender(node) => blender::generate_blend(ctx, id, node, out),
        NodeKind::BoneSwitch { default, children } => {
            if let Some(default) = *default {
                generate(ctx, default, out);
            }
            for &child in children {
                let NodeKind::BoneSwitchChild(data) = ctx.kind(child) else {
                    continue;
                };
                let Some(generator) = data.generator else {
                    continue;
                };
                let mut child_pose = ctx.scratch.pool.take(rest);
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
        } => generate(ctx, *generator, out),
        NodeKind::ReferencePose => out.reference(rest),
        NodeKind::GraphSwap => {
            swap::with_swapped(ctx, id, |sub, root| generate(sub, root, out));
        }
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
    let behavior = ctx.behavior;
    let NodeData::Clip(clip) = &mut ctx.states[id.index()].data else {
        return;
    };
    let (Some(bound), Some(cursors)) = (&clip.bound, &mut clip.cursors) else {
        return;
    };
    if bound.additive {
        out.identity_delta();
    }
    let mut animated = vec![false; out.local.len()];
    let sampled = crate::anim::sampler::sample_reporting_animated(
        &bound.clip,
        &bound.binding,
        cursors,
        clip.time,
        &mut out.local,
        &mut animated,
    );
    match sampled {
        Ok(()) => {
            for (coverage, animated) in out.coverage.iter_mut().zip(animated) {
                *coverage = if animated { 1.0 } else { 0.0 };
            }
        }
        Err(error) => {
            out.reset(&behavior.rest_pose);
            let label = &behavior.node(id).label;
            let file = behavior.file_of(id);
            warn_once(&format!("behavior-sample:{file}:{}", label.id), || {
                format!("behavior: {file}: {label} cannot sample its clip: {error}")
            });
        }
    }
}

fn report_pose_error(
    ctx: &Ctx<'_>,
    id: NodeId,
    result: Result<(), crate::anim::pose_ops::PoseOpError>,
) {
    if let Err(error) = result {
        let label = &ctx.behavior.node(id).label;
        let file = ctx.behavior.file_of(id);
        warn_once(&format!("behavior-blend:{file}:{}", label.id), || {
            format!("behavior: {file}: {label} cannot blend: {error}")
        });
    }
}
