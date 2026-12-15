//! Condition (CTDA) evaluation: the subset of Creation Kit condition functions the engine supports.
//!
//! Grouping follows the Creation Kit wiki page "Condition": the OR flag of a condition joins it with
//! the condition that follows it, runs of OR-joined conditions form one block, and the blocks are
//! `AND`ed. The wiki's example `A AND B OR C AND D` therefore reads `A AND (B OR C) AND D`. The OR flag
//! of the last condition has no successor and is ignored.

use crate::assets::db::conditions::{Comparand, CompareOp, Condition};

#[cfg(test)]
mod attack_event_data;
#[cfg(test)]
mod attack_subject;
mod context;
mod event_data;
mod subject;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

pub use context::{
    ConditionContext, FreshWorldContext, GAME_DAYS_PASSED_EDITOR_ID, GAME_HOUR_EDITOR_ID, GameTime,
    GlobalEntry, PLAYER_BASE, PLAYER_REF, global_entries,
};
pub use event_data::{EventMember, GET_EVENT_DATA};
pub use subject::{
    GET_DEAD, GET_IN_FACTION, GET_IS_ID, GET_IS_RACE, GET_IS_SEX, GET_IS_VOICE_TYPE,
    GET_VM_SCRIPT_VARIABLE, HAS_KEYWORD, HAS_REF_TYPE, IS_LINKED_TO, LOCATION_HAS_KEYWORD,
    LOCATION_HAS_REF_TYPE, RunOn, Subject, Unbound,
};
use subject::{form_param, run_on_target, subject_function_value};

pub const GET_CURRENT_TIME: u16 = 18;
pub const GET_QUEST_RUNNING: u16 = 56;
pub const GET_STAGE: u16 = 58;
pub const GET_STAGE_DONE: u16 = 59;
pub const GET_GLOBAL_VALUE: u16 = 74;
pub const GET_VM_QUEST_VARIABLE: u16 = 629;
/// Function 391; the name is inferred from the footstep sound conditions it guards: the first-person
/// layer of a compound footstep sound requires it to be 1.
pub const IS_FIRST_PERSON: u16 = 391;
/// Function 448; the name is inferred from the footstep sound conditions it guards: the layer that
/// is silenced by the Silent Running perk requires it to be 0.
pub const HAS_SILENT_RUNNING_PERK: u16 = 448;
/// Function 300; the name is inferred from the sound conditions it guards: the exterior ambience
/// beds require it to be 0 and the interior layer of a hammer sound requires it to be 1.
pub const IS_IN_INTERIOR: u16 = 300;
// The function ids below are the `Condition+Function` values of Mutagen 0.50.1.
pub const GET_IN_CELL: u16 = 67;
pub const GET_RANDOM_PERCENT: u16 = 77;
pub const GET_IN_WORLDSPACE: u16 = 310;
pub const GET_IN_CURRENT_LOCATION: u16 = 359;
pub const GET_QUEST_COMPLETED: u16 = 543;

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum ConditionError {
    #[error("condition function {0} is not supported")]
    UnsupportedFunction(u16),
    #[error("condition function {function} needs {expected} as parameter {position}")]
    BadParameter {
        function: u16,
        position: u8,
        expected: &'static str,
    },
    #[error("condition compares against the unknown global {0}")]
    UnknownGlobal(String),
    #[error("GetEventData function {function} on event member {member} has no answer")]
    EventDataUnanswered { function: u32, member: String },
    #[error("condition function {function} reads script variable {variable}, which has no answer")]
    ScriptVariableUnanswered { function: u16, variable: String },
    /// The run-on value names nothing bound, or something of the wrong kind for the function.
    #[error("condition function {function} has nothing of its kind to run on (run-on {run_on})")]
    NoSubject { function: u16, run_on: u8 },
    #[error(
        "condition function {function} names alias {alias}, which holds no single reference or location"
    )]
    EmptyAlias { function: u16, alias: u32 },
}

/// A condition that could not be answered, which counts as not passed.
#[derive(Debug, PartialEq)]
pub struct Unanswered {
    pub function: u16,
    pub error: ConditionError,
}

