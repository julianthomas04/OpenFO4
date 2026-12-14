//! The hand-off into a new game: what starts when the player begins to play.

use crate::sim::{ScriptContext, SimWorld};

/// Quest debug commands separated by `;`, run once the new game began.
const QUESTS_VAR: &str = "OPENFO4_QUESTS";

/// Starts the start-game quests, then runs the `OPENFO4_QUESTS` commands. The caller guarantees
/// one call per new game. The catalog was installed at startup; the script side's attach pass
/// belongs between that and this call, and runs with no script machine here.
pub(super) fn begin_new_game(sim: &mut SimWorld) {
    sim.begin_new_game(&ScriptContext::without_scripts());
    match std::env::var(QUESTS_VAR) {
        Ok(script) => sim.run_quest_debug_script(&script),
        Err(std::env::VarError::NotPresent) => {}
        Err(error) => tracing::warn!("{QUESTS_VAR} ignored: {error}"),
    }
}
