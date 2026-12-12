//! State machines (event and condition transitions, wildcards, cross-fades) and manual selectors,
//! which share the fade stack.

use super::fade::{FadeSpec, FadeStack};
use super::{Ctx, NodeData, PoseBuf, generate, handle_event, reset_subtree, visit};
use crate::anim::behavior::format::{EffectSelfTransitionMode, PlaybackMode};
use crate::anim::behavior::graph::{
    NodeId, NodeKind, SelectorNode, StateMachineNode, StateNode, Transition, effect_params,
    selector_params, state_machine_params,
};
use crate::anim::behavior::names::EventId;
use crate::utils::warn_once;

/// A selector cross-fades from the previous child to the newly selected one.
const SELECTOR_MAX_FADES: usize = 2;

#[derive(Clone, Debug, Default)]
pub(in crate::anim::behavior) struct MachineState {
    /// Targets are indices into the machine's states.
    pub fades: FadeStack,
}

#[derive(Clone, Debug, Default)]
pub(in crate::anim::behavior) struct SelectorState {
    /// Targets are indices into the selector's generators.
    pub fades: FadeStack,
}

fn fades<'s>(ctx: &'s mut Ctx<'_>, id: NodeId) -> &'s mut FadeStack {
    match &mut ctx.states[id.index()].data {
        NodeData::StateMachine(state) => &mut state.fades,
        NodeData::Selector(state) => &mut state.fades,
        other => unreachable!("node {id:?} has no fade stack: {other:?}"),
    }
}

fn state_info<'a>(
    ctx: &Ctx<'a>,
    machine: &StateMachineNode,
    index: usize,
) -> Option<&'a StateNode> {
    match ctx.kind(*machine.states.get(index)?) {
        NodeKind::State(state) => Some(state),
        _ => None,
    }
}

pub(super) fn state_generator(
    ctx: &Ctx<'_>,
    machine: &StateMachineNode,
    index: usize,
) -> Option<NodeId> {
    state_info(ctx, machine, index)?.generator
}

fn index_of_state(ctx: &Ctx<'_>, machine: &StateMachineNode, state_id: i32) -> Option<usize> {
    (0..machine.states.len()).find(|&index| {
        state_info(ctx, machine, index).is_some_and(|state| state.state_id == state_id)
    })
}

fn warn(ctx: &Ctx<'_>, id: NodeId, topic: &str, message: impl FnOnce() -> String) {
    let label = &ctx.behavior.node(id).label;
    let file = ctx.behavior.file_of(id);
    warn_once(&format!("behavior-{topic}:{file}:{}", label.id), || {
        format!("behavior: {file}: {label}: {}", message())
    });
}

pub(super) fn activate_machine(ctx: &mut Ctx<'_>, id: NodeId, machine: &StateMachineNode) {
    let start_id = ctx.param(id, state_machine_params::START_STATE_ID) as i32;
    let start = index_of_state(ctx, machine, start_id).or_else(|| {
        warn(ctx, id, "start-state", || {
            format!("start state id {start_id} does not exist; starting with the first state")
        });
        (!machine.states.is_empty()).then_some(0)
    });
    match start {
        Some(start) => {
            fades(ctx, id).reset(start);
            if let Some(state) = state_info(ctx, machine, start) {
                ctx.raise_all(&state.enter_events);
            }
        }
        None => fades(ctx, id).clear(),
    }
}

fn condition_passes(ctx: &Ctx<'_>, transition: &Transition) -> bool {
    if transition.ignore_condition {
        return true;
    }
    let Some(condition) = transition.condition else {
        return true;
    };
    if let NodeKind::Condition(expr) = ctx.kind(condition) {
        expr.is_true(ctx.vars, &|event| ctx.event_delivered(event))
    } else {
        ctx.warn_unsupported(condition);
        false
    }
}

