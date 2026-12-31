//! State machines (event and condition transitions, wildcards, cross-fades) and manual selectors,
//! which share the fade stack.

use super::earlier::EarlierInstance;
use super::fade::{FadeSpec, FadeStack};
use super::pose_buf::AnimatingWeights;
use super::query::{is_cyclic, output_additive_mode, output_is_additive};
use super::{Ctx, NodeData, PoseBuf, generate, handle_event, reset_subtree, visit};
use crate::anim::behavior::format::EffectSelfTransitionMode;
use crate::anim::behavior::graph::{
    CompiledBehavior, MachineStart, NodeId, NodeKind, SelectorNode, StartPolicy, StateMachineNode,
    StateNode, Transition, effect_params, selector_params, state_machine_params,
};
use crate::anim::behavior::names::{EventId, VariableStore};

/// A selector cross-fades from the previous child to the newly selected one.
const SELECTOR_MAX_FADES: usize = 2;

/// A fade stack with the buffers its per-tick walks reuse. A state machine's targets are indices
/// into its states, a selector's into its generators. Only a state machine sets instances aside.
#[derive(Clone, Debug, Default)]
pub(in crate::anim::behavior) struct FadeState {
    pub fades: FadeStack<EarlierInstance>,
    layers: Vec<(usize, f32)>,
    targets: Vec<(usize, bool)>,
}

pub(in crate::anim::behavior) type MachineState = FadeState;
pub(in crate::anim::behavior) type SelectorState = FadeState;

fn fade_state<'s>(ctx: &'s mut Ctx<'_>, id: NodeId) -> &'s mut FadeState {
    match &mut ctx.states[id.index()].data {
        NodeData::StateMachine(state) | NodeData::Selector(state) => state,
        other => unreachable!("node {id:?} has no fade stack: {other:?}"),
    }
}

fn fades<'s>(ctx: &'s mut Ctx<'_>, id: NodeId) -> &'s mut FadeStack<EarlierInstance> {
    &mut fade_state(ctx, id).fades
}

/// Ends the earlier instances whose layers the node's fade stack dropped.
fn end_retired(ctx: &mut Ctx<'_>, id: NodeId) {
    for instance in fades(ctx, id).take_retired() {
        instance.end(ctx);
    }
}

/// Ends every earlier instance of a machine that is left.
pub(super) fn end_earlier_instances(ctx: &mut Ctx<'_>, id: NodeId) {
    fades(ctx, id).release_instances();
    end_retired(ctx, id);
}

/// Runs `f` with the instance fade layer `layer` shows in place: an earlier instance it holds
/// aside, or else the graph's own.
fn in_layer<R>(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    layer: usize,
    f: impl FnOnce(&mut Ctx<'_>) -> R,
) -> R {
    let Some(mut instance) = fades(ctx, id).take_instance(layer) else {
        return f(ctx);
    };
    let result = instance.run(ctx, f);
    fades(ctx, id).put_instance(layer, instance);
    result
}

/// The node's targets with whether their output counts, in a buffer to hand back with
/// [`return_targets`]. Children never reach this node's state, so it is safe to walk them.
fn borrow_targets(ctx: &mut Ctx<'_>, id: NodeId) -> Vec<(usize, bool)> {
    let state = fade_state(ctx, id);
    let mut targets = std::mem::take(&mut state.targets);
    state.fades.targets_with_output_into(&mut targets);
    targets
}

fn return_targets(ctx: &mut Ctx<'_>, id: NodeId, targets: Vec<(usize, bool)>) {
    fade_state(ctx, id).targets = targets;
}

fn borrow_layers(ctx: &mut Ctx<'_>, id: NodeId) -> Vec<(usize, f32)> {
    let state = fade_state(ctx, id);
    let mut layers = std::mem::take(&mut state.layers);
    state.fades.weights_into(&mut layers);
    layers
}

fn return_layers(ctx: &mut Ctx<'_>, id: NodeId, layers: Vec<(usize, f32)>) {
    fade_state(ctx, id).layers = layers;
}

fn state_info<'a>(
    behavior: &'a CompiledBehavior,
    machine: &StateMachineNode,
    index: usize,
) -> Option<&'a StateNode> {
    match &behavior.node(*machine.states.get(index)?).kind {
        NodeKind::State(state) => Some(state),
        _ => None,
    }
}

