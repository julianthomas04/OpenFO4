//! Attacks on the subject functions and on run-on resolution: which question each function id
//! asks the context, what the comparison reads, who a condition runs on, and how unanswered
//! conditions combine in OR and AND blocks.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;

use super::test_support::{condition, number_param, or, record_param, text_param, with_params};
use super::{
    ConditionContext, ConditionError, Evaluation, GET_DEAD, GET_IN_CURRENT_LOCATION,
    GET_IN_FACTION, GET_IS_ID, GET_IS_RACE, GET_IS_SEX, GET_IS_VOICE_TYPE, GET_VM_SCRIPT_VARIABLE,
    HAS_KEYWORD, HAS_REF_TYPE, IS_LINKED_TO, LOCATION_HAS_KEYWORD, LOCATION_HAS_REF_TYPE,
    PLAYER_REF, RunOn, Subject, Unbound, evaluate_on,
};
use crate::assets::db::conditions::{Comparand, CompareOp, Condition, ConditionParam};

const REFERENCE: &str = "000901:Test.esm";
const OTHER_REFERENCE: &str = "000902:Test.esm";
const LOCATION: &str = "000A01:Test.esm";
const FORM: &str = "000B01:Test.esm";
const OTHER_FORM: &str = "000B02:Test.esm";
const FLAG_USES_ALIASES: u32 = 2;
const RUN_ON_REFERENCE: u8 = 2;
const RUN_ON_QUEST_ALIAS: u8 = 5;

/// A context that records each question and answers every yes or no question the same way.
struct Probe {
    calls: RefCell<Vec<String>>,
    answer: Option<bool>,
    female: Option<bool>,
    base: Option<String>,
}

impl Probe {
    fn answering(answer: Option<bool>) -> Self {
        Self {
            calls: RefCell::new(Vec::new()),
            answer,
            female: answer,
            base: None,
        }
    }

    fn ask(&self, call: String) -> Option<bool> {
        self.calls.borrow_mut().push(call);
        self.answer
    }

    fn calls(&self) -> Vec<String> {
        self.calls.borrow().clone()
    }
}

impl ConditionContext for Probe {
    fn game_hour(&self) -> f32 {
        0.0
    }
    fn global(&self, _key: &str) -> Option<f32> {
        None
    }
    fn quest_running(&self, _quest: &str) -> bool {
        false
    }
    fn quest_stage(&self, _quest: &str) -> i32 {
        0
    }
    fn stage_done(&self, _quest: &str, _stage: i32) -> bool {
        false
    }
    fn vm_quest_variable(&self, _quest: &str, _variable: &str) -> Option<f32> {
        None
    }
    fn is_first_person(&self) -> bool {
        true
    }
    fn has_silent_running_perk(&self) -> bool {
        false
    }
    fn is_in_interior(&self) -> Option<bool> {
        None
    }
    fn in_current_location(&self, location: &str) -> Option<bool> {
        self.ask(format!("in_current_location({location})"))
    }
    fn vm_script_variable(&self, reference: &str, script: &str, variable: &str) -> Option<f32> {
        self.calls.borrow_mut().push(format!(
            "vm_script_variable({reference},{script},{variable})"
        ));
        None
    }
    fn reference_base(&self, reference: &str) -> Option<Cow<'_, str>> {
        self.calls
            .borrow_mut()
            .push(format!("reference_base({reference})"));
        self.base.as_deref().map(Cow::Borrowed)
    }
    fn reference_has_ref_type(&self, reference: &str, ref_type: &str) -> Option<bool> {
        self.ask(format!("reference_has_ref_type({reference},{ref_type})"))
    }
    fn reference_linked_to(
        &self,
        reference: &str,
        target: &str,
        keyword: Option<&str>,
    ) -> Option<bool> {
        self.ask(format!(
            "reference_linked_to({reference},{target},{keyword:?})"
        ))
    }
    fn reference_dead(&self, reference: &str) -> Option<bool> {
        self.ask(format!("reference_dead({reference})"))
    }
    fn reference_has_keyword(&self, reference: &str, keyword: &str) -> Option<bool> {
        self.ask(format!("reference_has_keyword({reference},{keyword})"))
    }
    fn actor_in_faction(&self, reference: &str, faction: &str) -> Option<bool> {
        self.ask(format!("actor_in_faction({reference},{faction})"))
    }
    fn actor_has_voice_type(&self, reference: &str, voice_type: &str) -> Option<bool> {
        self.ask(format!("actor_has_voice_type({reference},{voice_type})"))
    }
    fn actor_is_race(&self, reference: &str, race: &str) -> Option<bool> {
        self.ask(format!("actor_is_race({reference},{race})"))
    }
    fn actor_is_female(&self, reference: &str) -> Option<bool> {
        self.calls
            .borrow_mut()
            .push(format!("actor_is_female({reference})"));
        self.female
    }
    fn location_has_keyword(&self, location: &str, keyword: &str) -> Option<bool> {
    fn reference_location_has_keyword(&self, reference: &str, keyword: &str) -> Option<bool> {
        self.ask(format!(
            "reference_location_has_keyword({reference},{keyword})"
        ))
    }
        self.ask(format!("location_has_keyword({location},{keyword})"))
    }
    fn location_has_ref_type(&self, location: &str, ref_type: &str) -> Option<bool> {
        self.ask(format!("location_has_ref_type({location},{ref_type})"))
    }
}

