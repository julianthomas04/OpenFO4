//! When the event a swap sends reaches the graph it swaps in.

use crate::anim::behavior::{
    AnimOutput, BehaviorInstance, EventId, Value, VariableError, VariableId,
};

/// Where in the swap-in tick the event of a swap (`SwapRequest::then_send`) reaches the new graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StartOrder {
    /// After the new graph's first advance: the graph runs one step in its start state, then the
    /// event takes effect, as an event the graph raised itself would.
    AfterFirstAdvance,
    /// Before the new graph's first advance: the event takes effect at clip time zero, so a clip
    /// that the event restarts is not advanced into and restarted a second time. The game's data
    /// does not give this order. It reproduces what vanilla's audio shows, the clamp sound
    /// `NPCHumanPipboyClampOn` of the Pip-Boy pickup once at clip zero (captures
    /// `20261219-1236-qp_c1s_pickup` and the `pf_cr2_pickup` runs).
    BeforeFirstAdvance,
}

/// The pass that installs a swapped-in graph and sends it its start event without letting time
/// pass, run ahead of the tick that advances it. What it raises is kept to lead that tick's output.
#[derive(Default)]
pub(super) struct StartPass {
    pending: Option<EventId>,
    output: AnimOutput,
}

impl StartPass {
    /// Starts the next swapped-in graph with `event` before its first advance.
    pub fn schedule(&mut self, event: EventId) {
        self.pending = Some(event);
    }

    /// Runs the scheduled pass, if any, with this tick's variable writes.
    pub fn run(
        &mut self,
        instance: &mut BehaviorInstance,
        writes: &[(VariableId, Value)],
    ) -> Result<(), VariableError> {
        let Some(event) = self.pending.take() else {
            return Ok(());
        };
        self.output.graph_events.clear();
        self.output.annotations.clear();
        instance.raise_after_advance(event);
        instance.tick_into(0.0, writes, &[], &mut self.output)
    }

    /// Puts what the pass raised in front of `output`, the output of the tick that followed it.
    pub fn lead(&mut self, output: &mut AnimOutput) {
        output
            .graph_events
            .splice(0..0, self.output.graph_events.drain(..));
        output
            .annotations
            .splice(0..0, self.output.annotations.drain(..));
    }
}
