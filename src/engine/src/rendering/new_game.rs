//! The hand-off into a new game: what starts when the player begins to play.

use super::script_link::{ScriptLink, VmVariables};
use crate::papyrus::ScriptVm;
use crate::sim::{DebugQuestRunner, NoScriptVariables, ScriptContext, ScriptVariables, SimWorld};

/// Quest debug commands separated by `;`, run from the frame the new game began.
const QUESTS_VAR: &str = "OPENFO4_QUESTS";

/// Begins the new game once `pending` says it is due and the quest and alias scripts are in
/// place, which is the quest system's first moment to read their variables, and tells the
/// scripts, which hold what the engine raises until the begin's own events are translated. With
/// scripts off nothing waits. The caller asks every frame. Returns the `OPENFO4_QUESTS` script
/// to run, which the caller ticks from the same frame on.
pub(super) fn begin_when_ready(
    pending: &mut bool,
    scripts: &mut ScriptLink,
    vm: Option<&ScriptVm>,
    sim: &mut SimWorld,
) -> Option<DebugQuestRunner> {
    if !*pending || !scripts.quests_ready() {
        return None;
    }
    *pending = false;
    tracing::info!("new game begins");
    scripts.before_new_game(sim);
    match vm {
        Some(vm) => begin_new_game(sim, &VmVariables(vm)),
        None => begin_new_game(sim, &NoScriptVariables),
    }
    if let Err(error) = scripts.new_game_began() {
        tracing::error!("new game: {error}");
    }
    debug_runner(std::env::var(QUESTS_VAR))
}

/// Starts the start-game quests. One call per new game. The catalog was installed at startup and
/// the scripts of its quests and aliases attached, so the conditions of the quests read their
/// variables through `variables`.
fn begin_new_game(sim: &mut SimWorld, variables: &dyn ScriptVariables) {
    sim.begin_new_game(&ScriptContext { variables });
}

fn debug_runner(script: Result<String, std::env::VarError>) -> Option<DebugQuestRunner> {
    match script {
        Ok(script) => Some(DebugQuestRunner::new(&script)),
        Err(std::env::VarError::NotPresent) => None,
        Err(error) => {
            tracing::warn!("{QUESTS_VAR} ignored: {error}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_in_the_variable_gives_a_runner_and_none_or_unreadable_gives_none() {
        assert!(debug_runner(Ok("start MQ102".into())).is_some());
        assert!(debug_runner(Err(std::env::VarError::NotPresent)).is_none());
        assert!(debug_runner(Err(std::env::VarError::NotUnicode("x".into()))).is_none());
    }
}
