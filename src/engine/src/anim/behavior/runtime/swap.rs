//! `BSBehaviorGraphSwapGenerator`: runs a separately compiled behavior in place of the node. The
//! swapped graph has its own node states but shares variables, events and the tick's output.
//! A swap either switches at once or blends: the replaced graph then plays on, and its pose fades
//! into the new graph's. It neither receives events nor raises any, into the new graph or the
//! tick's output; its annotations count as the blend's event mode allows. The blend is linear
//! over a given time, or that of the transition the event the new graph is entered by takes in
//! it, which treats the replaced graph as the state it leaves.

use std::sync::Arc;

use super::fade::shape;
use super::pose_buf::AnimatingWeights;
use super::{
    Ctx, NodeData, NodeState, PoseBuf, deactivate, deactivate_unreached, generate_absolute,
    handle_event, state_machine, visit,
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
    /// The initial values of the variables `graph` does not declare, which the replaced graph
    /// may write while it plays on; they are put back once it stops.
    pub resets: Arc<[(VariableId, Value)]>,
}

/// How the replaced graph gives way; see `SwapBlend`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::anim::behavior) enum Handover {
    Immediate,
    Linear(f32),
    EntryTransition(EventId),
}

/// The graph a blended swap replaced, playing on until its pose has faded out.
#[derive(Clone, Debug)]
struct Outgoing {
    graph: SubGraph,
    fade: OutgoingFade,
    resets: Arc<[(VariableId, Value)]>,
}

#[derive(Clone, Copy, Debug)]
enum OutgoingFade {
    /// Waits for the entry event within the tick of the swap; until then the old graph's pose
    /// shows alone.
    AwaitingEntry { event: EventId, tick: u64 },
    Fading {
        crossfade: Crossfade,
        curve: BlendCurve,
        /// Whose events and annotations count meanwhile.
        event_mode: EffectEventMode,
    },
}

impl Outgoing {
    /// The incoming graph's share of the pose.
    fn incoming_weight(&self) -> f32 {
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
    outgoing: Option<Outgoing>,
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
        run_modifiers: ctx.run_modifiers,
        copy_inputs: ctx.copy_inputs,
    };
    Some(f(&mut sub_ctx, behavior.root))
}

