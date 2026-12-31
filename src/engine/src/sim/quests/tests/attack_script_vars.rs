//! What the quest system asks the script side for, when, and what it does without an answer.

use std::cell::RefCell;

use crate::assets::db::conditions::{Comparand, CompareOp, Condition};
use crate::conditions::test_support::{condition, or, text_param, with_params};
use crate::sim::quests::QuestSystem;
use crate::sim::quests::events::QuestEvent;
use crate::sim::quests::keys::{QuestKey, RefKey};
use crate::sim::quests::script_vars::ScriptVariables;
use crate::sim::quests::test_support::*;

/// `GetVMScriptVariable` in the data.
const GET_VM_SCRIPT_VARIABLE: u16 = 660;
/// The condition's run-on value for "the reference the condition names".
const RUN_ON_REFERENCE: u8 = 2;

/// Answers every question with `answer` and keeps each question asked.
struct AskedVariables {
    answer: Option<f32>,
    quest_questions: RefCell<Vec<(String, String)>>,
    reference_questions: RefCell<Vec<(String, String, String)>>,
}

impl AskedVariables {
    fn answering(answer: Option<f32>) -> Self {
        Self {
            answer,
            quest_questions: RefCell::default(),
            reference_questions: RefCell::default(),
        }
    }
}

impl ScriptVariables for AskedVariables {
    fn quest_variable(&self, quest: &QuestKey, variable: &str) -> Option<f32> {
        self.quest_questions
            .borrow_mut()
            .push((quest.as_str().to_owned(), variable.to_owned()));
        self.answer
    }

    fn reference_variable(&self, reference: &RefKey, script: &str, variable: &str) -> Option<f32> {
        self.reference_questions.borrow_mut().push((
            reference.as_str().to_owned(),
            script.to_owned(),
            variable.to_owned(),
        ));
        self.answer
    }
}

/// `GetVMScriptVariable script variable == value`, run on `reference`.
fn script_variable_is(reference: &str, script: &str, variable: &str, value: f32) -> Condition {
    Condition {
        run_on: RUN_ON_REFERENCE,
        reference: Some(reference.to_owned()),
        ..with_params(
            condition(
                GET_VM_SCRIPT_VARIABLE,
                CompareOp::Equal,
                Comparand::Value(value),
            ),
            text_param(script),
            text_param(variable),
        )
    }
}

fn stage_set(quest: &str, stage: u16, entries: &[u32]) -> QuestEvent {
    QuestEvent::StageSet {
        quest: qk(quest),
        stage,
        entries: entries.to_vec(),
        startup: false,
    }
}

#[test]
fn a_quest_variable_is_asked_of_the_quest_the_condition_names_with_the_variable_as_written() {
    let record = with_stage(
        quest(Q1, 0),
        10,
        0,
        vec![entry(0, 0, vec![quest_variable_is(Q2, "::Step_var", 1.0)])],
    );
    let mut harness = Harness::plain(vec![record, quest(Q2, 0)]);
    harness.start(Q1).unwrap();
    harness.settle();
    let variables = AskedVariables::answering(Some(1.0));

    harness
        .run_with(&variables, |system, world, scripts| {
            system.set_stage(&qk(Q1), 10, world, scripts)
        })
        .unwrap();

    assert_eq!(
        variables.quest_questions.into_inner(),
        [(Q2.to_owned(), "::Step_var".to_owned())]
    );
    assert_eq!(harness.events(), [stage_set(Q1, 10, &[0])]);
}

#[test]
fn a_script_variable_is_asked_of_the_reference_with_the_script_and_variable_the_data_names() {
    let record = with_stage(
        quest(Q1, 0),
        10,
        0,
        vec![entry(
            0,
            0,
            vec![script_variable_is(R1, "workshopscript", "::Owned_var", 1.0)],
        )],
    );
    let mut harness = Harness::plain(vec![record]);
    harness.start(Q1).unwrap();
    harness.settle();
    let variables = AskedVariables::answering(Some(1.0));

    harness
        .run_with(&variables, |system, world, scripts| {
            system.set_stage(&qk(Q1), 10, world, scripts)
        })
        .unwrap();

    assert_eq!(
        variables.reference_questions.into_inner(),
        [(
            R1.to_owned(),
            "workshopscript".to_owned(),
            "::Owned_var".to_owned()
        )]
    );
    assert_eq!(harness.events(), [stage_set(Q1, 10, &[0])]);
}