pub(super) fn state_generator(
    behavior: &CompiledBehavior,
    machine: &StateMachineNode,
    index: usize,
) -> Option<NodeId> {
    state_info(behavior, machine, index)?.generator
}

fn index_of_state(
    behavior: &CompiledBehavior,
    machine: &StateMachineNode,
    state_id: i32,
) -> Option<usize> {
    (0..machine.states.len()).find(|&index| {
        state_info(behavior, machine, index).is_some_and(|state| state.state_id == state_id)
    })
}

/// The state named by `start_id`, or the first state when the machine has no such state.
fn start_state_index(
    behavior: &CompiledBehavior,
    machine: &StateMachineNode,
    start_id: i32,
) -> Option<usize> {
    index_of_state(behavior, machine, start_id)
        .or_else(|| (!machine.states.is_empty()).then_some(0))
}

fn start_by_id(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    machine: &StateMachineNode,
    start_id: i32,
) -> Option<usize> {
    if index_of_state(ctx.behavior, machine, start_id).is_none() {
        ctx.warn_node(id, "start-state", || {
            format!("start state id {start_id} does not exist; starting with the first state")
        });
    }
    start_state_index(ctx.behavior, machine, start_id)
}

/// Where the machine `id` starts before anything has run, from the values the graph starts with:
/// the configured start state id, as a bound variable overrides it, or the sync variable, resolved
/// the way [`start_index`] resolves them. A start the interpreter draws or ignores is reported as
/// such; so is an id that names no state, which the interpreter answers with the first state.
pub(super) fn static_start(
    behavior: &CompiledBehavior,
    id: NodeId,
    machine: &StateMachineNode,
) -> MachineStart {
    if let Some(ignored) = machine.start_ignored {
        return MachineStart::Ignored(ignored);
    }
    if machine.states.is_empty() {
        return MachineStart::NoStates;
    }
    let configured_id = configured_start_id(behavior, id);
    let Some(start_id) = policy_start_id(machine, configured_id, &behavior.initial_values) else {
        return MachineStart::Drawn;
    };
    index_of_state(behavior, machine, start_id)
        .map_or(MachineStart::UnknownId(start_id), MachineStart::At)
}

/// The start state id the machine's policy names, from `configured_id` or from the variable
/// values in `vars`; `None` for a random start, which is drawn.
fn policy_start_id(
    machine: &StateMachineNode,
    configured_id: i32,
    vars: &VariableStore,
) -> Option<i32> {
    match machine.start {
        StartPolicy::StateId => Some(configured_id),
        StartPolicy::Variable(variable) => {
            Some(vars.variable(variable).as_scalar().unwrap_or(0.0) as i32)
        }
        StartPolicy::Random => None,
    }
}

/// `startStateId` as the machine starts with it.
fn configured_start_id(behavior: &CompiledBehavior, id: NodeId) -> i32 {
    behavior.initial_param(id, state_machine_params::START_STATE_ID) as i32
}
/// A start state drawn with each enabled state's probability as its weight, as Havok's random
/// start state mode picks it; a state with probability 0 is never drawn. `None` when no state
/// has a positive weight.
fn draw_weighted_start(ctx: &mut Ctx<'_>, machine: &StateMachineNode) -> Option<usize> {
    let weights: Vec<(usize, f32)> = (0..machine.states.len())
        .filter_map(|index| {
            let state = state_info(ctx.behavior, machine, index)?;
            (state.enabled && state.probability > 0.0).then_some((index, state.probability))
        })
        .collect();
    if weights.is_empty() {
        return None;
    }
    let total: f32 = weights.iter().map(|&(_, weight)| weight).sum();
    let mut remaining = ctx.rng.unit() * total;
    for &(index, weight) in &weights {
        if remaining < weight {
            return Some(index);
        }
        remaining -= weight;
    }
    // Rounding can leave `remaining` at the sum's edge; the last weighted state owns that edge.
    weights.last().map(|&(index, _)| index)
}