/// The result of a condition list where each unanswered condition counts as not passed and the
/// OR and AND grouping decides the rest.
#[derive(Debug, Default, PartialEq)]
pub struct Evaluation {
    pub passed: bool,
    /// Whether some answer to the unanswered conditions would pass the list: the grouping with
    /// each unanswered condition counted as passed. False means no answer could pass it.
    pub could_pass: bool,
    /// In list order.
    pub unanswered: Vec<Unanswered>,
}

#[allow(
    clippy::float_cmp,
    reason = "the game compares condition values for exact equality"
)]
fn holds(op: CompareOp, left: f32, right: f32) -> bool {
    match op {
        CompareOp::Equal => left == right,
        CompareOp::NotEqual => left != right,
        CompareOp::Greater => left > right,
        CompareOp::GreaterOrEqual => left >= right,
        CompareOp::Less => left < right,
        CompareOp::LessOrEqual => left <= right,
    }
}

fn bad_parameter(condition: &Condition, position: u8, expected: &'static str) -> ConditionError {
    ConditionError::BadParameter {
        function: condition.function,
        position,
        expected,
    }
}

fn quest_param(condition: &Condition) -> Result<&str, ConditionError> {
    condition
        .param1
        .record
        .as_deref()
        .ok_or_else(|| bad_parameter(condition, 1, "a record"))
}

/// A yes/no answer as the function value; `None` is a context that does not know.
fn flag_value(answer: Option<bool>, function: u16) -> Result<f32, ConditionError> {
    answer
        .map(|yes| f32::from(u8::from(yes)))
        .ok_or(ConditionError::UnsupportedFunction(function))
}

/// The reference other than the player a player-place function runs on; `None` reads the player.
/// A run-on that names something this evaluation cannot resolve is an error, not the player.
fn other_reference<'a>(
    condition: &'a Condition,
    run_on: &'a dyn RunOn,
) -> Result<Option<&'a str>, ConditionError> {
    match run_on_target(condition, run_on)? {
        Subject::Reference(reference) if reference != PLAYER_REF => Ok(Some(reference)),
        _ => Ok(None),
    }
}

fn function_value(
    condition: &Condition,
    ctx: &dyn ConditionContext,
    run_on: &dyn RunOn,
) -> Result<f32, ConditionError> {
    if let Some(value) = subject_function_value(condition, ctx, run_on) {
        return value;
    }
    let function = condition.function;
    if function == GET_EVENT_DATA {
        return event_data::value(condition, ctx, run_on);
    }
    if let Some(reference) = other_reference(condition, run_on)? {
        return match function {
            GET_IN_CELL => flag_value(
                ctx.reference_in_cell(reference, quest_param(condition)?),
                function,
            ),
            GET_IN_CURRENT_LOCATION => flag_value(
                ctx.reference_in_location(reference, form_param(condition, run_on)?),
                function,
            ),
            IS_IN_INTERIOR | GET_IN_WORLDSPACE => {
                Err(ConditionError::UnsupportedFunction(function))
            }
            _ => player_function_value(condition, ctx, run_on),
        };
    }
    player_function_value(condition, ctx, run_on)
}

