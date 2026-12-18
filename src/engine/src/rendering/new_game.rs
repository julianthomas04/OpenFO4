//! The hand-off into a new game: what starts when the player begins to play.

use super::script_link::{ScriptLink, VmVariables};
use crate::papyrus::ScriptVm;
use crate::sim::{NoScriptVariables, ScriptContext, ScriptVariables, SimWorld};

/// Quest debug commands separated by `;`, run once the new game began.
const QUESTS_VAR: &str = "OPENFO4_QUESTS";

/// Begins the new game once `pending` says it is due and the quest and alias scripts are in
/// place, which is the quest system's first moment to read their variables. With scripts off
/// nothing waits. The caller asks every frame.
pub(super) fn begin_when_ready(
    pending: &mut bool,
    scripts: &ScriptLink,
    vm: Option<&ScriptVm>,
    sim: &mut SimWorld,
) {
    if !*pending || !scripts.quests_ready() {
        return;
    }
    *pending = false;
    tracing::info!("new game begins");
    match vm {
        Some(vm) => begin_new_game(sim, &VmVariables(vm)),
        None => begin_new_game(sim, &NoScriptVariables),
    }
}

/// Starts the start-game quests, then runs the `OPENFO4_QUESTS` commands. One call per new game.
/// The catalog was installed at startup and the scripts of its quests and aliases attached, so
/// the conditions of the quests read their variables through `variables`.
fn begin_new_game(sim: &mut SimWorld, variables: &dyn ScriptVariables) {
    sim.begin_new_game(&ScriptContext { variables });
    match std::env::var(QUESTS_VAR) {
        Ok(script) => sim.run_quest_debug_script(&script),
        Err(std::env::VarError::NotPresent) => {}
        Err(error) => tracing::warn!("{QUESTS_VAR} ignored: {error}"),
    }
}
