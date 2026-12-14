//! `BSBehaviorGraphSwapGenerator`: runs a separately compiled behavior in place of the node. The
//! swapped graph has its own node states but shares variables, events and the tick's output.

use std::sync::Arc;

use super::{Ctx, NodeData, NodeState, deactivate, deactivate_unreached, visit};
use crate::anim::behavior::graph::{CompiledBehavior, NodeId};

#[derive(Clone, Debug)]
pub(in crate::anim::behavior) struct SubGraph {
    pub behavior: Arc<CompiledBehavior>,
    pub states: Vec<NodeState>,
}

#[derive(Clone, Debug, Default)]
pub(in crate::anim::behavior) struct SwapState {
    pub current: Option<SubGraph>,
    /// Replaces `current` when the node next advances, so the old graph's deactivation events
    /// are raised inside a tick.
    pub next: Option<SubGraph>,
}

fn swap_state<'s>(ctx: &'s mut Ctx<'_>, id: NodeId) -> &'s mut SwapState {
    match &mut ctx.states[id.index()].data {
        NodeData::Swap(swap) => swap,
        other => unreachable!("node {id:?} is not a graph swap: {other:?}"),
    }
}

/// Runs `f` with a context for the swapped-in graph and its root; `None` while the node is empty.
pub(super) fn with_swapped<R>(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    f: impl FnOnce(&mut Ctx<'_>, NodeId) -> R,
) -> Option<R> {
    let NodeData::Swap(swap) = &mut ctx.states[id.index()].data else {
        return None;
    };
    let sub = swap.current.as_mut()?;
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

/// Deactivates every active node of the swapped-in graph.
pub(super) fn deactivate_swapped(ctx: &mut Ctx<'_>, id: NodeId) {
    with_swapped(ctx, id, |sub, _| {
        for index in 0..sub.states.len() {
            deactivate(sub, NodeId(index as u32));
        }
    });
}

pub(super) fn advance_swapped(ctx: &mut Ctx<'_>, id: NodeId, dt: f32) {
    if swap_state(ctx, id).next.is_some() {
        deactivate_swapped(ctx, id);
        let swap = swap_state(ctx, id);
        swap.current = swap.next.take();
    }
    with_swapped(ctx, id, |sub, root| {
        visit(sub, root, dt);
        deactivate_unreached(sub);
    });
}