/// Runs `f` with a context for the swapped-in graph and its root; `None` while the node is empty.
pub(super) fn with_swapped<R>(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    f: impl FnOnce(&mut Ctx<'_>, NodeId) -> R,
) -> Option<R> {
    with_graph(ctx, id, |swap| swap.current.as_mut(), f)
}

fn with_outgoing<R>(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    f: impl FnOnce(&mut Ctx<'_>, NodeId) -> R,
) -> Option<R> {
    with_graph(
        ctx,
        id,
        |swap| swap.outgoing.as_mut().map(|outgoing| &mut outgoing.graph),
        f,
    )
}

fn deactivate_all(sub: &mut Ctx<'_>) {
    for index in 0..sub.states.len() {
        deactivate(sub, NodeId(index as u32));
    }
}

/// Stops the graph blending out, if any, and puts back the variables it may have written that
/// the swapped-in graph does not declare.
fn drop_outgoing(ctx: &mut Ctx<'_>, id: NodeId) {
    let mark = ctx.output_mark();
    with_outgoing(ctx, id, |sub, _| deactivate_all(sub));
    ctx.discard_events_since(mark);
    let Some(outgoing) = swap_state(ctx, id).outgoing.take() else {
        return;
    };
    for &(variable, initial) in outgoing.resets.iter() {
        if let Err(error) = ctx.vars.set_variable(variable, initial) {
            ctx.warn_node(id, "swap-reset", || {
                format!(
                    "a variable cannot go back to its initial value after a blended swap: {error}"
                )
            });
        }
    }
}

/// Deactivates every active node of the swapped-in graph and of a graph still blending out.
pub(super) fn deactivate_swapped(ctx: &mut Ctx<'_>, id: NodeId) {
    drop_outgoing(ctx, id);
    with_swapped(ctx, id, |sub, _| deactivate_all(sub));
}

pub(super) fn advance_swapped(ctx: &mut Ctx<'_>, id: NodeId, dt: f32) {
    if let Some(pending) = swap_state(ctx, id).next.take() {
        drop_outgoing(ctx, id);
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
        if let Some(fade) = fade
            && let Some(graph) = swap.current.take()
        {
            swap.outgoing = Some(Outgoing {
                graph,
                fade,
                resets: pending.resets,
            });
        } else {
            with_swapped(ctx, id, |sub, _| deactivate_all(sub));
        }
        swap_state(ctx, id).current = Some(pending.graph);
    }
    advance_outgoing(ctx, id, dt);
    let incoming_counts = swap_state(ctx, id)
        .outgoing
        .as_ref()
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

/// Advances the graph that is blending out, and drops it once its pose has faded out or when the
/// entry event it waits for did not come in the tick of the swap. It is visited in every pass, so
/// its nodes stay active between the passes of a tick.
fn advance_outgoing(ctx: &mut Ctx<'_>, id: NodeId, dt: f32) {
    let tick = ctx.tick;
    let Some(outgoing) = &mut swap_state(ctx, id).outgoing else {
        return;
    };
    let ended = match &mut outgoing.fade {
        OutgoingFade::AwaitingEntry { event, tick: since } => (*since != tick).then_some(*event),
        OutgoingFade::Fading { crossfade, .. } => {
            crossfade.advance(dt);
            None
        }
    };
    let faded = outgoing.incoming_weight() >= 1.0;
    let annotations_count = outgoing.event_mode() != EffectEventMode::IgnoreFromGenerator;
    if let Some(event) = ended {
        ctx.warn_node(id, "swap-entry", || {
            format!("the entry event {event:?} did not reach the swapped-in graph; it replaces the old one at once")
        });
    }
    if faded || ended.is_some() {
        drop_outgoing(ctx, id);
        return;
    }
    let mark = ctx.output_mark();
    with_outgoing(ctx, id, |sub, root| {
        visit(sub, root, dt);
        deactivate_unreached(sub);
    });
    if annotations_count {
        ctx.discard_events_since(mark);
    } else {
        ctx.discard_output_since(mark);
    }
}

/// Delivers `event` to the swapped-in graph. When it is the entry event a blended swap waits
/// for, the transition it takes there decides first how the old graph fades out: over that
/// transition's blend, or at once without one.
pub(super) fn deliver_event(ctx: &mut Ctx<'_>, id: NodeId, event: EventId) {
    let awaited = matches!(
        swap_state(ctx, id).outgoing,
        Some(Outgoing {
            fade: OutgoingFade::AwaitingEntry { event: awaited, .. },
            ..
        }) if awaited == event
    );
    if awaited {
        let entry = with_swapped(ctx, id, |sub, root| {
            state_machine::entry_transition_fade(sub, root, event)
        })
        .flatten()
        .filter(|spec| spec.duration > 0.0);
        match (entry, &mut swap_state(ctx, id).outgoing) {
            (Some(spec), Some(outgoing)) => {
                outgoing.fade = OutgoingFade::Fading {
                    crossfade: Crossfade::new(spec.duration),
                    curve: spec.curve,
                    event_mode: spec.event_mode,
                };
            }
            _ => drop_outgoing(ctx, id),
        }
    }
    with_swapped(ctx, id, |sub, root| handle_event(sub, root, event));
}

/// The swapped-in graph's pose, blended with the pose of a graph still blending out.
pub(super) fn generate_swapped(ctx: &mut Ctx<'_>, id: NodeId, out: &mut PoseBuf) {
    let Some(weight) = swap_state(ctx, id)
        .outgoing
        .as_ref()
        .map(Outgoing::incoming_weight)
    else {
        with_swapped(ctx, id, |sub, root| super::generate(sub, root, out));
        return;
    };
    let behavior = ctx.behavior;
    let rest = &behavior.rest_pose;
    let mut outgoing = ctx.scratch.pool.take(rest);
    let mut incoming = ctx.scratch.pool.take(rest);
    with_outgoing(ctx, id, |sub, root| {
        generate_absolute(sub, root, &mut outgoing);
    });
    with_swapped(ctx, id, |sub, root| {
        generate_absolute(sub, root, &mut incoming);
    });
    out.reset(rest);
    let mut animating = AnimatingWeights::new(rest.len());
    animating.add(&outgoing, 1.0 - weight);
    animating.add(&incoming, weight);
    let blended = out
        .accumulate(&outgoing, 1.0 - weight, None)
        .and_then(|()| out.accumulate(&incoming, weight, None))
        .and_then(|()| out.fill_unanimated_share(&animating, rest));
    if let Err(error) = blended {
        ctx.warn_node(id, "swap-blend", || {
            format!("cannot blend the swap: {error}")
        });
    }
    ctx.scratch.pool.give(outgoing);
    ctx.scratch.pool.give(incoming);
}
