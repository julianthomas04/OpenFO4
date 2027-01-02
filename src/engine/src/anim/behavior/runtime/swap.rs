//! `BSBehaviorGraphSwapGenerator`: runs a separately compiled behavior in place of the node. The
//! swapped graph has its own node states but shares variables, events and the tick's output.
//! A swap either switches at once or blends: the replaced graph then plays on, and its pose fades
//! into the new graph's. It neither receives events nor raises any, into the new graph or the
//! tick's output; its annotations count as the blend's event mode allows. The blend is linear
//! over a given time, or that of the transition the event the new graph is entered by takes in
//! it, which treats the replaced graph as the state it leaves. A swap asked for while a blend
//! runs chains a blend over it, as a state machine's transition interrupted by another does: the
//! graphs blending out keep fading on their own clocks under the new one.

use std::sync::Arc;

use super::fade::shape;
use super::pose_buf::AnimatingWeights;
use super::{
    Ctx, GraphPlace, NodeData, NodeState, PoseBuf, deactivate, deactivate_unreached,
    generate_absolute, handle_event, state_machine, visit,
};
use crate::anim::behavior::format::{BlendCurve, EffectEventMode};
use crate::anim::behavior::graph::{CompiledBehavior, NodeId};
use crate::anim::behavior::names::{EventId, Value, VariableId};
use crate::anim::pose_ops::Crossfade;

#[derive(Clone, Debug)]
pub(in crate::anim::behavior) struct SubGraph {
    pub behavior: Arc<CompiledBehavior>,
    pub states: Vec<NodeState>,
}

/// A graph waiting to replace the current one when the node next advances.
#[derive(Clone, Debug)]
pub(in crate::anim::behavior) struct PendingSwap {
    pub graph: SubGraph,
    pub handover: Handover,
    /// The initial values of the variables `graph` does not declare, which graphs blending out
    /// may write while they play on; they are put back whenever one of those stops.
    pub resets: Arc<[(VariableId, Value)]>,
}

/// How the replaced graph gives way; see `SwapBlend`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::anim::behavior) enum Handover {
    Immediate,
    Linear(f32),
    EntryTransition(EventId),
}

/// A graph a blended swap replaced, playing on until the graph above it has faded in over it.
#[derive(Clone, Debug)]
struct Outgoing {
    graph: SubGraph,
    /// How the graph that replaced this one fades in over it.
    fade: OutgoingFade,
}

#[derive(Clone, Copy, Debug)]
enum OutgoingFade {
    /// Waits for the entry event within the tick of the swap; until then the old graph's pose
    /// shows alone.
    AwaitingEntry { event: EventId, tick: u64 },
    Fading {
        crossfade: Crossfade,
        curve: BlendCurve,
        /// Whose annotations count meanwhile.
        event_mode: EffectEventMode,
    },
}

impl Outgoing {
    /// The share of the graph that replaced this one, over this one.
    fn replacing_weight(&self) -> f32 {
        match self.fade {
            OutgoingFade::AwaitingEntry { .. } => 0.0,
            OutgoingFade::Fading {
                crossfade, curve, ..
            } => shape(curve, crossfade.weight()),
        }
    }