/// The functions with no subject, and the player-place functions read on the player.
fn player_function_value(
    condition: &Condition,
    ctx: &dyn ConditionContext,
    run_on: &dyn RunOn,
) -> Result<f32, ConditionError> {
    match condition.function {
        GET_CURRENT_TIME => Ok(ctx.game_hour()),
        GET_QUEST_RUNNING => Ok(f32::from(u8::from(
            ctx.quest_running(quest_param(condition)?),
        ))),
        GET_STAGE => Ok(ctx.quest_stage(quest_param(condition)?) as f32),
        GET_STAGE_DONE => {
            let quest = quest_param(condition)?;
            let stage = condition
                .param2
                .num
                .and_then(|stage| i32::try_from(stage).ok())
                .ok_or_else(|| bad_parameter(condition, 2, "a stage number"))?;
            Ok(f32::from(u8::from(ctx.stage_done(quest, stage))))
        }
        GET_GLOBAL_VALUE => {
            let key = quest_param(condition)?;
            ctx.global(key)
                .ok_or_else(|| ConditionError::UnknownGlobal(key.to_string()))
        }
        GET_VM_QUEST_VARIABLE => {
            let quest = quest_param(condition)?;
            let variable = condition
                .param2
                .string
                .as_deref()
                .ok_or_else(|| bad_parameter(condition, 2, "a variable name"))?;
            ctx.vm_quest_variable(quest, variable).ok_or_else(|| {
                ConditionError::ScriptVariableUnanswered {
                    function: GET_VM_QUEST_VARIABLE,
                    variable: variable.to_owned(),
                }
            })
        }
        IS_FIRST_PERSON => Ok(f32::from(u8::from(ctx.is_first_person()))),
        HAS_SILENT_RUNNING_PERK => Ok(f32::from(u8::from(ctx.has_silent_running_perk()))),
        IS_IN_INTERIOR => flag_value(ctx.is_in_interior(), IS_IN_INTERIOR),
        GET_RANDOM_PERCENT => ctx
            .random_percent()
            .ok_or(ConditionError::UnsupportedFunction(GET_RANDOM_PERCENT)),
        GET_IN_WORLDSPACE => flag_value(
            ctx.in_worldspace(quest_param(condition)?),
            GET_IN_WORLDSPACE,
        ),
        GET_IN_CELL => flag_value(ctx.in_cell(quest_param(condition)?), GET_IN_CELL),
        GET_IN_CURRENT_LOCATION => flag_value(
            ctx.in_current_location(form_param(condition, run_on)?),
            GET_IN_CURRENT_LOCATION,
        ),
        GET_QUEST_COMPLETED => flag_value(
            ctx.quest_completed(quest_param(condition)?),
            GET_QUEST_COMPLETED,
        ),
        other => Err(ConditionError::UnsupportedFunction(other)),
    }
}

fn compare_value(condition: &Condition, ctx: &dyn ConditionContext) -> Result<f32, ConditionError> {
    match &condition.comparand {
        Comparand::Value(value) => Ok(*value),
        Comparand::Global(key) => ctx
            .global(key)
            .ok_or_else(|| ConditionError::UnknownGlobal(key.clone())),
    }
}

fn evaluate_one(
    condition: &Condition,
    ctx: &dyn ConditionContext,
    run_on: &dyn RunOn,
) -> Result<bool, ConditionError> {
    let left = function_value(condition, ctx, run_on)?;
    let right = compare_value(condition, ctx)?;
    Ok(holds(condition.op, left, right))
}

/// Joins the per-condition results by the OR and AND grouping; an empty list is true.
fn grouped(conditions: &[Condition], mut holds: impl FnMut(&Condition) -> bool) -> bool {
    let mut all_blocks = true;
    let mut block = false;
    for condition in conditions {
        block |= holds(condition);
        if !condition.or_flag {
            all_blocks &= block;
            block = false;
        }
    }
    if conditions.last().is_some_and(|last| last.or_flag) {
        all_blocks &= block;
    }
    all_blocks
}

/// With nothing bound; the first condition that cannot be answered is the error. An empty list
/// is true.
pub fn evaluate(
    conditions: &[Condition],
    ctx: &dyn ConditionContext,
) -> Result<bool, ConditionError> {
    let mut first_error = None;
    let passed = grouped(conditions, |condition| {
        if first_error.is_some() {
            return false;
        }
        evaluate_one(condition, ctx, &Unbound).unwrap_or_else(|error| {
            first_error = Some(error);
            false
        })
    });
    first_error.map_or(Ok(passed), Err)
}

