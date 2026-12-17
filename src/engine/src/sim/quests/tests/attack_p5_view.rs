//! What the player sees of the quests and the debug switches, attacked on edge cases: text
//! tokens, the Pip-Boy list, the compass targets, the command script and the state dump.

use std::collections::HashMap;

use crate::assets::db::globals::GlobalTable;
use crate::assets::db::quest_world::{PlacedReferenceRow, QuestWorldRows};
use crate::assets::db::quests::{AliasFill, ObjectiveTarget, Quest};
use crate::bethesda_space::position_to_engine;
use crate::sim::globals::GlobalStore;
use crate::sim::pipboy::PipBoyAction;
use crate::sim::pipboy::quests::{Quest as PipBoyQuest, QuestId, QuestStatus};
use crate::sim::quests::test_support::*;
use crate::sim::quests::text::{TokenValues, format_global, resolve_tokens};
use crate::sim::quests::{
    AliasKind, DebugCommandError, DebugQuestCommand, QuestNotice, RefKey, RefTypes, ScriptContext,
    WorldFacts,
};
use crate::sim::{EyeHeights, PlayerMovement, SimCommand, SimWorld, WorldClock};

const EDITOR_ID: &str = "NamedQuest";
const POSITION_R1: [f64; 3] = [100.0, 200.0, 300.0];
const POSITION_R2: [f64; 3] = [-50.0, 60.0, 70.0];

fn target(row_id: i64, alias: u32) -> ObjectiveTarget {
    ObjectiveTarget {
        row_id,
        alias,
        flags: 0,
        keyword: None,
        conditions: Vec::new(),
    }
}

fn forced(reference: &str) -> AliasFill {
    AliasFill::Forced {
        reference: reference.into(),
    }
}

/// A named quest with objective 1 (text "Search"), aliases 1 and 2 forced to R1 and R2, and the
/// targets of objective 1 as given.
fn quest_with_targets(targets: Vec<ObjectiveTarget>) -> Quest {
    let mut record = with_alias(
        with_alias(
            with_objectives(quest(Q1, 0), &[1]),
            1,
            AliasKind::Reference,
            0,
            forced(R1),
        ),
        2,
        AliasKind::Reference,
        0,
        forced(R2),
    );
    record.editor_id = Some(EDITOR_ID.into());
    record.name = Some("Named".into());
    let objective = record.objectives.get_mut(&1).unwrap();
    objective.text = Some("Search".into());
    objective.targets = targets;
    record
}

fn row(form_key: &str, position: [f64; 3]) -> PlacedReferenceRow {
    PlacedReferenceRow {
        form_key: form_key.into(),
        base: "000C01:Test.esm".into(),
        cell: None,
        persistent: true,
        initially_hidden: false,
        record_flags: Some(0),
        position: Some(position),
    }
}

fn sim_with(quests: Vec<Quest>) -> SimWorld {
    let mut sim = SimWorld::new(
        PlayerMovement::default(),
        EyeHeights::default(),
        WorldClock::fixture(),
    );
    let catalog = catalog(quests);
    let rows = QuestWorldRows {
        references: vec![row(R1, POSITION_R1), row(R2, POSITION_R2)],
        ..QuestWorldRows::default()
    };
    sim.install_globals(GlobalStore::new(GlobalTable {
        values: HashMap::from([(COUNTER.to_owned(), 3.0)]),
        form_keys: HashMap::from([("TestCounter".to_owned(), COUNTER.to_owned())]),
        ..GlobalTable::default()
    }));
    sim.install_world_facts(WorldFacts::build(&rows, &catalog));
    sim.install_quests(catalog, RefTypes::default());
    sim
}

fn scripts() -> ScriptContext<'static> {
    ScriptContext::without_scripts()
}

fn start_and_show(sim: &mut SimWorld) {
    sim.quest_start(&qk(Q1), &scripts()).unwrap();
    sim.quest_set_objective_displayed(&qk(Q1), 1, true, false)
        .unwrap();
}

fn pipboy_quests(sim: &mut SimWorld) -> Vec<PipBoyQuest> {
    sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
    sim.pipboy_snapshot().model.quests.clone()
}

struct Fixed;

impl TokenValues for Fixed {
    fn global(&self, name: &str) -> Option<String> {
        (name == "Count").then(|| "3".to_owned())
    }

    fn alias(&self, _name: &str) -> Option<String> {
        None
    }
}