    fn event_mode(&self) -> EffectEventMode {
        match self.fade {
            OutgoingFade::AwaitingEntry { .. } => EffectEventMode::ProcessAll,
            OutgoingFade::Fading { event_mode, .. } => event_mode,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(in crate::anim::behavior) struct SwapState {
    pub current: Option<SubGraph>,
    /// Replaces `current` when the node next advances, so the old graph's deactivation events
    /// are raised inside a tick.
    pub next: Option<PendingSwap>,
    /// The initial values of the variables `current` does not declare.
    current_resets: Option<Arc<[(VariableId, Value)]>>,
    /// The graphs blending out, oldest first; each is faded over by the next, the newest by
    /// `current`.
    outgoing: Vec<Outgoing>,
}

fn swap_state<'s>(ctx: &'s mut Ctx<'_>, id: NodeId) -> &'s mut SwapState {
    match &mut ctx.states[id.index()].data {
        NodeData::Swap(swap) => swap,
        other => unreachable!("node {id:?} is not a graph swap: {other:?}"),
    }
}

/// Runs `f` with a context for the graph `pick` selects and its root; `None` without one.
fn with_graph<R>(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    place: GraphPlace,
    pick: impl FnOnce(&mut SwapState) -> Option<&mut SubGraph>,
    f: impl FnOnce(&mut Ctx<'_>, NodeId) -> R,
) -> Option<R> {
    let NodeData::Swap(swap) = &mut ctx.states[id.index()].data else {
        return None;
    };
    let sub = pick(swap)?;
    let behavior = Arc::clone(&sub.behavior);
    let mut sub_ctx = Ctx {
        behavior: &behavior,
        states: &mut sub.states,
        vars: ctx.vars,
        scratch: ctx.scratch,
        rng: &mut *ctx.rng,
        pass: ctx.pass,
        tick: ctx.tick,
        delivery: ctx.delivery,
        run_modifiers: ctx.run_modifiers,
        copy_inputs: ctx.copy_inputs,
        held: ctx.held,
        place,
    };
    Some(f(&mut sub_ctx, behavior.root))
}

/// Runs `f` with a context for the swapped-in graph and its root; `None` while the node is empty.
pub(super) fn with_swapped<R>(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    f: impl FnOnce(&mut Ctx<'_>, NodeId) -> R,
) -> Option<R> {
    let place = ctx.place.shown_below();
    with_graph(ctx, id, place, |swap| swap.current.as_mut(), f)
}

/// Runs `f` with a context for the graph blending out at `index`, oldest first.
fn with_outgoing<R>(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    index: usize,
    f: impl FnOnce(&mut Ctx<'_>, NodeId) -> R,
) -> Option<R> {
    with_graph(
        ctx,
        id,
        GraphPlace::Outgoing,
        |swap| {
            swap.outgoing
                .get_mut(index)
                .map(|outgoing| &mut outgoing.graph)
        },
        f,
    )
}

fn deactivate_all(sub: &mut Ctx<'_>) {
    for index in 0..sub.states.len() {
        deactivate(sub, NodeId(index as u32));
    }
}

/// Stops the oldest `count` graphs blending out, and puts back the variables the current graph
/// does not declare, which they may have written. Graphs that go on blending out read the
/// variables they declare live, so those keep their values.
fn drop_outgoing(ctx: &mut Ctx<'_>, id: NodeId, count: usize) {
    let count = count.min(swap_state(ctx, id).outgoing.len());
    if count == 0 {
        return;
    }
    let mark = ctx.output_mark();
    for index in 0..count {
        with_outgoing(ctx, id, index, |sub, _| deactivate_all(sub));
    }
    ctx.discard_events_since(mark);
    let swap = swap_state(ctx, id);
    swap.outgoing.drain(..count);
    let Some(resets) = swap.current_resets.clone() else {
        return;
    };
    let declared_by_remaining = |variable: VariableId| {
        swap.outgoing.iter().any(|outgoing| {
            let declared = &outgoing.graph.behavior.declared_variables;
            declared.binary_search(&variable).is_ok()
        })
    };
    let resets: Vec<_> = resets
        .iter()
        .copied()
        .filter(|&(variable, _)| !declared_by_remaining(variable))
        .collect();
    for (variable, initial) in resets {
        if let Err(error) = ctx.vars.set_variable(variable, initial) {
            ctx.warn_node(id, "swap-reset", || {
                format!(
                    "a variable cannot go back to its initial value after a blended swap: {error}"
                )
            });
        }
    }
}

fn drop_all_outgoing(ctx: &mut Ctx<'_>, id: NodeId) {
    let count = swap_state(ctx, id).outgoing.len();
    drop_outgoing(ctx, id, count);
}

/// Deactivates every active node of the swapped-in graph and of the graphs still blending out.
pub(super) fn deactivate_swapped(ctx: &mut Ctx<'_>, id: NodeId) {
    drop_all_outgoing(ctx, id);
    with_swapped(ctx, id, |sub, _| deactivate_all(sub));
}

pub(super) fn advance_swapped(ctx: &mut Ctx<'_>, id: NodeId, dt: f32) {
    if let Some(pending) = swap_state(ctx, id).next.take() {
        install(ctx, id, pending);
    }
    advance_outgoing(ctx, id, dt);
    let incoming_counts = swap_state(ctx, id)
        .outgoing
        .last()
        .is_none_or(|outgoing| outgoing.event_mode() != EffectEventMode::IgnoreToGenerator);
    let mark = ctx.output_mark();
    with_swapped(ctx, id, |sub, root| {
        visit(sub, root, dt);
        deactivate_unreached(sub);
    });
    if !incoming_counts {
        ctx.discard_output_since(mark);
    }
}

/// Makes `pending` the current graph. A blended handover keeps the current graph playing as the
/// newest graph blending out; one at once ends it and every graph still blending out.
fn install(ctx: &mut Ctx<'_>, id: NodeId, pending: PendingSwap) {
    let fade = match pending.handover {
        Handover::Immediate => None,
        Handover::Linear(seconds) => {
            (seconds > 0.0 && seconds.is_finite()).then(|| OutgoingFade::Fading {
                crossfade: Crossfade::new(seconds),
                curve: BlendCurve::Linear,
                event_mode: EffectEventMode::ProcessAll,
            })
        }
        Handover::EntryTransition(event) => Some(OutgoingFade::AwaitingEntry {
            event,
            tick: ctx.tick,
        }),
    };
    let swap = swap_state(ctx, id);
    swap.current_resets = Some(pending.resets);
    if let Some(fade) = fade
        && let Some(graph) = swap.current.take()
    {
        swap.outgoing.push(Outgoing { graph, fade });
    } else {
        with_swapped(ctx, id, |sub, _| deactivate_all(sub));
        drop_all_outgoing(ctx, id);
    }
    swap_state(ctx, id).current = Some(pending.graph);
}

/// Advances the graphs blending out. Once a graph has faded in fully, the graphs under it are
/// dropped; when the entry event the newest waits for did not come in the tick of the swap, all
/// are. They are visited in every pass, so their nodes stay active between the passes of a tick.
fn advance_outgoing(ctx: &mut Ctx<'_>, id: NodeId, dt: f32) {
    let tick = ctx.tick;
    let swap = swap_state(ctx, id);
    let mut missed_entry = None;
    for outgoing in &mut swap.outgoing {
        match &mut outgoing.fade {
            OutgoingFade::AwaitingEntry { event, tick: since } if *since != tick => {
                missed_entry = Some(*event);
            }
            OutgoingFade::AwaitingEntry { .. } => {}
            OutgoingFade::Fading { crossfade, .. } => crossfade.advance(dt),
        }
    }
    let faded_over = swap
        .outgoing
        .iter()
        .rposition(|outgoing| outgoing.replacing_weight() >= 1.0)
        .map(|index| index + 1);
    if let Some(event) = missed_entry {
        ctx.warn_node(id, "swap-entry", || {
            format!("the entry event {event:?} did not reach the swapped-in graph; it replaces the old ones at once")
        });
        drop_all_outgoing(ctx, id);
    } else if let Some(count) = faded_over {
        drop_outgoing(ctx, id, count);
    }
    let count = swap_state(ctx, id).outgoing.len();
    for index in 0..count {
        let annotations_count = swap_state(ctx, id).outgoing[index..]
            .iter()
            .all(|outgoing| outgoing.event_mode() != EffectEventMode::IgnoreFromGenerator);
        let mark = ctx.output_mark();
        with_outgoing(ctx, id, index, |sub, root| {
            visit(sub, root, dt);
            deactivate_unreached(sub);
        });
        if annotations_count {
            ctx.discard_events_since(mark);
        } else {
            ctx.discard_output_since(mark);
        }
    }
}

/// Delivers `event` to the swapped-in graph. When it is the entry event the newest graph blending
/// out waits for, the transition it takes there decides first how that graph fades out: over the
/// transition's blend, or, without one, at once with every graph still blending out.
pub(super) fn deliver_event(ctx: &mut Ctx<'_>, id: NodeId, event: EventId) {
    let awaited = matches!(
        swap_state(ctx, id).outgoing.last(),
        Some(Outgoing {
            fade: OutgoingFade::AwaitingEntry { event: awaited, .. },
            ..
        }) if *awaited == event
    );
    if awaited {
        let entry = with_swapped(ctx, id, |sub, root| {
            state_machine::entry_transition_fade(sub, root, event)
        })
        .flatten()
        .filter(|spec| spec.duration > 0.0);
        match (entry, swap_state(ctx, id).outgoing.last_mut()) {
            (Some(spec), Some(outgoing)) => {
                outgoing.fade = OutgoingFade::Fading {
                    crossfade: Crossfade::new(spec.duration),
                    curve: spec.curve,
                    event_mode: spec.event_mode,
                };
            }
            _ => drop_all_outgoing(ctx, id),
        }
    }
    with_swapped(ctx, id, |sub, root| handle_event(sub, root, event));
}

/// The swapped-in graph's pose, blended over the poses of the graphs still blending out.
pub(super) fn generate_swapped(ctx: &mut Ctx<'_>, id: NodeId, out: &mut PoseBuf) {
    if swap_state(ctx, id).outgoing.is_empty() {
        with_swapped(ctx, id, |sub, root| super::generate(sub, root, out));
        return;
    }
    let weights = layer_weights(&swap_state(ctx, id).outgoing);
    let base = ctx.base();
    out.reset(base);
    let mut animating = AnimatingWeights::new(base.len());
    let mut blended = Ok(());
    for (index, &weight) in weights.iter().enumerate() {
        let mut layer = ctx.scratch.pool.take(base);
        if index + 1 == weights.len() {
            with_swapped(ctx, id, |sub, root| {
                generate_absolute(sub, root, &mut layer);
            });
        } else {
            with_outgoing(ctx, id, index, |sub, root| {
                generate_absolute(sub, root, &mut layer);
            });
        }
        animating.add(&layer, weight);
        blended = blended.and_then(|()| out.accumulate(&layer, weight, None));
        ctx.scratch.pool.give(layer);
    }
    if let Err(error) = blended.and_then(|()| out.fill_unanimated_share(&animating, base)) {
        ctx.warn_node(id, "swap-blend", || {
            format!("cannot blend the swap: {error}")
        });
    }
}

/// The share of each graph in the pose, the outgoing ones oldest first and the current one last;
/// they sum to 1.
fn layer_weights(outgoing: &[Outgoing]) -> Vec<f32> {
    let mut weights = vec![0.0; outgoing.len() + 1];
    let mut remaining = 1.0;
    for (index, layer) in outgoing.iter().enumerate().rev() {
        let replacing = layer.replacing_weight() * remaining;
        weights[index + 1] = replacing;
        remaining -= replacing;
    }
    weights[0] = remaining;
    weights
}