/// The first transition out of `current` that `event` (or, for `None`, its condition alone)
/// triggers: the state's own transitions first, then the wildcards.
fn find_transition<'a>(
    ctx: &Ctx<'a>,
    machine: &'a StateMachineNode,
    current: usize,
    event: Option<EventId>,
) -> Option<(usize, &'a Transition)> {
    let own =
        state_info(ctx, machine, current).map_or(&[][..], |state| state.transitions.as_slice());
    let candidates = own.iter().map(|transition| (transition, false)).chain(
        machine
            .wildcards
            .iter()
            .map(|transition| (transition, true)),
    );
    for (transition, wildcard) in candidates {
        let triggered = match event {
            Some(event) => transition.event == Some(event),
            None => {
                transition.event.is_none()
                    && transition.condition.is_some()
                    && !transition.ignore_condition
            }
        };
        if !triggered {
            continue;
        }
        let Some(to) = index_of_state(ctx, machine, transition.to_state_id) else {
            continue;
        };
        if !state_info(ctx, machine, to).is_some_and(|state| state.enabled) {
            continue;
        }
        if wildcard && to == current && !transition.allow_self_from_wildcard {
            continue;
        }
        if condition_passes(ctx, transition) {
            return Some((to, transition));
        }
    }
    None
}

/// The fade an effect describes, and how it treats a transition to the same state.
fn effect_spec(
    ctx: &mut Ctx<'_>,
    effect: Option<NodeId>,
) -> (Option<FadeSpec>, EffectSelfTransitionMode) {
    let Some(effect) = effect else {
        return (None, EffectSelfTransitionMode::Reset);
    };
    if let NodeKind::BlendingEffect(node) = ctx.kind(effect) {
        ctx.apply_inputs(effect);
        let spec = FadeSpec {
            duration: ctx.param(effect, effect_params::DURATION),
            curve: node.curve,
            event_mode: node.event_mode,
        };
        (Some(spec), node.self_transition)
    } else {
        ctx.warn_unsupported(effect);
        (None, EffectSelfTransitionMode::Reset)
    }
}

/// Whether a generator loops: a cyclic self transition continues instead of restarting.
fn is_cyclic(ctx: &Ctx<'_>, id: NodeId) -> bool {
    match ctx.kind(id) {
        NodeKind::Clip(clip) => matches!(clip.mode, PlaybackMode::Looping | PlaybackMode::PingPong),
        NodeKind::StateMachine(machine) => match &ctx.states[id.index()].data {
            NodeData::StateMachine(state) => state
                .fades
                .current()
                .and_then(|current| state_generator(ctx, machine, current))
                .is_some_and(|generator| is_cyclic(ctx, generator)),
            _ => false,
        },
        NodeKind::Blender(blender) => blender.children.iter().any(|&child| match ctx.kind(child) {
            NodeKind::BlenderChild(child) => child.generator.is_some_and(|g| is_cyclic(ctx, g)),
            _ => false,
        }),
        NodeKind::ModifierGenerator { generator, .. } | NodeKind::Wrapper { generator } => {
            generator.is_some_and(|generator| is_cyclic(ctx, generator))
        }
        _ => false,
    }
}

fn start_transition(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    machine: &StateMachineNode,
    from: usize,
    to: usize,
    effect: Option<NodeId>,
) {
    let (spec, self_mode) = effect_spec(ctx, effect);
    let to_generator = state_generator(ctx, machine, to);
    if from == to {
        let continues = match self_mode {
            EffectSelfTransitionMode::Continue => true,
            EffectSelfTransitionMode::ContinueIfCyclicBlendIfAcyclic => {
                to_generator.is_some_and(|generator| is_cyclic(ctx, generator))
            }
            // A blend with itself needs a second instance of the generator; it restarts instead.
            EffectSelfTransitionMode::Reset | EffectSelfTransitionMode::Blend => false,
        };
        if continues {
            return;
        }
    }
    if let Some(state) = state_info(ctx, machine, from) {
        ctx.raise_all(&state.exit_events);
    }
    if let Some(state) = state_info(ctx, machine, to) {
        ctx.raise_all(&state.enter_events);
    }
    if let Some(event) = machine.change_event {
        ctx.raise(event);
    }
    if from == to {
        if let Some(generator) = to_generator {
            reset_subtree(ctx, generator);
        }
        fades(ctx, id).reset(to);
    } else {
        fades(ctx, id).push(to, spec, machine.max_fades);
    }
}