/// The subject, and the aliases by id.
struct Bound {
    subject: Option<Subject<'static>>,
    aliases: HashMap<u32, Subject<'static>>,
}

impl Bound {
    fn on(subject: Subject<'static>) -> Self {
        Self {
            subject: Some(subject),
            aliases: HashMap::new(),
        }
    }

    fn with_alias(mut self, alias: u32, held: Subject<'static>) -> Self {
        self.aliases.insert(alias, held);
        self
    }
}

impl RunOn for Bound {
    fn subject(&self) -> Option<Subject<'_>> {
        self.subject
    }

    fn alias(&self, alias_id: u32) -> Option<Subject<'_>> {
        self.aliases.get(&alias_id).copied()
    }
}

fn is_one(function: u16) -> Condition {
    condition(function, CompareOp::Equal, Comparand::Value(1.0))
}

fn with_param1(condition: Condition, param: ConditionParam) -> Condition {
    with_params(condition, param, ConditionParam::default())
}

fn run_on(condition: Condition, run_on: u8) -> Condition {
    Condition {
        run_on,
        ..condition
    }
}

fn unanswered_errors(evaluation: &Evaluation) -> Vec<&ConditionError> {
    evaluation
        .unanswered
        .iter()
        .map(|unanswered| &unanswered.error)
        .collect()
}

#[test]
fn the_function_ids_are_the_ones_of_mutagen_0_50_1() {
    // Read from `Mutagen.Bethesda.Fallout4` 0.50.1, `Condition.Function`.
    let ids = [
        (GET_DEAD, 46),
        (GET_IS_RACE, 69),
        (GET_IS_SEX, 70),
        (GET_IN_FACTION, 71),
        (GET_IS_ID, 72),
        (GET_IS_VOICE_TYPE, 426),
        (HAS_KEYWORD, 560),
        (HAS_REF_TYPE, 561),
        (LOCATION_HAS_KEYWORD, 562),
        (LOCATION_HAS_REF_TYPE, 563),
        (IS_LINKED_TO, 650),
        (GET_VM_SCRIPT_VARIABLE, 660),
    ];
    for (constant, id) in ids {
        assert_eq!(constant, id);
    }
}

#[test]
fn each_function_asks_the_context_the_question_its_name_says_with_its_parameters() {
    let on_reference = Subject::Reference(REFERENCE);
    let on_location = Subject::Location(LOCATION);
    let cases = [
        (
            on_reference,
            is_one(GET_DEAD),
            format!("reference_dead({REFERENCE})"),
        ),
        (
            on_reference,
            with_param1(is_one(GET_IS_RACE), record_param(FORM)),
            format!("actor_is_race({REFERENCE},{FORM})"),
        ),
        (
            on_reference,
            with_param1(is_one(GET_IS_SEX), number_param(1)),
            format!("actor_is_female({REFERENCE})"),
        ),
        (
            on_reference,
            with_param1(is_one(GET_IN_FACTION), record_param(FORM)),
            format!("actor_in_faction({REFERENCE},{FORM})"),
        ),
        (
            on_reference,
            with_param1(is_one(GET_IS_ID), record_param(FORM)),
            format!("reference_base({REFERENCE})"),
        ),
        (
            on_reference,
            with_param1(is_one(GET_IS_VOICE_TYPE), record_param(FORM)),
            format!("actor_has_voice_type({REFERENCE},{FORM})"),
        ),
        (
            on_reference,
            with_param1(is_one(HAS_KEYWORD), record_param(FORM)),
            format!("reference_has_keyword({REFERENCE},{FORM})"),
        ),
        (
            on_reference,
            with_param1(is_one(HAS_REF_TYPE), record_param(FORM)),
            format!("reference_has_ref_type({REFERENCE},{FORM})"),
        ),
        (
            on_location,
            with_param1(is_one(LOCATION_HAS_KEYWORD), record_param(FORM)),
            format!("location_has_keyword({LOCATION},{FORM})"),
        ),
        (
            on_location,
            with_param1(is_one(LOCATION_HAS_REF_TYPE), record_param(FORM)),
            format!("location_has_ref_type({LOCATION},{FORM})"),
        ),
        (
            on_reference,
            with_params(
                is_one(IS_LINKED_TO),
                record_param(OTHER_REFERENCE),
                record_param(OTHER_FORM),
            ),
            format!("reference_linked_to({REFERENCE},{OTHER_REFERENCE},Some(\"{OTHER_FORM}\"))"),
        ),
        (
            on_reference,
            with_params(
                is_one(GET_VM_SCRIPT_VARIABLE),
                text_param("someScript"),
                text_param("::someVar_var"),
            ),
            format!("vm_script_variable({REFERENCE},someScript,::someVar_var)"),
        ),
    ];
    for (subject, condition, expected) in cases {
        let probe = Probe::answering(Some(true));

        evaluate_on(&[condition], &probe, &Bound::on(subject));

        assert_eq!(probe.calls(), [expected]);
    }
}