/// With the run-on bindings; a condition that cannot be answered counts as not passed for itself
/// only, so an OR sibling can still pass its block. Every condition is evaluated.
pub fn evaluate_on(
    conditions: &[Condition],
    ctx: &dyn ConditionContext,
    run_on: &dyn RunOn,
) -> Evaluation {
    let results: Vec<Result<bool, ConditionError>> = conditions
        .iter()
        .map(|condition| evaluate_one(condition, ctx, run_on))
        .collect();
    let mut answers = results.iter();
    let passed = grouped(conditions, |_| matches!(answers.next(), Some(Ok(true))));
    let mut answers = results.iter();
    let could_pass = grouped(conditions, |_| {
        matches!(answers.next(), Some(Ok(true) | Err(_)))
    });
    let unanswered = conditions
        .iter()
        .zip(results)
        .filter_map(|(condition, result)| {
            result.err().map(|error| Unanswered {
                function: condition.function,
                error,
            })
        })
        .collect();
    Evaluation {
        passed,
        could_pass,
        unanswered,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::conditions::ConditionParam;
    use crate::conditions::test_support::{
        condition, day, night, number_param, or, record_param, text_param, time, with_params,
    };
    use std::borrow::Cow;

    fn clock(hour: f32) -> FreshWorldContext {
        FreshWorldContext::new(hour, [])
    }

    fn is_day(hour: f32) -> bool {
        evaluate(&day(), &clock(hour)).unwrap()
    }

    fn is_night(hour: f32) -> bool {
        evaluate(&night(), &clock(hour)).unwrap()
    }

    #[test]
    fn day_and_night_split_the_clock_at_the_documented_hours() {
        let cases = [
            (5.0, false),
            (6.0, true),
            (12.0, true),
            (20.0, true),
            (20.5, false),
            (21.0, false),
            (9.783, true),
        ];
        for (hour, expected_day) in cases {
            assert_eq!(is_day(hour), expected_day, "day at {hour}");
            assert_eq!(is_night(hour), !expected_day, "night at {hour}");
        }
    }

    // Creation Kit wiki "Condition": `A AND B OR C AND D` is `A AND (B OR C) AND D`.
    #[test]
    fn or_binds_tighter_than_and_per_the_creation_kit_grouping() {
        let conditions = [
            time(CompareOp::GreaterOrEqual, 1.0),
            or(time(CompareOp::Equal, 99.0)),
            time(CompareOp::Equal, 5.0),
            time(CompareOp::Less, 10.0),
        ];
        assert!(evaluate(&conditions, &clock(5.0)).unwrap());
        assert!(!evaluate(&conditions, &clock(7.0)).unwrap());
        assert!(!evaluate(&conditions, &clock(0.5)).unwrap());
    }

    #[test]
    fn standard_boolean_precedence_would_give_the_other_answer() {
        // Plain logic `(A AND B) OR (C AND D)` is true at 12 through A AND B; the Creation Kit
        // reading `A AND (B OR C) AND D` is true there only if D (< 10) holds, which it does not.
        let conditions = [
            time(CompareOp::GreaterOrEqual, 1.0),
            or(time(CompareOp::Equal, 12.0)),
            time(CompareOp::Equal, 5.0),
            time(CompareOp::Less, 10.0),
        ];
        assert!(!evaluate(&conditions, &clock(12.0)).unwrap());
    }

    #[test]
    fn trailing_or_flag_closes_its_block() {
        let conditions = [or(time(CompareOp::Equal, 3.0))];
        assert!(!evaluate(&conditions, &clock(4.0)).unwrap());
        assert!(evaluate(&conditions, &clock(3.0)).unwrap());
    }

    #[test]
    fn empty_conditions_are_true() {
        assert!(evaluate(&[], &clock(0.0)).unwrap());
    }

    fn global_entry(key: &str, editor_id: &str, value: f32) -> GlobalEntry {
        GlobalEntry {
            key: key.to_string(),
            editor_id: Some(editor_id.to_string()),
            value,
        }
    }

    #[test]
    fn global_compare_value_reads_the_global() {
        let night_start = || global_entry("000ABC:Fallout4.esm", "NightStart", 20.0);
        let at_most_night_start = condition(
            GET_CURRENT_TIME,
            CompareOp::LessOrEqual,
            Comparand::Global("000ABC:Fallout4.esm".to_string()),
        );
        let evening = FreshWorldContext::new(19.0, [night_start()]);
        let late = FreshWorldContext::new(21.0, [night_start()]);
        assert!(evaluate(std::slice::from_ref(&at_most_night_start), &evening).unwrap());
        assert!(!evaluate(&[at_most_night_start], &late).unwrap());
    }

    #[test]
    fn unknown_global_is_an_error() {
        let condition = condition(
            GET_CURRENT_TIME,
            CompareOp::Less,
            Comparand::Global("missing".to_string()),
        );
        assert_eq!(
            evaluate(&[condition], &clock(1.0)),
            Err(ConditionError::UnknownGlobal("missing".to_string()))
        );
    }

    #[test]
    fn get_global_value_reads_esm_values_and_game_hour_follows_the_clock() {
        let ctx = FreshWorldContext::new(
            9.783,
            [
                global_entry("000038:Fallout4.esm", "GameHour", 8.0),
                global_entry("00003A:Fallout4.esm", "TimeScale", 20.0),
            ],
        );
        let global_is = |key: &str, value: f32| {
            let condition = with_params(
                condition(GET_GLOBAL_VALUE, CompareOp::Equal, Comparand::Value(value)),
                record_param(key),
                ConditionParam::default(),
            );
            evaluate(&[condition], &ctx).unwrap()
        };
        assert!(global_is("00003A:Fallout4.esm", 20.0));
        assert!(global_is("000038:Fallout4.esm", 9.783));
        assert!(global_is("gamehour", 9.783));
    }

    #[test]
    fn game_days_passed_follows_the_clock_as_days_plus_the_fraction_of_today() {
        let mut ctx = FreshWorldContext::new(
            0.0,
            [global_entry("000039:Fallout4.esm", "GameDaysPassed", 1.0)],
        );
        ctx.set_time(GameTime::new(12.0, 3));
        assert_eq!(ctx.global("000039:Fallout4.esm"), Some(3.5));
        assert_eq!(ctx.global("GameDaysPassed"), Some(3.5));
        assert_eq!(ctx.global("gamedayspassed"), Some(3.5));
        ctx.set_time(GameTime::new(18.0, 4));
        assert_eq!(ctx.global("GameDaysPassed"), Some(4.75));
    }

    #[test]
    fn the_hour_and_days_passed_globals_are_answered_independently() {
        let mut ctx = FreshWorldContext::new(
            0.0,
            [
                global_entry("000038:Fallout4.esm", "GameHour", 8.0),
                global_entry("000039:Fallout4.esm", "GameDaysPassed", 1.0),
            ],
        );
        ctx.set_time(GameTime::new(6.0, 2));
        assert_eq!(ctx.global("GameHour"), Some(6.0));
        assert_eq!(ctx.global("GameDaysPassed"), Some(2.25));
    }

    #[test]
    fn fresh_world_has_no_quest_state() {
        let ctx = clock(0.0);
        let eval = |function, param2| {
            let condition = with_params(
                condition(function, CompareOp::Equal, Comparand::Value(0.0)),
                record_param("quest"),
                param2,
            );
            evaluate(&[condition], &ctx).unwrap()
        };
        assert!(eval(GET_QUEST_RUNNING, ConditionParam::default()));
        assert!(eval(GET_STAGE, ConditionParam::default()));
        assert!(eval(GET_STAGE_DONE, number_param(10)));
        assert!(eval(GET_VM_QUEST_VARIABLE, text_param("::x_var")));
    }

    fn flag_condition(function: u16, expected: f32) -> Condition {
        condition(function, CompareOp::Equal, Comparand::Value(expected))
    }

    #[test]
    fn first_person_function_is_true_in_a_fresh_world() {
        assert!(evaluate(&[flag_condition(IS_FIRST_PERSON, 1.0)], &clock(0.0)).unwrap());
        assert!(!evaluate(&[flag_condition(IS_FIRST_PERSON, 0.0)], &clock(0.0)).unwrap());
    }

    #[test]
    fn silent_running_function_is_false_in_a_fresh_world() {
        assert!(evaluate(&[flag_condition(HAS_SILENT_RUNNING_PERK, 0.0)], &clock(0.0)).unwrap());
        assert!(!evaluate(&[flag_condition(HAS_SILENT_RUNNING_PERK, 1.0)], &clock(0.0)).unwrap());
    }

    #[test]
    fn the_interior_function_is_unsupported_until_the_context_is_told_where_the_player_is() {
        for expected in [0.0, 1.0] {
            assert_eq!(
                evaluate(&[flag_condition(IS_IN_INTERIOR, expected)], &clock(0.0)),
                Err(ConditionError::UnsupportedFunction(IS_IN_INTERIOR)),
                "compared with {expected}"
            );
        }
    }

    #[test]
    fn the_interior_function_follows_the_cell_the_context_is_told_about() {
        let exterior_only = [flag_condition(IS_IN_INTERIOR, 0.0)];
        let interior_only = [flag_condition(IS_IN_INTERIOR, 1.0)];
        let mut ctx = clock(0.0);

        ctx.set_interior(false);
        assert!(evaluate(&exterior_only, &ctx).unwrap());
        assert!(!evaluate(&interior_only, &ctx).unwrap());

        ctx.set_interior(true);
        assert!(!evaluate(&exterior_only, &ctx).unwrap());
        assert!(evaluate(&interior_only, &ctx).unwrap());
    }

    #[test]
    fn contexts_that_do_not_know_the_player_place_leave_those_functions_unsupported() {
        let ctx = clock(0.0);
        let located = |function| {
            with_params(
                condition(function, CompareOp::Equal, Comparand::Value(1.0)),
                record_param("place"),
                ConditionParam::default(),
            )
        };
        for function in [
            GET_RANDOM_PERCENT,
            GET_IN_WORLDSPACE,
            GET_IN_CELL,
            GET_IN_CURRENT_LOCATION,
        ] {
            assert_eq!(
                evaluate(&[located(function)], &ctx),
                Err(ConditionError::UnsupportedFunction(function)),
                "function {function}"
            );
        }
    }

    #[test]
    fn no_quest_is_completed_in_a_fresh_world() {
        let completed = with_params(
            condition(GET_QUEST_COMPLETED, CompareOp::Equal, Comparand::Value(0.0)),
            record_param("quest"),
            ConditionParam::default(),
        );
        assert!(evaluate(&[completed], &clock(0.0)).unwrap());
    }

    #[test]
    fn unknown_function_is_rejected_by_name() {
        let conditions = [
            time(CompareOp::Equal, 1.0),
            condition(47, CompareOp::Equal, Comparand::Value(1.0)),
        ];
        assert_eq!(
            evaluate(&conditions, &clock(1.0)),
            Err(ConditionError::UnsupportedFunction(47))
        );
    }

    #[test]
    fn a_missing_parameter_is_rejected_by_function_and_position() {
        let no_quest = condition(GET_STAGE, CompareOp::Equal, Comparand::Value(0.0));
        assert_eq!(
            evaluate(&[no_quest], &clock(1.0)),
            Err(ConditionError::BadParameter {
                function: GET_STAGE,
                position: 1,
                expected: "a record"
            })
        );
    }

    /// A fresh world that knows one reference's base and one link, and answers script variables
    /// on that reference.
    struct KnownReference(FreshWorldContext);

    const REFERENCE: &str = "000901:Test.esm";
    const BASE: &str = "000C01:Test.esm";
    const TARGET: &str = "000902:Test.esm";

    impl ConditionContext for KnownReference {
        fn game_hour(&self) -> f32 {
            self.0.game_hour()
        }
        fn global(&self, key: &str) -> Option<f32> {
            self.0.global(key)
        }
        fn quest_running(&self, quest: &str) -> bool {
            self.0.quest_running(quest)
        }
        fn quest_stage(&self, quest: &str) -> i32 {
            self.0.quest_stage(quest)
        }
        fn stage_done(&self, quest: &str, stage: i32) -> bool {
            self.0.stage_done(quest, stage)
        }
        fn vm_quest_variable(&self, quest: &str, variable: &str) -> Option<f32> {
            self.0.vm_quest_variable(quest, variable)
        }
        fn is_first_person(&self) -> bool {
            self.0.is_first_person()
        }
        fn has_silent_running_perk(&self) -> bool {
            self.0.has_silent_running_perk()
        }
        fn is_in_interior(&self) -> Option<bool> {
            self.0.is_in_interior()
        }
        fn reference_base(&self, reference: &str) -> Option<Cow<'_, str>> {
            (reference == REFERENCE).then_some(Cow::Borrowed(BASE))
        }
        fn reference_linked_to(
            &self,
            reference: &str,
            target: &str,
            keyword: Option<&str>,
        ) -> Option<bool> {
            Some(reference == REFERENCE && target == TARGET && keyword.is_none())
        }
        fn vm_script_variable(&self, reference: &str, script: &str, variable: &str) -> Option<f32> {
            (reference == REFERENCE && script == "s" && variable == "v").then_some(7.0)
        }
    }

    /// Binds the subject and alias 3.
    struct Bound {
        subject: Option<&'static str>,
        alias_three: Option<&'static str>,
    }

    impl RunOn for Bound {
        fn subject(&self) -> Option<Subject<'_>> {
            self.subject.map(Subject::Reference)
        }
        fn alias(&self, alias_id: u32) -> Option<Subject<'_>> {
            (alias_id == 3)
                .then_some(self.alias_three?)
                .map(Subject::Reference)
        }
    }

    fn is_id(base: &str) -> Condition {
        with_params(
            condition(GET_IS_ID, CompareOp::Equal, Comparand::Value(1.0)),
            record_param(base),
            ConditionParam::default(),
        )
    }

    fn known() -> KnownReference {
        KnownReference(clock(0.0))
    }

    #[test]
    fn a_subject_function_reads_the_bound_subject_and_the_player_unbound() {
        let bound = Bound {
            subject: Some(REFERENCE),
            alias_three: None,
        };

        assert!(evaluate_on(&[is_id(BASE)], &known(), &bound).passed);
        assert_eq!(
            evaluate(&[is_id(BASE)], &known()),
            Err(ConditionError::UnsupportedFunction(GET_IS_ID))
        );
    }

    #[test]
    fn run_on_quest_alias_reads_the_alias_parameter_three_names() {
        const RUN_ON_QUEST_ALIAS: u8 = 5;
        let on_alias = Condition {
            run_on: RUN_ON_QUEST_ALIAS,
            param3: Some(3),
            ..is_id(BASE)
        };
        let bound = Bound {
            subject: None,
            alias_three: Some(REFERENCE),
        };

        assert!(evaluate_on(&[on_alias], &known(), &bound).passed);
    }

    #[test]
    fn a_reference_parameter_names_an_alias_when_the_condition_uses_aliases() {
        const USES_ALIASES: u32 = 2;
        let linked = Condition {
            flags: USES_ALIASES,
            ..with_params(
                condition(IS_LINKED_TO, CompareOp::Equal, Comparand::Value(1.0)),
                number_param(3),
                ConditionParam::default(),
            )
        };
        let bound = Bound {
            subject: Some(REFERENCE),
            alias_three: Some(TARGET),
        };

        assert!(evaluate_on(&[linked], &known(), &bound).passed);
    }

    #[test]
    fn a_script_variable_is_read_on_the_reference_the_condition_names() {
        const RUN_ON_REFERENCE: u8 = 2;
        let variable = Condition {
            run_on: RUN_ON_REFERENCE,
            reference: Some(REFERENCE.into()),
            ..with_params(
                condition(
                    GET_VM_SCRIPT_VARIABLE,
                    CompareOp::Equal,
                    Comparand::Value(7.0),
                ),
                text_param("s"),
                text_param("v"),
            )
        };

        assert!(evaluate(&[variable], &known()).unwrap());
    }

    #[test]
    fn an_unanswered_condition_fails_only_itself_and_is_reported() {
        let unanswered = condition(47, CompareOp::Equal, Comparand::Value(1.0));
        let conditions = [or(unanswered), time(CompareOp::Equal, 1.0)];

        let evaluation = evaluate_on(&conditions, &clock(1.0), &Unbound);

        assert!(evaluation.passed);
        assert_eq!(
            evaluation.unanswered,
            [Unanswered {
                function: 47,
                error: ConditionError::UnsupportedFunction(47)
            }]
        );
        assert!(!evaluate_on(&conditions, &clock(2.0), &Unbound).passed);
    }
}
