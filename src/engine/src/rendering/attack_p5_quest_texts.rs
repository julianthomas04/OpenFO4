//! The words in front of the HUD quest lines, read from the installed game settings.

use super::quest_feedback::QuestTexts;
use crate::assets::db::test_support::installed_database;

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn every_game_setting_the_quest_lines_read_exists_in_the_installed_data() {
    let texts = QuestTexts::load(&installed_database());

    let loaded = format!("{texts:?}");

    assert!(
        !loaded.contains("None"),
        "a quest HUD setting is missing from the data: {loaded}"
    );
}