#[test]
fn a_yes_or_no_function_reads_one_for_yes_and_zero_for_no() {
    let passes = |answer: bool, expected: f32, op: CompareOp| {
        let probe = Probe::answering(Some(answer));
        let dead = condition(GET_DEAD, op, Comparand::Value(expected));
        evaluate_on(&[dead], &probe, &Bound::on(Subject::Reference(REFERENCE))).passed
    };

    assert!(passes(true, 1.0, CompareOp::Equal));
    assert!(!passes(false, 1.0, CompareOp::Equal));
    assert!(passes(false, 0.0, CompareOp::Equal));
    assert!(passes(false, 1.0, CompareOp::NotEqual));
    assert!(passes(true, 0.0, CompareOp::Greater));
    assert!(passes(false, 1.0, CompareOp::Less));
}

#[test]
fn get_is_id_compares_the_base_the_context_reports_with_the_record_parameter() {
    let probe = Probe {
        base: Some(FORM.to_owned()),
        ..Probe::answering(None)
    };
    let asks = |base: &str| {
        let is_id = with_param1(is_one(GET_IS_ID), record_param(base));
        evaluate_on(&[is_id], &probe, &Bound::on(Subject::Reference(REFERENCE))).passed
    };

    assert!(asks(FORM));
    assert!(!asks(OTHER_FORM));
}

#[test]
fn get_is_sex_reads_zero_as_male_and_one_as_female() {
    let passes = |female: bool, sex: i64| {
        let probe = Probe {
            female: Some(female),
            ..Probe::answering(None)
        };
        let is_sex = with_param1(is_one(GET_IS_SEX), number_param(sex));
        evaluate_on(&[is_sex], &probe, &Bound::on(Subject::Reference(REFERENCE))).passed
    };

    assert!(passes(true, 1));
    assert!(!passes(true, 0));
    assert!(passes(false, 0));
    assert!(!passes(false, 1));
}

#[test]
fn get_is_sex_with_a_value_that_is_neither_sex_is_unanswered_not_read_as_male() {
    let probe = Probe {
        female: Some(false),
        ..Probe::answering(None)
    };
    let is_sex = with_param1(is_one(GET_IS_SEX), number_param(2));

    let evaluation = evaluate_on(&[is_sex], &probe, &Bound::on(Subject::Reference(REFERENCE)));

    assert!(!evaluation.passed);
    assert_eq!(evaluation.unanswered.len(), 1);
}

#[test]
fn a_condition_with_no_run_on_binding_runs_on_the_player() {
    let probe = Probe::answering(Some(true));

    evaluate_on(&[is_one(GET_DEAD)], &probe, &Unbound);

    assert_eq!(probe.calls(), [format!("reference_dead({PLAYER_REF})")]);
}

#[test]
fn a_reference_run_on_reads_the_reference_column_not_the_subject() {
    let probe = Probe::answering(Some(true));
    let on_column = Condition {
        reference: Some(OTHER_REFERENCE.to_owned()),
        ..run_on(is_one(GET_DEAD), RUN_ON_REFERENCE)
    };

    evaluate_on(
        &[on_column],
        &probe,
        &Bound::on(Subject::Reference(REFERENCE)),
    );

    assert_eq!(
        probe.calls(),
        [format!("reference_dead({OTHER_REFERENCE})")]
    );
}