fn start_index(ctx: &mut Ctx<'_>, id: NodeId, machine: &StateMachineNode) -> Option<usize> {
    let configured_id = ctx.param(id, state_machine_params::START_STATE_ID) as i32;
    let start_id = if let Some(start_id) = policy_start_id(machine, configured_id, ctx.vars) {
        start_id
    } else {
        if let Some(start) = draw_weighted_start(ctx, machine) {
            return Some(start);
        }
        ctx.warn_node(id, "random-start", || {
            "no enabled state has a positive probability; starting with startStateId".to_owned()
        });
        configured_id
    };
    start_by_id(ctx, id, machine, start_id)
}

pub(super) fn activate_machine(ctx: &mut Ctx<'_>, id: NodeId, machine: &StateMachineNode) {
    match start_index(ctx, id, machine) {
        Some(start) => {
            fades(ctx, id).reset(start);
            if let Some(state) = state_info(ctx.behavior, machine, start) {
                ctx.raise_all(&state.enter_events);
            }
        }
        None => fades(ctx, id).clear(),
    }
    end_retired(ctx, id);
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

/// A transition out of a state that can be taken: its target exists and is enabled, and a wildcard
/// into the state it is in needs to allow that.
pub(super) struct Candidate<'a> {
    pub transition: &'a Transition,
    /// Index of the target state in the machine's states.
    pub to: usize,
}

/// The transitions out of `current` that can be taken, regardless of event and condition: the
/// state's own transitions first, then the machine's wildcards.
pub(super) fn candidates<'a>(
    behavior: &'a CompiledBehavior,
    machine: &'a StateMachineNode,
    current: usize,
) -> impl Iterator<Item = Candidate<'a>> {
    let own = state_info(behavior, machine, current)
        .map_or(&[][..], |state| state.transitions.as_slice());
    own.iter()
        .map(|transition| (transition, false))
        .chain(
            machine
                .wildcards
                .iter()
                .map(|transition| (transition, true)),
        )
        .filter_map(move |(transition, wildcard)| {
            let to = index_of_state(behavior, machine, transition.to_state_id)?;
            let enabled = state_info(behavior, machine, to).is_some_and(|state| state.enabled);
            let self_refused = wildcard && to == current && !transition.allow_self_from_wildcard;
            (enabled && !self_refused).then_some(Candidate { transition, to })
        })
}