pub(super) fn advance_machine(ctx: &mut Ctx<'_>, id: NodeId, machine: &StateMachineNode, dt: f32) {
    if let Some(current) = fades(ctx, id).current()
        && let Some((to, transition)) = find_transition(ctx, machine, current, None)
    {
        start_transition(ctx, id, machine, current, to, transition.effect);
    }
    fades(ctx, id).advance(dt);
    for (target, keep_output) in fades(ctx, id).targets_with_output() {
        let mark = ctx.output_mark();
        visit(ctx, machine.states[target], 0.0);
        if let Some(generator) = state_generator(ctx, machine, target) {
            visit(ctx, generator, dt);
        }
        if !keep_output {
            ctx.discard_output_since(mark);
        }
    }
}

pub(super) fn machine_event(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    machine: &StateMachineNode,
    event: EventId,
) {
    let receivers: Vec<usize> = fades(ctx, id).targets().collect();
    if let Some(current) = fades(ctx, id).current()
        && let Some((to, transition)) = find_transition(ctx, machine, current, Some(event))
    {
        start_transition(ctx, id, machine, current, to, transition.effect);
    }
    for receiver in receivers {
        if let Some(generator) = state_generator(ctx, machine, receiver) {
            handle_event(ctx, generator, event);
        }
    }
}

/// Blends the generators of the fade stack's layers into `out`.
fn generate_layers(ctx: &mut Ctx<'_>, layers: Vec<(Option<NodeId>, f32)>, out: &mut PoseBuf) {
    if let [(Some(generator), _)] = layers.as_slice() {
        generate(ctx, *generator, out);
        return;
    }
    let behavior = ctx.behavior;
    let rest = &behavior.rest_pose;
    for (generator, weight) in layers {
        let Some(generator) = generator.filter(|_| weight > 0.0) else {
            continue;
        };
        let mut layer = ctx.scratch.pool.take(rest);
        generate(ctx, generator, &mut layer);
        if let Err(error) = out.accumulate(&layer, weight, None) {
            warn_once("behavior-fade-blend", || {
                format!("behavior: cross-fade failed: {error}")
            });
        }
        ctx.scratch.pool.give(layer);
    }
}

pub(super) fn generate_machine(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    machine: &StateMachineNode,
    out: &mut PoseBuf,
) {
    let layers = fades(ctx, id)
        .weights()
        .into_iter()
        .map(|(state, weight)| (state_generator(ctx, machine, state), weight))
        .collect();
    generate_layers(ctx, layers, out);
}

fn selected_index(ctx: &Ctx<'_>, id: NodeId, selector: &SelectorNode) -> Option<usize> {
    let index = ctx.param(id, selector_params::SELECTED) as i32;
    let valid = usize::try_from(index)
        .ok()
        .filter(|&index| index < selector.generators.len());
    if valid.is_none() {
        warn(ctx, id, "selector-index", || {
            format!(
                "selected index {index} is outside its {} generators; it yields no pose",
                selector.generators.len()
            )
        });
    }
    valid
}

pub(super) fn activate_selector(ctx: &mut Ctx<'_>, id: NodeId, selector: &SelectorNode) {
    match selected_index(ctx, id, selector) {
        Some(index) => fades(ctx, id).reset(index),
        None => fades(ctx, id).clear(),
    }
}

pub(super) fn advance_selector(ctx: &mut Ctx<'_>, id: NodeId, selector: &SelectorNode, dt: f32) {
    if selector.can_change_after_activate
        && let Some(index) = selected_index(ctx, id, selector)
        && fades(ctx, id).current() != Some(index)
    {
        let (spec, _) = effect_spec(ctx, selector.effect);
        fades(ctx, id).push(index, spec, SELECTOR_MAX_FADES);
    }
    fades(ctx, id).advance(dt);
    for (target, keep_output) in fades(ctx, id).targets_with_output() {
        let mark = ctx.output_mark();
        visit(ctx, selector.generators[target], dt);
        if !keep_output {
            ctx.discard_output_since(mark);
        }
    }
}

pub(super) fn selector_event(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    selector: &SelectorNode,
    event: EventId,
) {
    let receivers: Vec<usize> = fades(ctx, id).targets().collect();
    for target in receivers {
        handle_event(ctx, selector.generators[target], event);
    }
}

pub(super) fn generate_selector(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    selector: &SelectorNode,
    out: &mut PoseBuf,
) {
    let layers = fades(ctx, id)
        .weights()
        .into_iter()
        .map(|(index, weight)| (Some(selector.generators[index]), weight))
        .collect();
    generate_layers(ctx, layers, out);
}
