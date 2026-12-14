//! The instance a state machine's state was running when a transition entered the state again
//! with a blend: the node states of the state's generator subtree, kept aside while a restarted
//! instance runs in their place, and run in place again for as long as it is blended out.

use super::{Ctx, NodeState, deactivate, subtree};
use crate::anim::behavior::graph::NodeId;

#[derive(Clone, Debug)]
pub(in crate::anim::behavior) struct EarlierInstance {
    nodes: Vec<NodeId>,
    states: Vec<NodeState>,
}

impl EarlierInstance {
    /// Takes the running instance of `generator`'s subtree out of the graph and leaves fresh,
    /// inactive nodes in its place, which start on their next visit. `None`, with the graph left
    /// as it is, when a node of the subtree cannot start afresh.
    pub fn take_running(ctx: &mut Ctx<'_>, generator: NodeId) -> Option<Self> {
        let behavior = ctx.behavior;
        let nodes = subtree(behavior, generator);
        let mut states = nodes
            .iter()
            .map(|&node| {
                let definition = behavior.node(node);
                ctx.states[node.index()].restarted(&definition.kind, &definition.params)
            })
            .collect::<Option<Vec<_>>>()?;
        swap_states(&nodes, &mut states, ctx.states);
        Some(Self { nodes, states })
    }

    /// Runs `f` with this instance in place of the graph's own.
    pub fn run<R>(&mut self, ctx: &mut Ctx<'_>, f: impl FnOnce(&mut Ctx<'_>) -> R) -> R {
        swap_states(&self.nodes, &mut self.states, ctx.states);
        let result = f(ctx);
        swap_states(&self.nodes, &mut self.states, ctx.states);
        result
    }

    /// Deactivates the instance's active nodes, as the graph's own end when they are left.
    pub fn end(mut self, ctx: &mut Ctx<'_>) {
        let nodes = std::mem::take(&mut self.nodes);
        swap_states(&nodes, &mut self.states, ctx.states);
        for &node in &nodes {
            deactivate(ctx, node);
        }
        swap_states(&nodes, &mut self.states, ctx.states);
    }
}

fn swap_states(nodes: &[NodeId], aside: &mut [NodeState], graph: &mut [NodeState]) {
    for (node, state) in nodes.iter().zip(aside) {
        std::mem::swap(&mut graph[node.index()], state);
    }
}
