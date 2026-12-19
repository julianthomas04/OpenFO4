//! What a condition runs on, and the functions that ask about it.

use crate::assets::db::conditions::{Condition, ConditionParam};

use super::event_data::{EventMember, RUN_ON_EVENT_DATA, member_name};
use super::{ConditionContext, ConditionError, PLAYER_REF, bad_parameter, flag_value};

/// The reference or location a condition runs on, or that a parameter names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Subject<'a> {
    Reference(&'a str),
    Location(&'a str),
}

/// What the evaluation is bound to: the subject (run-on value 0) and the aliases run-on value 5
/// and alias parameters name.
pub trait RunOn {
    /// `None`: the subject is the player.
    fn subject(&self) -> Option<Subject<'_>>;
    /// What the alias of the quest the conditions belong to holds; `None` when it holds nothing
    /// or several references.
    fn alias(&self, alias_id: u32) -> Option<Subject<'_>>;
    /// What the event being dispatched holds in the member with these two characters (`R1`,
    /// `L2`, `K1`...); `None` where there is no event or the member name is none the event knows.
    fn event_member(&self, _member: [u8; 2]) -> Option<EventMember<'_>> {
        None
    }
    /// Whether `GetEventData` on a location member (function 0) holds for this wanted location:
    /// the event's location itself, unless the implementor reads descendants in as well.
    fn event_location_is(&self, member: &str, wanted: &str) -> bool {
        member == wanted
    }
    /// Whether `GetEventData` reads a run-on of the event data that names a member (`R1`, `R2`)
    /// as the plain condition on its own member. Otherwise it stays unanswered.
    fn event_data_ignores_run_on_member(&self) -> bool {
        false
    }
}

/// Nothing bound: the subject is the player, as for load screens, music and quest log entries.
pub struct Unbound;

impl RunOn for Unbound {
    fn subject(&self) -> Option<Subject<'_>> {
        None
    }

    fn alias(&self, _alias_id: u32) -> Option<Subject<'_>> {
        None
    }
}

// Run-on values of Mutagen 0.50.1's `Condition.RunOnType`.
const RUN_ON_SUBJECT: u8 = 0;
const RUN_ON_REFERENCE: u8 = 2;
const RUN_ON_QUEST_ALIAS: u8 = 5;

// Function ids of Mutagen 0.50.1's `Condition.Function`.
pub const GET_DEAD: u16 = 46;
pub const GET_IS_RACE: u16 = 69;
pub const GET_IS_SEX: u16 = 70;
pub const GET_IN_FACTION: u16 = 71;
pub const GET_IS_ID: u16 = 72;
pub const GET_IS_VOICE_TYPE: u16 = 426;
pub const HAS_KEYWORD: u16 = 560;
pub const HAS_REF_TYPE: u16 = 561;
pub const LOCATION_HAS_KEYWORD: u16 = 562;
pub const LOCATION_HAS_REF_TYPE: u16 = 563;
pub const IS_LINKED_TO: u16 = 650;
pub const GET_VM_SCRIPT_VARIABLE: u16 = 660;

/// Mutagen's `MaleFemaleGender` values, the `GetIsSex` parameter.
const SEX_MALE: i64 = 0;
const SEX_FEMALE: i64 = 1;

/// Who the condition runs on.
pub(super) fn run_on_target<'a>(
    condition: &'a Condition,
    run_on: &'a dyn RunOn,
) -> Result<Subject<'a>, ConditionError> {
    let missing = || ConditionError::NoSubject {
        function: condition.function,
        run_on: condition.run_on,
    };
    match condition.run_on {
        RUN_ON_SUBJECT => Ok(run_on.subject().unwrap_or(Subject::Reference(PLAYER_REF))),
        RUN_ON_REFERENCE => condition
            .reference
            .as_deref()
            .map(Subject::Reference)
            .ok_or_else(missing),
        RUN_ON_QUEST_ALIAS => condition
            .param3
            .and_then(|alias| u32::try_from(alias).ok())
            .and_then(|alias| run_on.alias(alias))
            .ok_or_else(missing),
        RUN_ON_EVENT_DATA => {
            let member = condition
                .param3
                .and_then(|packed| u16::try_from(packed).ok())
                .map(|packed| member_name(u32::from(packed) << 16))
                .and_then(|name| run_on.event_member(name));
            match member {
                Some(EventMember::Reference(reference)) => Ok(Subject::Reference(reference)),
                Some(EventMember::Location(location)) => Ok(Subject::Location(location)),
                _ => Err(missing()),
            }
        }
        _ => Err(missing()),
    }
}

fn reference<'a>(condition: &Condition, target: Subject<'a>) -> Result<&'a str, ConditionError> {
    match target {
        Subject::Reference(reference) => Ok(reference),
        Subject::Location(_) => Err(ConditionError::NoSubject {
            function: condition.function,
            run_on: condition.run_on,
        }),
    }
}

fn location<'a>(condition: &Condition, target: Subject<'a>) -> Result<&'a str, ConditionError> {
    match target {
        Subject::Location(location) => Ok(location),
        Subject::Reference(_) => Err(ConditionError::NoSubject {
            function: condition.function,
            run_on: condition.run_on,
        }),
    }
}

fn record(condition: &Condition, position: u8) -> Result<&str, ConditionError> {
    let param = match position {
        1 => &condition.param1,
        _ => &condition.param2,
    };
    param
        .record
        .as_deref()
        .ok_or_else(|| bad_parameter(condition, position, "a record"))
}

fn text<'a>(
    condition: &'a Condition,
    param: &'a ConditionParam,
    position: u8,
) -> Result<&'a str, ConditionError> {
    param
        .string
        .as_deref()
        .ok_or_else(|| bad_parameter(condition, position, "a name"))
}