#[test]
fn a_stray_angle_bracket_before_a_token_does_not_hide_the_token() {
    let resolved = resolve_tokens("health < 5 and <Global=Count> left", &Fixed);

    assert_eq!(resolved.text, "health < 5 and 3 left");
}

#[test]
fn a_whole_global_that_is_negative_zero_reads_as_zero() {
    assert_eq!(format_global(-0.0), "0");
}

#[test]
fn an_alias_token_never_shows_the_message_form_key_the_data_stores_as_display_name() {
    let mut record = quest_with_targets(Vec::new());
    record.objectives.get_mut(&1).unwrap().text = Some("Search <Alias=Boss>".into());
    let alias = record.aliases.get_mut(&1).unwrap();
    alias.name = Some("Boss".into());
    alias.display_name = Some("01F68C:Fallout4.esm".into());
    let sim = sim_with(vec![record]);

    let text = sim.quest_objective_text(&qk(Q1), 1).unwrap();

    assert!(!text.contains("Fallout4.esm"), "form key shown: {text}");
}

#[test]
fn a_quest_that_never_started_is_not_visible_to_the_player_and_not_listed() {
    let mut sim = sim_with(vec![quest_with_targets(Vec::new())]);
    let _ = sim.quest_set_objective_displayed(&qk(Q1), 1, true, false);

    assert_eq!(pipboy_quests(&mut sim), []);
    assert!(
        !sim.quest_visible_to_player(&qk(Q1)),
        "the HUD would announce a quest the Pip-Boy does not list"
    );
}

#[test]
fn two_targets_of_one_objective_on_the_same_alias_give_one_mark() {
    let mut sim = sim_with(vec![quest_with_targets(vec![target(1, 1), target(2, 1)])]);
    start_and_show(&mut sim);

    let marks: Vec<_> = sim
        .quest_targets()
        .into_iter()
        .map(|mark| mark.reference)
        .collect();

    assert_eq!(marks, [RefKey::new(R1)]);
}

#[test]
fn an_objective_with_several_targets_marks_each_filled_alias_in_target_order() {
    let mut sim = sim_with(vec![quest_with_targets(vec![
        target(1, 9),
        target(2, 2),
        target(3, 1),
    ])]);
    start_and_show(&mut sim);

    let marks: Vec<_> = sim
        .quest_targets()
        .into_iter()
        .map(|mark| (mark.reference, mark.position))
        .collect();
    let listed = pipboy_quests(&mut sim);

    assert_eq!(
        marks,
        [
            (
                RefKey::new(R2),
                position_to_engine(
                    POSITION_R2[0] as f32,
                    POSITION_R2[1] as f32,
                    POSITION_R2[2] as f32
                )
            ),
            (
                RefKey::new(R1),
                position_to_engine(
                    POSITION_R1[0] as f32,
                    POSITION_R1[1] as f32,
                    POSITION_R1[2] as f32
                )
            ),
        ]
    );
    assert_eq!(listed[0].objectives[0].target, Some(marks[0].1));
}

#[test]
fn a_target_on_an_alias_the_quest_does_not_have_gives_no_mark() {
    let mut sim = sim_with(vec![quest_with_targets(vec![target(1, 77)])]);
    start_and_show(&mut sim);

    assert_eq!(sim.quest_targets(), []);
    assert_eq!(pipboy_quests(&mut sim)[0].objectives[0].target, None);
}

#[test]
fn a_hidden_or_failed_objective_has_no_mark_and_a_failed_quest_stays_listed_without_marks() {
    let mut record = quest_with_targets(vec![target(1, 1)]);
    record = with_stage(record, 10, 0, vec![entry(0, FAILS, vec![])]);
    let mut sim = sim_with(vec![record]);
    sim.quest_start(&qk(Q1), &scripts()).unwrap();
    assert_eq!(sim.quest_targets(), [], "an objective never shown");
    sim.quest_set_objective_displayed(&qk(Q1), 1, true, false)
        .unwrap();
    assert_eq!(sim.quest_targets().len(), 1);

    sim.quest_set_current_stage_id(&qk(Q1), 10, &scripts())
        .unwrap();

    let listed = pipboy_quests(&mut sim);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].status, QuestStatus::Completed);
    assert_eq!(sim.quest_targets(), []);
}

#[test]
fn toggling_a_quest_the_list_does_not_hold_changes_nothing_and_does_not_panic() {
    let mut sim = sim_with(vec![quest_with_targets(Vec::new())]);
    start_and_show(&mut sim);

    sim.apply(SimCommand::PipBoy(PipBoyAction::ToggleQuestTracked(
        QuestId(Q1.to_owned()),
    )));
    pipboy_quests(&mut sim);
    sim.apply(SimCommand::PipBoy(PipBoyAction::ToggleQuestTracked(
        QuestId("no such quest".to_owned()),
    )));

    assert_eq!(sim.quest_is_active(&qk(Q1)), Ok(false));
}

