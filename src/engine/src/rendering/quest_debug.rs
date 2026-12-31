//! Drives the `OPENFO4_QUESTS` runner from the frame loop and holds a command on a quest until the
//! startup fragments the quest's start queued ended.

use super::script_link::ScriptLink;
use crate::sim::{
    DebugCommandError, DebugCommandTarget, DebugFrame, DebugQuestCommand, DebugQuestRunner,
    SimWorld,
};

/// The simulation the commands run in, and the script link that knows what their quests still run.
struct QuestDebugTarget<'a> {
    sim: &'a mut SimWorld,
    scripts: &'a ScriptLink,
}

impl DebugCommandTarget for QuestDebugTarget<'_> {
    fn run_command(&mut self, command: &DebugQuestCommand) -> Result<(), DebugCommandError> {
        self.sim.run_quest_debug(command)
    }

    fn held_by(&self, command: &DebugQuestCommand) -> Option<String> {
        let quest = self.sim.debug_quest(command.quest()?).ok()?;
        self.scripts.startup_hold(&quest, self.sim)
    }
}

/// Runs the commands of `slot` that are due this frame; the runner leaves the slot once it
/// finished. `world_shown` is whether the player can see the world.
pub(super) fn tick_quest_debug_runner(
    slot: &mut Option<DebugQuestRunner>,
    sim: &mut SimWorld,
    scripts: &ScriptLink,
    dt: f32,
    world_shown: bool,
) {
    let Some(mut runner) = slot.take() else {
        return;
    };
    let frame = DebugFrame {
        world_shown,
        paused: sim.pipboy_snapshot().model.open,
        dt,
    };
    runner.tick(&mut QuestDebugTarget { sim, scripts }, frame);
    *slot = (!runner.is_finished()).then_some(runner);
}
