//! The first quest of the game, MQ102 "Out of Time", started the way a script's `SetStage(0)`
//! starts it (a trigger volume's script does that), on the converted installation after a new game:
//! it must run with every required alias filled. Min00, which MQ102's script starts at stage 55,
//! must start after it.
//!
//! Run with `cargo test --lib sim::quests::tests::real_first_quest -- --ignored --nocapture`.

use super::real_install::RealWorld;
use crate::assets::db::quests::{AliasFill, Quest};
use crate::sim::quests::fill::DataFiller;
use crate::sim::quests::keys::QuestKey;
use crate::sim::quests::rules;
use crate::sim::quests::{QuestSystem, ScriptContext};

const MQ102: &str = "MQ102";
const MIN00: &str = "Min00";

/// `CodsworthHolotape`, MQ102's forced alias on a reference that starts disabled.
const CODSWORTH_HOLOTAPE_ALIAS: u32 = 47;

fn after_new_game(real: &RealWorld) -> QuestSystem {
    let mut system = QuestSystem::with_filler(Box::new(DataFiller));
    system.install(real.catalog.clone());
    system.begin_new_game(&real.inputs(), &ScriptContext::without_scripts());
    system
}

fn quest_key(system: &QuestSystem, editor_id: &str) -> QuestKey {
    system
        .quest_by_editor_id(editor_id)
        .unwrap_or_else(|| panic!("the catalog has no quest {editor_id}"))
}

fn quest<'a>(real: &'a RealWorld, key: &QuestKey) -> &'a Quest {
    real.catalog.quest(key.as_str()).unwrap()
}

/// The required aliases of `key` that hold nothing.
fn unfilled_required_aliases(
    real: &RealWorld,
    system: &QuestSystem,
    key: &QuestKey,
) -> Vec<String> {
    let state = &system.states[key];
    quest(real, key)
        .aliases
        .values()
        .filter(|alias| !alias.is_optional() && !state.aliases.contains_key(&alias.alias_id))
        .map(|alias| format!("{} {:?} ({:?})", alias.alias_id, alias.name, alias.fill))
        .collect()
}

fn assert_runs_with_every_required_alias_filled(
    real: &RealWorld,
    system: &QuestSystem,
    key: &QuestKey,
) {
    assert!(system.states[key].is_running(), "{key} does not run");
    let unfilled = unfilled_required_aliases(real, system, key);
    assert!(
        unfilled.is_empty(),
        "{key} runs with required aliases unfilled: {unfilled:#?}"
    );
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn setting_stage_0_of_mq102_starts_it_with_every_required_alias_filled() {
    let real = RealWorld::load();
    let mut system = after_new_game(&real);
    let key = quest_key(&system, MQ102);
    assert!(!system.states[&key].is_running(), "MQ102 ran before");

    system
        .set_stage(&key, 0, &real.inputs(), &ScriptContext::without_scripts())
        .unwrap_or_else(|error| panic!("SetStage(0) on MQ102: {error}"));

    assert_runs_with_every_required_alias_filled(&real, &system, &key);
    assert!(system.states[&key].stages_done.contains(&0));
    println!(
        "MQ102: {} aliases, {} filled, optional left empty: {:?}",
        quest(&real, &key).aliases.len(),
        system.states[&key].aliases.len(),
        system.states[&key]
            .unfilled_optional
            .keys()
            .collect::<Vec<_>>()
    );
}

/// The one alias MQ102 starts with only because forced aliases are not checked for state: its
/// reference starts disabled and the alias lacks Allow Disabled. If the rule is ever turned on,
/// this test names the alias that then blocks the first quest.
#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn mq102_alias_47_fills_only_because_forced_aliases_are_not_checked_for_state() {
    let real = RealWorld::load();
    let mut system = after_new_game(&real);
    let key = quest_key(&system, MQ102);
    let alias = quest(&real, &key)
        .aliases
        .get(&CODSWORTH_HOLOTAPE_ALIAS)
        .expect("MQ102 has alias 47");
    let AliasFill::Forced { reference } = &alias.fill else {
        panic!("alias 47 is no longer a forced alias: {:?}", alias.fill);
    };
    let placed = real
        .world
        .known_reference(reference)
        .expect("alias 47 names a placed reference");

    system
        .set_stage(&key, 0, &real.inputs(), &ScriptContext::without_scripts())
        .unwrap();

    assert!(
        placed.initially_hidden && !alias.allow_disabled(),
        "alias 47 no longer depends on the rule: hidden {}, Allow Disabled {}",
        placed.initially_hidden,
        alias.allow_disabled()
    );
    assert!(
        !rules::forced_fill_checks_state(),
        "forced aliases are checked for state now, which blocks MQ102 at alias 47"
    );
    assert!(
        system.states[&key]
            .aliases
            .contains_key(&CODSWORTH_HOLOTAPE_ALIAS),
        "alias 47 is empty"
    );
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn min00_starts_with_every_required_alias_filled_once_mq102_runs() {
    let real = RealWorld::load();
    let mut system = after_new_game(&real);
    let scripts = ScriptContext::without_scripts();
    let mq102 = quest_key(&system, MQ102);
    system
        .set_stage(&mq102, 0, &real.inputs(), &scripts)
        .unwrap();
    let min00 = quest_key(&system, MIN00);

    system
        .start(&min00, None, &real.inputs(), &scripts)
        .unwrap_or_else(|error| panic!("Min00.Start() with MQ102 running: {error}"));

    assert_runs_with_every_required_alias_filled(&real, &system, &min00);
}
