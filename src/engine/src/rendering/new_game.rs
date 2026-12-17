//! The hand-off into a new game: what starts when the player begins to play.

use crate::sim::{NoScriptVariables, ScriptContext, ScriptVariables, SimWorld};

/// Quest debug commands separated by `;`, run once the new game began.
const QUESTS_VAR: &str = "OPENFO4_QUESTS";

/// Begins the new game once `pending` says it is due, then clears it. The caller asks every frame.
pub(super) fn begin_when_ready(pending: &mut bool, sim: &mut SimWorld) {
    if std::mem::take(pending) {
        begin_new_game(sim, &NoScriptVariables);
    }
}

/// Starts the start-game quests, then runs the `OPENFO4_QUESTS` commands. One call per new game.
fn begin_new_game(sim: &mut SimWorld, variables: &dyn ScriptVariables) {
    sim.begin_new_game(&ScriptContext { variables });
    match std::env::var(QUESTS_VAR) {
        Ok(script) => sim.run_quest_debug_script(&script),
        Err(std::env::VarError::NotPresent) => {}
        Err(error) => tracing::warn!("{QUESTS_VAR} ignored: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use super::*;
    use crate::assets::db::quests::{Quest, QuestCatalog, QuestStage};
    use crate::sim::{EyeHeights, PlayerMovement, QuestNotice, RefTypes, WorldClock};

    const START_GAME_ENABLED: u32 = 0x1;
    const STARTUP: u32 = 0x2;
    const QUEST: &str = "000801:Test.esm";

    fn start_game_sim() -> SimWorld {
        let stage = QuestStage {
            index: 5,
            flags: STARTUP,
            log_entries: Vec::new(),
        };
        let quest = Quest {
            form_key: QUEST.to_owned(),
            editor_id: None,
            name: None,
            priority: 0,
            quest_type: None,
            flags: START_GAME_ENABLED,
            event: None,
            text_globals: Vec::new(),
            stages: BTreeMap::from([(5, stage)]),
            objectives: BTreeMap::new(),
            aliases: BTreeMap::new(),
            dialogue_conditions: Vec::new(),
            event_conditions: Vec::new(),
        };
        let catalog = QuestCatalog {
            quests: [(QUEST.to_owned(), quest)].into_iter().collect(),
            ..QuestCatalog::default()
        };
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        sim.install_quests(Arc::new(catalog), RefTypes::default());
        sim
    }

    fn started_count(sim: &mut SimWorld) -> usize {
        sim.drain_quest_notices()
            .into_iter()
            .filter(|notice| matches!(notice, QuestNotice::Started { .. }))
            .count()
    }

    #[test]
    fn the_new_game_starts_once_across_two_updates() {
        let mut sim = start_game_sim();
        let mut pending = true;

        begin_when_ready(&mut pending, &mut sim);
        begin_when_ready(&mut pending, &mut sim);

        assert!(!pending);
        assert_eq!(started_count(&mut sim), 1);
    }

    #[test]
    fn nothing_starts_while_the_new_game_is_not_pending() {
        let mut sim = start_game_sim();
        let mut pending = false;

        begin_when_ready(&mut pending, &mut sim);

        assert_eq!(started_count(&mut sim), 0);
    }
}