#[test]
fn an_unanswered_variable_fails_only_its_own_condition_so_a_passing_or_sibling_passes_the_entry() {
    let record = with_stage(
        quest(Q1, 0),
        10,
        0,
        vec![entry(
            0,
            0,
            vec![
                or(quest_variable_is(Q1, "::step_var", 1.0)),
                stage_done_is(Q1, 10, true),
            ],
        )],
    );
    let mut harness = Harness::plain(vec![record]);
    harness.start(Q1).unwrap();
    harness.settle();

    harness.set_stage(Q1, 10).unwrap();

    assert_eq!(harness.events(), [stage_set(Q1, 10, &[0])]);
}

#[test]
fn an_unanswered_variable_never_passes_a_not_equal_comparison() {
    let mut unequal = quest_variable_is(Q1, "::step_var", 1.0);
    unequal.op = CompareOp::NotEqual;
    let record = with_stage(quest(Q1, 0), 10, 0, vec![entry(0, 0, vec![unequal])]);
    let mut harness = Harness::plain(vec![record]);
    harness.start(Q1).unwrap();
    harness.settle();

    harness.set_stage(Q1, 10).unwrap();

    assert_eq!(harness.events(), [stage_set(Q1, 10, &[])]);
    assert!(
        harness
            .system
            .unanswered_entries()
            .contains_key(&(qk(Q1), 10, 0))
    );
}

#[test]
fn installing_asks_nothing_and_the_new_game_is_the_first_question() {
    let record = with_stage(
        quest(Q1, START_GAME_ENABLED),
        5,
        STARTUP,
        vec![entry(0, 0, vec![quest_variable_is(Q1, "::ready_var", 1.0)])],
    );
    let mut harness = Harness::plain(vec![]);
    let variables = AskedVariables::answering(Some(1.0));

    harness.system.install(catalog(vec![record]));
    let after_install = harness.events();
    let asked_at_install = variables.quest_questions.borrow().len();
    harness.run_with(&variables, QuestSystem::begin_new_game);

    assert_eq!(after_install, []);
    assert_eq!(asked_at_install, 0);
    assert_eq!(
        variables.quest_questions.into_inner(),
        [(Q1.to_owned(), "::ready_var".to_owned())]
    );
    assert_eq!(
        harness.events(),
        [
            QuestEvent::Started {
                quest: qk(Q1),
                story: None
            },
            startup_stage_set(Q1, 5, &[0]),
        ]
    );
}

#[test]
fn a_shutdown_stage_asks_with_the_context_the_stop_was_given() {
    let record = with_stage(
        quest(Q1, 0),
        90,
        SHUTDOWN,
        vec![entry(0, 0, vec![quest_variable_is(Q1, "::done_var", 1.0)])],
    );
    let mut harness = Harness::plain(vec![record]);
    harness.start(Q1).unwrap();
    harness.settle();
    let variables = AskedVariables::answering(Some(1.0));

    harness
        .run_with(&variables, |system, world, scripts| {
            system.stop(&qk(Q1), world, scripts)
        })
        .unwrap();

    assert_eq!(variables.quest_questions.into_inner().len(), 1);
    assert_eq!(
        harness.events(),
        [
            stage_set(Q1, 90, &[0]),
            QuestEvent::Stopped { quest: qk(Q1) },
        ]
    );
}

#[test]
fn a_function_without_an_evaluator_is_left_out_and_recorded_with_its_id() {
    let unsupported = condition(9_999, CompareOp::Equal, Comparand::Value(1.0));
    let record = with_stage(quest(Q1, 0), 10, 0, vec![entry(3, 0, vec![unsupported])]);
    let mut harness = Harness::plain(vec![record]);
    harness.start(Q1).unwrap();
    harness.settle();

    harness.set_stage(Q1, 10).unwrap();

    assert_eq!(harness.events(), [stage_set(Q1, 10, &[])]);
    assert_eq!(
        harness
            .system
            .unanswered_entries()
            .get(&(qk(Q1), 10, 3))
            .map(ToString::to_string),
        Some("condition function 9999 is not supported".to_owned())
    );
}