#[test]
fn a_run_on_the_bindings_cannot_resolve_is_unanswered_and_asks_nothing() {
    let probe = Probe::answering(Some(true));
    let bound = Bound::on(Subject::Reference(REFERENCE)).with_alias(3, Subject::Reference(FORM));
    let unresolved = [
        // a reference run-on with no reference column
        run_on(is_one(GET_DEAD), RUN_ON_REFERENCE),
        // Target, LinkedReference, PackageData, EventData
        run_on(is_one(GET_DEAD), 1),
        run_on(is_one(GET_DEAD), 4),
        run_on(is_one(GET_DEAD), 6),
        run_on(is_one(GET_DEAD), 7),
        // an alias the quest does not hold, none named, and a negative one
        Condition {
            param3: Some(9),
            ..run_on(is_one(GET_DEAD), RUN_ON_QUEST_ALIAS)
        },
        run_on(is_one(GET_DEAD), RUN_ON_QUEST_ALIAS),
        Condition {
            param3: Some(-1),
            ..run_on(is_one(GET_DEAD), RUN_ON_QUEST_ALIAS)
        },
    ];

    for condition in unresolved {
        let evaluation = evaluate_on(&[condition], &probe, &bound);

        assert!(!evaluation.passed);
        assert!(matches!(
            unanswered_errors(&evaluation)[..],
            [ConditionError::NoSubject {
                function: GET_DEAD,
                ..
            }]
        ));
    }
    assert_eq!(probe.calls(), Vec::<String>::new());
}

#[test]
fn a_quest_alias_run_on_reads_the_alias_named_by_the_third_parameter() {
    let probe = Probe::answering(Some(true));
    let bound = Bound::on(Subject::Reference(REFERENCE))
        .with_alias(0, Subject::Reference(OTHER_REFERENCE))
        .with_alias(3, Subject::Reference(FORM));
    let on_alias = |alias| Condition {
        param3: Some(alias),
        ..run_on(is_one(GET_DEAD), RUN_ON_QUEST_ALIAS)
    };

    evaluate_on(&[on_alias(3), on_alias(0)], &probe, &bound);

    assert_eq!(
        probe.calls(),
        [
            format!("reference_dead({FORM})"),
            format!("reference_dead({OTHER_REFERENCE})")
        ]
    );
}

#[test]
fn a_function_about_a_reference_on_a_location_is_unanswered() {
    let probe = Probe::answering(Some(true));
    let dead_on_location = evaluate_on(
        &[is_one(GET_DEAD)],
        &probe,
        &Bound::on(Subject::Location(LOCATION)),
    );
    let keyword_on_reference = evaluate_on(

    assert!(!dead_on_location.passed);
    assert!(matches!(
        unanswered_errors(&dead_on_location)[..],
        [ConditionError::NoSubject { .. }]
    ));
    assert_eq!(probe.calls(), Vec::<String>::new());
}

#[test]
fn a_location_keyword_on_a_reference_asks_the_location_the_reference_is_in() {
    let probe = Probe::answering(Some(true));
        &[with_param1(
            is_one(LOCATION_HAS_KEYWORD),
            record_param(FORM),
        )],
        &probe,
        &Bound::on(Subject::Reference(REFERENCE)),
    );

    assert!(keyword_on_reference.passed);
    assert_eq!(
        probe.calls(),
        [format!(
            "reference_location_has_keyword({REFERENCE},{FORM})"
        )]
    );
}

#[test]
fn a_parameter_that_uses_aliases_names_the_alias_the_quest_holds() {
    let probe = Probe::answering(Some(true));
    let bound = Bound::on(Subject::Reference(REFERENCE)).with_alias(4, Subject::Reference(FORM));
    let linked = Condition {
        flags: FLAG_USES_ALIASES,
        ..with_param1(is_one(IS_LINKED_TO), number_param(4))
    };

    evaluate_on(&[linked], &probe, &bound);

    assert_eq!(
        probe.calls(),
        [format!("reference_linked_to({REFERENCE},{FORM},None)")]
    );
}

#[test]
fn a_parameter_without_the_alias_flag_is_a_record_even_when_it_holds_a_number() {
    let probe = Probe::answering(Some(true));
    let bound = Bound::on(Subject::Reference(REFERENCE)).with_alias(4, Subject::Reference(FORM));
    let both = ConditionParam {
        num: Some(4),
        record: Some(OTHER_FORM.to_owned()),
        ..ConditionParam::default()
    };

    evaluate_on(&[with_param1(is_one(IS_LINKED_TO), both)], &probe, &bound);

    assert_eq!(
        probe.calls(),
        [format!(
            "reference_linked_to({REFERENCE},{OTHER_FORM},None)"
        )]
    );
}