/// The first transition out of `current` that `event` (or, for `None`, its condition alone)
/// triggers: the state's own transitions first, then the wildcards.
fn find_transition<'a>(
    ctx: &Ctx<'a>,
    machine: &'a StateMachineNode,
    current: usize,
    event: Option<EventId>,
) -> Option<(usize, &'a Transition)> {
    candidates(ctx.behavior, machine, current).find_map(|candidate| {
        let transition = candidate.transition;
        let triggered = match event {
            Some(event) => transition.event == Some(event),
            None => {
                transition.event.is_none()
                    && transition.condition.is_some()
                    && !transition.ignore_condition
            }
        };
        (triggered && condition_passes(ctx, transition)).then_some((candidate.to, transition))
    })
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

/// The blend of the transition `event` takes nearest `root`: at the first state machine down the
/// running path from `root` (state machines' current states and single-child generators) that
/// has a transition on it from its current state. `None` without such a transition, or when the
/// transition has no blending effect.
pub(super) fn entry_transition_fade(
    ctx: &mut Ctx<'_>,
    root: NodeId,
    event: EventId,
) -> Option<FadeSpec> {
    let behavior = ctx.behavior;
    let mut node = root;
    loop {
        if !ctx.states[node.index()].active {
            return None;
        }
        node = match &behavior.node(node).kind {
            NodeKind::StateMachine(machine) => {
                let current = fades(ctx, node).current()?;
                if let Some((_, transition)) = find_transition(ctx, machine, current, Some(event)) {
                    return effect_spec(ctx, transition.effect).0;
                }
                state_generator(behavior, machine, current)?
            }
            NodeKind::GraphSwap => return None,
            _ => ctx.view().inner(node)?.1,
        };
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
    let to_generator = state_generator(ctx.behavior, machine, to);
    let reentry = (from == to).then(|| match self_mode {
        EffectSelfTransitionMode::Continue => Reentry::PlayOn,
        EffectSelfTransitionMode::ContinueIfCyclicBlendIfAcyclic => {
            if to_generator.is_some_and(|generator| is_cyclic(ctx.view(), generator)) {
                Reentry::PlayOn
            } else {
                Reentry::Blend
            }
        }
        EffectSelfTransitionMode::Blend => Reentry::Blend,
        EffectSelfTransitionMode::Reset => Reentry::Restart,
    });
    if reentry == Some(Reentry::PlayOn) {
        return;
    }
    if let Some(state) = state_info(ctx.behavior, machine, from) {
        ctx.raise_all(&state.exit_events);
    }
    if let Some(state) = state_info(ctx.behavior, machine, to) {
        ctx.raise_all(&state.enter_events);
    }
    if let Some(event) = machine.change_event {
        ctx.raise(event);
    }
    match reentry {
        None => fades(ctx, id).push(to, spec, machine.max_fades),
        Some(reentry) => {
            let blend = spec.filter(|spec| reentry == Reentry::Blend && spec.duration > 0.0);
            let blended = blend.zip(to_generator).is_some_and(|(spec, generator)| {
                blend_into_itself(ctx, id, machine, generator, spec)
            });
            if !blended {
                if let Some(generator) = to_generator {
                    reset_subtree(ctx, generator);
                }
                fades(ctx, id).reset(to);
            }
        }
    }
    end_retired(ctx, id);
}

/// How a transition treats the state it leaves when it enters that state again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reentry {
    PlayOn,
    Restart,
    /// Fades from the running instance into a restarted one.
    Blend,
}

/// Sets the running instance of the current state aside and fades a restarted one in over it.
/// False when the instance cannot be set aside; nothing changed then.
fn blend_into_itself(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    machine: &StateMachineNode,
    generator: NodeId,
    spec: FadeSpec,
) -> bool {
    let Some(running) = EarlierInstance::take_running(ctx, generator) else {
        ctx.warn_node(id, "self-blend", || {
            "a state holding a graph swap cannot blend into itself; it restarts instead".to_owned()
        });
        return false;
    };
    fades(ctx, id).push_restarted(running, spec, machine.max_fades);
    true
}

/// The layer indices of `targets` (from [`borrow_targets`]), those whose output counts first, each
/// group in stack order. A node that several layers reach advances in the first one only, so its
/// events and annotations must not be raised in a layer whose output is discarded.
fn counted_layers_first(targets: &[(usize, bool)]) -> impl Iterator<Item = usize> + '_ {
    let layers_where = move |counted: bool| {
        targets
            .iter()
            .enumerate()
            .filter(move |&(_, &(_, keep_output))| keep_output == counted)
            .map(|(layer, _)| layer)
    };
    layers_where(true).chain(layers_where(false))
}

pub(super) fn advance_machine(ctx: &mut Ctx<'_>, id: NodeId, machine: &StateMachineNode, dt: f32) {
    if let Some(current) = fades(ctx, id).current()
        && let Some((to, transition)) = find_transition(ctx, machine, current, None)
    {
        start_transition(ctx, id, machine, current, to, transition.effect);
    }
    fades(ctx, id).advance(dt);
    end_retired(ctx, id);
    let targets = borrow_targets(ctx, id);
    for layer in counted_layers_first(&targets) {
        let (target, keep_output) = targets[layer];
        let mark = ctx.output_mark();
        in_layer(ctx, id, layer, |ctx| {
            visit(ctx, machine.states[target], 0.0);
            if let Some(generator) = state_generator(ctx.behavior, machine, target) {
                visit(ctx, generator, dt);
            }
        });
        if !keep_output {
            ctx.discard_output_since(mark);
        }
    }
    return_targets(ctx, id, targets);
}

