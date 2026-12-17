//! Attacks on `GetEventData`: which function and member pairs answer, what stays unanswered
//! rather than guessed, and that a malformed parameter is an error and not a panic.

use std::collections::HashMap;

use super::test_support::{condition, number_param, record_param, with_params};
use super::{
    ConditionContext, ConditionError, Evaluation, EventMember, GET_EVENT_DATA, RunOn, Subject,
    evaluate_on,
};
use crate::assets::db::conditions::{Comparand, CompareOp, Condition, ConditionParam};

const KEYWORD: &str = "000C01:Test.esm";
const LOCATION: &str = "000A01:Test.esm";
const REFERENCE: &str = "000901:Test.esm";

const MEMBER_KINDS: [&str; 5] = ["keyword", "location", "reference", "form", "value"];

/// Answers every keyword question the same way and remembers none of the rest.
struct Keywords(Option<bool>);

impl ConditionContext for Keywords {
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
    fn location_has_keyword(&self, _location: &str, _keyword: &str) -> Option<bool> {
        self.0
    }
    fn reference_has_keyword(&self, _reference: &str, _keyword: &str) -> Option<bool> {
        self.0
    }
    fn form_has_keyword(&self, _form: &str, _keyword: &str) -> Option<bool> {
        self.0
    }
}

/// An event that holds the given members.
#[derive(Default)]
struct Members(HashMap<[u8; 2], EventMember<'static>>);

impl Members {
    fn with(mut self, name: [u8; 2], member: EventMember<'static>) -> Self {
        self.0.insert(name, member);
        self
    }
}

impl RunOn for Members {
    fn subject(&self) -> Option<Subject<'_>> {
        None
    }

    fn alias(&self, _alias_id: u32) -> Option<Subject<'_>> {
        None
    }

    fn event_member(&self, member: [u8; 2]) -> Option<EventMember<'_>> {
        self.0.get(&member).copied()
    }
}

fn packed(function: u32, member: [u8; 2]) -> i64 {
    i64::from(function) | i64::from(member[0]) << 16 | i64::from(member[1]) << 24
}

fn get_event_data(param1: i64, record: Option<&str>, value: f32) -> Condition {
    with_params(
        condition(GET_EVENT_DATA, CompareOp::Equal, Comparand::Value(value)),
        number_param(param1),
        record.map_or_else(ConditionParam::default, record_param),
    )
}

fn evaluate(condition: Condition, ctx: &Keywords, event: &Members) -> Evaluation {
    evaluate_on(&[condition], ctx, event)
}

fn only_error(evaluation: &Evaluation) -> &ConditionError {
    assert_eq!(evaluation.unanswered.len(), 1, "{evaluation:?}");
    &evaluation.unanswered[0].error
}

fn member_of_kind(kind: &str) -> EventMember<'static> {
    match kind {
        "keyword" => EventMember::Keyword(KEYWORD),
        "location" => EventMember::Location(LOCATION),
        "reference" => EventMember::Reference(REFERENCE),
        "form" => EventMember::Form(KEYWORD),
        "value" => EventMember::Value(1),
        other => unreachable!("{other}"),
    }
}

/// The pairs the module documents as answered.
fn is_answered(function: u32, kind: &str) -> bool {
    matches!(
        (function, kind),
        (0, "keyword" | "location" | "form")
            | (2, "value")
            | (3, "location" | "reference" | "form")
    )
}

#[test]
fn only_the_documented_function_and_member_pairs_answer_and_every_other_pair_stays_unanswered() {
    for function in 0..8_u32 {
        for kind in MEMBER_KINDS {
            let event = Members::default().with(*b"M1", member_of_kind(kind));
            let condition = get_event_data(packed(function, *b"M1"), Some(KEYWORD), 1.0);

            let evaluation = evaluate(condition, &Keywords(Some(true)), &event);

            assert_eq!(
                evaluation.unanswered.is_empty(),
                is_answered(function, kind),
                "function {function} on a {kind} member: {evaluation:?}"
            );
        }
    }
}

#[test]
fn a_keyword_question_the_context_cannot_answer_names_the_event_member_and_not_the_function_id() {
    let event = Members::default().with(*b"L1", EventMember::Location(LOCATION));
    let condition = get_event_data(packed(3, *b"L1"), Some(KEYWORD), 1.0);

    let evaluation = evaluate(condition, &Keywords(None), &event);

    assert!(!evaluation.passed);
    assert_eq!(
        only_error(&evaluation),
        &ConditionError::EventDataUnanswered {
            function: 3,
            member: "L1".to_owned(),
        }
    );
}

#[test]
fn a_keyword_question_on_a_location_and_on_a_reference_is_the_contexts_answer() {
    let event = Members::default()
        .with(*b"L1", EventMember::Location(LOCATION))
        .with(*b"R1", EventMember::Reference(REFERENCE));
    for member in [*b"L1", *b"R1"] {
        let wants_keyword = get_event_data(packed(3, member), Some(KEYWORD), 1.0);
        let wants_none = get_event_data(packed(3, member), Some(KEYWORD), 0.0);

        assert!(evaluate(wants_keyword.clone(), &Keywords(Some(true)), &event).passed);
        assert!(!evaluate(wants_keyword, &Keywords(Some(false)), &event).passed);
        assert!(evaluate(wants_none, &Keywords(Some(false)), &event).passed);
    }
}