#[test]
fn an_alias_parameter_naming_an_empty_alias_is_unanswered_by_that_alias() {
    let probe = Probe::answering(Some(true));
    let linked = Condition {
        flags: FLAG_USES_ALIASES,
        ..with_param1(is_one(IS_LINKED_TO), number_param(4))
    };

    let evaluation = evaluate_on(&[linked], &probe, &Bound::on(Subject::Reference(REFERENCE)));

    assert_eq!(
        unanswered_errors(&evaluation),
        [&ConditionError::EmptyAlias {
            function: IS_LINKED_TO,
            alias: 4
        }]
    );
    assert_eq!(probe.calls(), Vec::<String>::new());
}

#[test]
fn a_player_place_function_run_on_an_alias_that_holds_nothing_is_not_read_on_the_player() {
    let probe = Probe::answering(Some(true));
    let in_location = Condition {
        param3: Some(7),
        ..run_on(
            with_param1(is_one(GET_IN_CURRENT_LOCATION), record_param(LOCATION)),
            RUN_ON_QUEST_ALIAS,
        )
    };

    let evaluation = evaluate_on(
        &[in_location],
        &probe,
        &Bound::on(Subject::Reference(REFERENCE)),
    );

    assert!(!evaluation.passed);
    assert_eq!(probe.calls(), Vec::<String>::new());
}

/// A condition the probe answers true.
fn yes() -> Condition {
    with_param1(is_one(HAS_KEYWORD), record_param(FORM))
}

/// A condition the probe answers false.
fn no() -> Condition {
    with_param1(
        condition(HAS_KEYWORD, CompareOp::Equal, Comparand::Value(0.0)),
        record_param(FORM),
    )
}

/// A condition no probe answers: the script variable has no value.
fn no_answer() -> Condition {
    with_params(
        is_one(GET_VM_SCRIPT_VARIABLE),
        text_param("script"),
        text_param("variable"),
    )
}

fn evaluate(conditions: &[Condition]) -> Evaluation {
    evaluate_on(
        conditions,
        &Probe::answering(Some(true)),
        &Bound::on(Subject::Reference(REFERENCE)),
    )
}

#[test]
fn an_unanswered_or_member_leaves_its_block_to_the_sibling_that_passes_and_is_reported() {
    for conditions in [[or(no_answer()), yes()], [or(yes()), no_answer()]] {
        let evaluation = evaluate(&conditions);

        assert!(evaluation.passed);
        assert_eq!(evaluation.unanswered.len(), 1);
        assert_eq!(evaluation.unanswered[0].function, GET_VM_SCRIPT_VARIABLE);
    }
}

#[test]
fn an_unanswered_member_of_an_and_list_fails_it() {
    let evaluation = evaluate(&[no_answer(), yes()]);

    assert!(!evaluation.passed);
    assert_eq!(evaluation.unanswered.len(), 1);
}

#[test]
fn an_or_block_of_an_unanswered_and_a_false_member_fails_and_the_blocks_around_it_do_not_decide() {
    let evaluation = evaluate(&[yes(), or(no_answer()), no(), yes()]);

    assert!(!evaluation.passed);
    assert_eq!(evaluation.unanswered.len(), 1);
}

#[test]
fn an_or_block_of_unanswered_members_reports_each_in_list_order() {
    let first = or(with_params(
        is_one(GET_VM_SCRIPT_VARIABLE),
        text_param("script"),
        text_param("first"),
    ));

    let evaluation = evaluate(&[first, no_answer()]);

    assert!(!evaluation.passed);
    let variables: Vec<&str> = evaluation
        .unanswered
        .iter()
        .map(|unanswered| match &unanswered.error {
            ConditionError::ScriptVariableUnanswered { variable, .. } => variable.as_str(),
            other => panic!("{other}"),
        })
        .collect();
    assert_eq!(variables, ["first", "variable"]);
}

#[test]
fn an_unanswered_condition_counts_as_not_passed_whatever_its_comparison() {
    let not_equal = Condition {
        op: CompareOp::NotEqual,
        ..no_answer()
    };

    assert!(!evaluate(&[not_equal]).passed);
}

#[test]
fn a_list_an_answered_condition_already_fails_still_reports_the_unanswered_one() {
    // The caller cannot tell from the evaluation that no answer could make this list pass.
    let evaluation = evaluate(&[no(), no_answer()]);

    assert!(!evaluation.passed);
    assert_eq!(evaluation.unanswered.len(), 1);
}