/// A parameter that names a reference or a location: an alias of the quest when the condition
/// uses aliases, else the record.
pub(super) fn form_param<'a>(
    condition: &'a Condition,
    run_on: &'a dyn RunOn,
) -> Result<&'a str, ConditionError> {
    if !condition.uses_aliases() {
        return record(condition, 1);
    }
    let alias = condition
        .param1
        .num
        .and_then(|alias| u32::try_from(alias).ok())
        .ok_or_else(|| bad_parameter(condition, 1, "an alias id"))?;
    match run_on.alias(alias) {
        Some(Subject::Reference(key) | Subject::Location(key)) => Ok(key),
        None => Err(ConditionError::EmptyAlias {
            function: condition.function,
            alias,
        }),
    }
}

/// The functions [`subject_function_value`] answers with a yes or no about the target.
const TARGET_FUNCTIONS: [u16; 11] = [
    GET_IS_ID,
    GET_IN_FACTION,
    GET_IS_RACE,
    GET_IS_SEX,
    GET_IS_VOICE_TYPE,
    GET_DEAD,
    HAS_KEYWORD,
    HAS_REF_TYPE,
    LOCATION_HAS_KEYWORD,
    LOCATION_HAS_REF_TYPE,
    IS_LINKED_TO,
];

/// The value of a function that asks about the target; `None` for a function this module does
/// not answer.
pub(super) fn subject_function_value(
    condition: &Condition,
    ctx: &dyn ConditionContext,
    run_on: &dyn RunOn,
) -> Option<Result<f32, ConditionError>> {
    let function = condition.function;
    if function == GET_VM_SCRIPT_VARIABLE {
        return Some(script_variable(condition, ctx, run_on));
    }
    if !TARGET_FUNCTIONS.contains(&function) {
        return None;
    }
    Some(
        run_on_target(condition, run_on)
            .and_then(|target| target_answer(condition, ctx, run_on, target))
            .and_then(|answer| flag_value(answer, function)),
    )
}

fn target_answer(
    condition: &Condition,
    ctx: &dyn ConditionContext,
    run_on: &dyn RunOn,
    target: Subject<'_>,
) -> Result<Option<bool>, ConditionError> {
    Ok(match condition.function {
        GET_IS_ID => {
            let base = record(condition, 1)?;
            ctx.reference_base(reference(condition, target)?)
                .map(|actual| actual == base)
        }
        GET_IN_FACTION => {
            ctx.actor_in_faction(reference(condition, target)?, record(condition, 1)?)
        }
        GET_IS_RACE => ctx.actor_is_race(reference(condition, target)?, record(condition, 1)?),
        GET_IS_SEX => {
            let sex = condition
                .param1
                .num
                .ok_or_else(|| bad_parameter(condition, 1, "a sex"))?;
            let wanted_female = match sex {
                SEX_MALE => false,
                SEX_FEMALE => true,
                _ => return Err(bad_parameter(condition, 1, "a sex")),
            };
            ctx.actor_is_female(reference(condition, target)?)
                .map(|female| female == wanted_female)
        }
        GET_IS_VOICE_TYPE => {
            voice_type_matches(ctx, reference(condition, target)?, record(condition, 1)?)
        }
        GET_DEAD => ctx.reference_dead(reference(condition, target)?),
        HAS_KEYWORD => {
            ctx.reference_has_keyword(reference(condition, target)?, record(condition, 1)?)
        }
        HAS_REF_TYPE => {
            ctx.reference_has_ref_type(reference(condition, target)?, record(condition, 1)?)
        }
        LOCATION_HAS_KEYWORD => {
            let keyword = record(condition, 1)?;
            match target {
                Subject::Location(location) => ctx.location_has_keyword(location, keyword),
                Subject::Reference(reference) => {
                    ctx.reference_location_has_keyword(reference, keyword)
                }
            }
        }
        LOCATION_HAS_REF_TYPE => {
            ctx.location_has_ref_type(location(condition, target)?, record(condition, 1)?)
        }
        IS_LINKED_TO => ctx.reference_linked_to(
            reference(condition, target)?,
            form_param(condition, run_on)?,
            condition.param2.record.as_deref(),
        ),
        other => return Err(ConditionError::UnsupportedFunction(other)),
    })
}

/// `GetIsVoiceType` names a voice type or a form list of them.
fn voice_type_matches(
    ctx: &dyn ConditionContext,
    reference: &str,
    voice_type: &str,
) -> Option<bool> {
    let Some(entries) = ctx.form_list(voice_type) else {
        return ctx.actor_has_voice_type(reference, voice_type);
    };
    let mut answer = Some(false);
    for entry in entries {
        match ctx.actor_has_voice_type(reference, entry) {
            Some(true) => return Some(true),
            Some(false) => {}
            None => answer = None,
        }
    }
    answer
}

/// `GetVMScriptVariable`: the script name in parameter 1, the variable in parameter 2, read on
/// the reference the condition runs on.
fn script_variable(
    condition: &Condition,
    ctx: &dyn ConditionContext,
    run_on: &dyn RunOn,
) -> Result<f32, ConditionError> {
    let target = run_on_target(condition, run_on)?;
    let reference = reference(condition, target)?;
    let script = text(condition, &condition.param1, 1)?;
    let variable = text(condition, &condition.param2, 2)?;
    ctx.vm_script_variable(reference, script, variable)
        .ok_or_else(|| ConditionError::ScriptVariableUnanswered {
            function: GET_VM_SCRIPT_VARIABLE,
            variable: variable.to_owned(),
        })
}