pub(super) fn machine_event(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    machine: &StateMachineNode,
    event: EventId,
) {
    if let Some(current) = fades(ctx, id).current()
        && let Some((to, transition)) = find_transition(ctx, machine, current, Some(event))
    {
        start_transition(ctx, id, machine, current, to, transition.effect);
    }
    // The layers after the transition: the instance a state blending into itself leaves receives
    // the event, its restarted one starts on the next visit.
    let receivers = borrow_targets(ctx, id);
    for (layer, &(receiver, _)) in receivers.iter().enumerate() {
        if let Some(generator) = state_generator(ctx.behavior, machine, receiver) {
            in_layer(ctx, id, layer, |ctx| handle_event(ctx, generator, event));
        }
    }
    return_targets(ctx, id, receivers);
}

/// Blends the generators of the fade stack's layers into `out`. The output is a delta when the
/// layer being faded to is one; layers of the other kind are left out.
fn generate_layers(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    generator_of: impl Fn(usize) -> Option<NodeId>,
    out: &mut PoseBuf,
) {
    let layers = borrow_layers(ctx, id);
    generate_layer_poses(ctx, id, &layers, generator_of, out);
    return_layers(ctx, id, layers);
}

fn generate_layer_poses(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    layers: &[(usize, f32)],
    generator_of: impl Fn(usize) -> Option<NodeId>,
    out: &mut PoseBuf,
) {
    if let [(only, _)] = layers {
        if let Some(generator) = generator_of(*only) {
            in_layer(ctx, id, 0, |ctx| generate(ctx, generator, out));
        }
        return;
    }
    let current = layers.last().and_then(|(target, _)| generator_of(*target));
    let mode = current.and_then(|current| output_additive_mode(ctx.view(), current));
    let additive = mode.is_some();
    if let Some(mode) = mode {
        out.identity_delta(mode);
    }
    let base = ctx.base();
    let mut animating = AnimatingWeights::new(base.len());
    for (index, &(target, weight)) in layers.iter().enumerate() {
        let Some(generator) = generator_of(target).filter(|_| weight > 0.0) else {
            continue;
        };
        let mut layer = ctx.scratch.pool.take(base);
        let same_kind = in_layer(ctx, id, index, |ctx| {
            let same_kind = output_is_additive(ctx.view(), generator) == additive;
            if same_kind {
                generate(ctx, generator, &mut layer);
            }
            same_kind
        });
        if same_kind {
            animating.add(&layer, weight);
            if let Err(error) = out.accumulate(&layer, weight, None) {
                ctx.warn_node(id, "fade-blend", || format!("cross-fade failed: {error}"));
            }
        } else {
            ctx.warn_node(id, "fade-mixed-additive", || {
                "cannot cross-fade between an additive and a full pose; the faded-out side is dropped".to_owned()
            });
        }
        ctx.scratch.pool.give(layer);
    }
    if let Err(error) = out.fill_unanimated_share(&animating, base) {
        ctx.warn_node(id, "fade-blend", || format!("cross-fade failed: {error}"));
    }
}

pub(super) fn generate_machine(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    machine: &StateMachineNode,
    out: &mut PoseBuf,
) {
    let behavior = ctx.behavior;
    generate_layers(
        ctx,
        id,
        |state| state_generator(behavior, machine, state),
        out,
    );
}

fn selected_index(ctx: &Ctx<'_>, id: NodeId, selector: &SelectorNode) -> Option<usize> {
    let index = ctx.param(id, selector_params::SELECTED) as i32;
    let valid = usize::try_from(index)
        .ok()
        .filter(|&index| index < selector.generators.len());
    if valid.is_none() {
        ctx.warn_node(id, "selector-index", || {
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
    let targets = borrow_targets(ctx, id);
    for layer in counted_layers_first(&targets) {
        let (target, keep_output) = targets[layer];
        let mark = ctx.output_mark();
        visit(ctx, selector.generators[target], dt);
        if !keep_output {
            ctx.discard_output_since(mark);
        }
    }
    return_targets(ctx, id, targets);
}

pub(super) fn selector_event(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    selector: &SelectorNode,
    event: EventId,
) {
    let receivers = borrow_targets(ctx, id);
    for &(target, _) in &receivers {
        handle_event(ctx, selector.generators[target], event);
    }
    return_targets(ctx, id, receivers);
}

pub(super) fn generate_selector(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    selector: &SelectorNode,
    out: &mut PoseBuf,
) {
    generate_layers(ctx, id, |index| Some(selector.generators[index]), out);
}
