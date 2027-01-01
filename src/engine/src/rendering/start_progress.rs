//! Reads, for the load gate, how far the `OPENFO4_QUESTS` start of a new game is.

use super::script_link::ScriptLink;
use crate::game_flow::StartProgress;
use crate::sim::{DebugQuestRunner, SimWorld};

/// `None` for a load no debug start armed. A runner that finished, and so left, has no leading
/// command unrun.
pub(super) fn start_progress(
    armed: bool,
    runner: Option<&DebugQuestRunner>,
    link: &ScriptLink,
    sim: &SimWorld,
) -> Option<StartProgress> {
    armed.then(|| {
        StartProgress::new(
            runner.is_some_and(DebugQuestRunner::leading_unrun),
            link.stage_work_in_flight(sim),
            sim.player_furniture().is_some(),
        )
    })
}