#[test]
fn a_condition_run_on_something_other_than_the_subject_is_unanswered() {
    let event = Members::default().with(*b"L1", EventMember::Location(LOCATION));
    let condition = Condition {
        run_on: 7,
        param3: Some(packed(0, *b"R1") >> 16),
        ..get_event_data(packed(3, *b"L1"), Some(KEYWORD), 1.0)
    };

    let evaluation = evaluate(condition, &Keywords(Some(true)), &event);

    assert!(!evaluation.passed);
    assert!(matches!(
        only_error(&evaluation),
        ConditionError::EventDataUnanswered { function: 3, .. }
    ));
}

#[test]
fn a_run_on_of_the_event_data_naming_no_member_asks_about_the_conditions_own_member() {
    let event = Members::default().with(*b"F1", EventMember::Form(KEYWORD));
    let condition = Condition {
        run_on: 7,
        param3: Some(-1),
        ..get_event_data(packed(3, *b"F1"), Some(KEYWORD), 1.0)
    };

    assert!(evaluate(condition.clone(), &Keywords(Some(true)), &event).passed);
    assert!(!evaluate(condition, &Keywords(Some(false)), &event).passed);
}

#[test]
fn the_keywords_of_a_form_member_stay_unanswered_where_the_context_has_no_table() {
    let event = Members::default().with(*b"F1", EventMember::Form(KEYWORD));

    let evaluation = evaluate(
        get_event_data(packed(3, *b"F1"), Some(KEYWORD), 1.0),
        &Keywords(None),
        &event,
    );

    assert!(matches!(
        only_error(&evaluation),
        ConditionError::EventDataUnanswered { function: 3, .. }
    ));
}

#[test]
fn a_parameter_that_is_no_packed_function_is_an_error_and_never_a_panic() {
    let event = Members::default();
    for param1 in [-1, i64::MIN, i64::MAX, 1 << 32] {
        let evaluation = evaluate(
            get_event_data(param1, Some(KEYWORD), 1.0),
            &Keywords(None),
            &event,
        );

        assert!(!evaluation.passed, "{param1}");
        assert!(
            matches!(only_error(&evaluation), ConditionError::BadParameter { .. }),
            "{param1}: {evaluation:?}"
        );
    }
    let without_parameter = Condition {
        param1: ConditionParam::default(),
        ..get_event_data(0, Some(KEYWORD), 1.0)
    };
    assert!(!evaluate(without_parameter, &Keywords(None), &event).passed);
}

#[test]
fn member_characters_that_are_no_text_do_not_panic_and_read_as_no_member() {
    let evaluation = evaluate(
        get_event_data(packed(0, [0xFF, 0xFE]), Some(KEYWORD), 1.0),
        &Keywords(None),
        &Members::default(),
    );

    assert!(!evaluation.passed);
    assert!(matches!(
        only_error(&evaluation),
        ConditionError::EventDataUnanswered { function: 0, .. }
    ));
}

#[test]
fn is_form_without_a_record_is_a_bad_parameter() {
    let event = Members::default().with(*b"K1", EventMember::Keyword(KEYWORD));

    let evaluation = evaluate(
        get_event_data(packed(0, *b"K1"), None, 1.0),
        &Keywords(None),
        &event,
    );

    assert!(matches!(
        only_error(&evaluation),
        ConditionError::BadParameter { position: 2, .. }
    ));
}

#[test]
fn an_integer_member_compares_with_its_sign() {
    let event = Members::default()
        .with(*b"V1", EventMember::Value(-5))
        .with(*b"V2", EventMember::Value(i32::MIN));

    assert!(
        evaluate(
            get_event_data(packed(2, *b"V1"), None, -5.0),
            &Keywords(None),
            &event
        )
        .passed
    );
    assert!(
        !evaluate(
            get_event_data(packed(2, *b"V1"), None, 5.0),
            &Keywords(None),
            &event
        )
        .passed
    );
    assert!(
        evaluate(
            get_event_data(packed(2, *b"V2"), None, i32::MIN as f32),
            &Keywords(None),
            &event
        )
        .passed
    );
}

#[test]
fn is_form_compares_the_form_key_exactly() {
    let event = Members::default().with(*b"K1", EventMember::Keyword(KEYWORD));
    let other = "000C02:Test.esm";

    let same = evaluate(
        get_event_data(packed(0, *b"K1"), Some(KEYWORD), 1.0),
        &Keywords(None),
        &event,
    );
    let different = evaluate(
        get_event_data(packed(0, *b"K1"), Some(other), 1.0),
        &Keywords(None),
        &event,
    );

    assert!(same.passed);
    assert_eq!(different.unanswered, vec![]);
    assert!(!different.passed);
}
