//! `BSBehaviorGraphSwapGenerator`: runs a separately compiled behavior in place of the node. The
//! swapped graph has its own node states but shares variables, events and the tick's output.
//! A swap either switches at once or blends: the replaced graph then plays on, without events,
//! and its pose fades into the new graph's over the blend time.

use std::sync::Arc;

use super::{
    Ctx, NodeData, NodeState, PoseBuf, deactivate, deactivate_unreached, generate_absolute, visit,
};
use crate::anim::behavior::graph::{CompiledBehavior, NodeId};

#[derive(Clone, Debug)]
pub(in crate::anim::behavior) struct SubGraph {
    pub behavior: Arc<CompiledBehavior>,
    pub states: Vec<NodeState>,
}

/// A graph waiting to replace the current one when the node next advances.
#[derive(Clone, Debug)]
pub(in crate::anim::behavior) struct PendingSwap {
    pub graph: SubGraph,
    /// Seconds over which the replaced graph's pose fades out; zero switches at once.
    pub blend_seconds: f32,
}

/// The graph a blended swap replaced, playing on until its pose has faded out.
#[derive(Clone, Debug)]
struct Outgoing {
    graph: SubGraph,
    elapsed: f32,
    duration: f32,
}

impl Outgoing {
    /// The incoming graph's share of the pose. Linear in time: an assumption, the game data
    /// gives no curve for the swap's blend.
    fn incoming_weight(&self) -> f32 {
        (self.elapsed / self.duration).clamp(0.0, 1.0)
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

fn drop_outgoing(ctx: &mut Ctx<'_>, id: NodeId) {
    with_outgoing(ctx, id, |sub, _| deactivate_all(sub));
    swap_state(ctx, id).outgoing = None;
}

/// Deactivates every active node of the swapped-in graph and of a graph still blending out.
pub(super) fn deactivate_swapped(ctx: &mut Ctx<'_>, id: NodeId) {
    drop_outgoing(ctx, id);
    with_swapped(ctx, id, |sub, _| deactivate_all(sub));
}

pub(super) fn advance_swapped(ctx: &mut Ctx<'_>, id: NodeId, dt: f32) {
    if let Some(pending) = swap_state(ctx, id).next.take() {
        drop_outgoing(ctx, id);
        let swap = swap_state(ctx, id);
        if pending.blend_seconds > 0.0
            && pending.blend_seconds.is_finite()
            && let Some(graph) = swap.current.take()
        {
            swap.outgoing = Some(Outgoing {
                graph,
                elapsed: 0.0,
                duration: pending.blend_seconds,
            });
        } else {
            with_swapped(ctx, id, |sub, _| deactivate_all(sub));
        }
        swap_state(ctx, id).current = Some(pending.graph);
    }
    advance_outgoing(ctx, id, dt);
    with_swapped(ctx, id, |sub, root| {
        visit(sub, root, dt);
        deactivate_unreached(sub);
    });
}

/// Advances the graph that is blending out, and drops it once its pose has faded out. It is
/// visited in every pass, so its nodes stay active between the passes of a tick.
fn advance_outgoing(ctx: &mut Ctx<'_>, id: NodeId, dt: f32) {
    let faded = match &mut swap_state(ctx, id).outgoing {
        Some(outgoing) => {
            outgoing.elapsed += dt;
            outgoing.incoming_weight() >= 1.0
        }
        None => return,
    };
    if faded {
        drop_outgoing(ctx, id);
        return;
    }
    with_outgoing(ctx, id, |sub, root| {
        visit(sub, root, dt);
        deactivate_unreached(sub);
    });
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
    let blended = out
        .accumulate(&outgoing, 1.0 - weight, None)
        .and_then(|()| out.accumulate(&incoming, weight, None));
    if let Err(error) = blended {
        ctx.warn_node(id, "swap-blend", || {
            format!("cannot blend the swap: {error}")
        });
    }
    ctx.scratch.pool.give(outgoing);
    ctx.scratch.pool.give(incoming);
}