#[test]
fn tracking_a_completed_quest_in_the_list_marks_it_active_and_the_list_agrees_on_reopen() {
    let mut sim = sim_with(vec![quest_with_targets(Vec::new())]);
    start_and_show(&mut sim);
    sim.quest_complete_quest(&qk(Q1), &scripts()).unwrap();
    pipboy_quests(&mut sim);

    sim.apply(SimCommand::PipBoy(PipBoyAction::ToggleQuestTracked(
        QuestId(Q1.to_owned()),
    )));

    assert_eq!(sim.quest_is_active(&qk(Q1)), Ok(true));
    assert!(pipboy_quests(&mut sim)[0].tracked);
}

fn start_game_sim() -> SimWorld {
    sim_with(vec![
        with_stage(quest(Q2, START_GAME_ENABLED), 5, STARTUP, vec![]),
        quest(Q3, 0),
    ])
}

#[test]
fn installing_the_quests_evaluates_nothing_and_a_second_new_game_call_announces_nothing_new() {
    let mut sim = start_game_sim();

    assert_eq!(sim.drain_quest_notices(), []);
    assert!(sim.quest_overview().all(|row| !row.state.running));

    sim.begin_new_game(&scripts());
    sim.begin_new_game(&scripts());

    let started: Vec<_> = sim
        .drain_quest_notices()
        .into_iter()
        .filter(|notice| matches!(notice, QuestNotice::Started { .. }))
        .collect();
    assert_eq!(started, [QuestNotice::Started { quest: qk(Q2) }]);
}

#[test]
fn the_debug_script_runs_the_good_commands_around_the_bad_ones() {
    let mut sim = sim_with(vec![quest_with_targets(Vec::new())]);

    sim.run_quest_debug_script(&format!(
        "start nope; setstage {EDITOR_ID} 99999999999; ;; frob; showobjective {EDITOR_ID}; \
         start\t{}",
        EDITOR_ID.to_ascii_uppercase()
    ));

    assert_eq!(sim.quest_is_running(&qk(Q1)), Ok(true));
}

#[test]
fn a_debug_command_for_an_unknown_quest_is_an_error_and_a_form_key_names_a_quest_too() {
    let mut sim = sim_with(vec![quest_with_targets(Vec::new())]);

    assert_eq!(
        sim.run_quest_debug(&DebugQuestCommand::Start("nope".into())),
        Err(DebugCommandError::UnknownQuest("nope".into()))
    );
    assert_eq!(
        sim.run_quest_debug(&DebugQuestCommand::Start(Q1.into())),
        Ok(())
    );
    assert_eq!(sim.quest_is_running(&qk(Q1)), Ok(true));
}

#[test]
fn a_debug_command_the_quest_system_refuses_is_reported_to_the_caller() {
    let mut sim = sim_with(vec![quest_with_targets(Vec::new())]);

    let result = sim.run_quest_debug(&DebugQuestCommand::ShowObjective {
        quest: EDITOR_ID.into(),
        objective: 70_000,
    });

    assert!(
        result.is_err(),
        "the panel cannot show a refusal it never gets"
    );
}

#[test]
fn the_dump_goes_to_a_path_with_spaces_and_lists_only_quests_with_progress() {
    let mut sim = sim_with(vec![quest_with_targets(Vec::new()), quest(Q2, 0)]);
    start_and_show(&mut sim);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("state file.json");

    sim.run_quest_debug(&DebugQuestCommand::Dump(path.clone()))
        .unwrap();

    let dump: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let quests = dump["quests"].as_array().unwrap();
    assert_eq!(quests.len(), 1);
    assert_eq!(quests[0]["form_key"], Q1);
    assert_eq!(quests[0]["running"], true);
    assert_eq!(quests[0]["objectives"][0]["displayed"], true);
}

#[test]
fn a_dump_into_a_missing_directory_is_an_error_naming_the_path() {
    let mut sim = sim_with(vec![quest_with_targets(Vec::new())]);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("missing").join("state.json");

    let error = sim
        .run_quest_debug(&DebugQuestCommand::Dump(path))
        .expect_err("the directory does not exist");

    assert!(matches!(error, DebugCommandError::DumpFailed { .. }));
    assert!(error.to_string().contains("state.json"));
}
