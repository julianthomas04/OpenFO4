//! `GetEventData`: a question about one member of the story event that is being dispatched.
//!
//! The data stores the event function in the low 16 bits of parameter 1 and the two characters
//! naming the member in the high 16 bits. The function numbers are read from the data's shape, not
//! from a source that names them: 0 compares the member with the form in parameter 2, 2 reads an
//! integer member, 3 asks whether the member has the keyword in parameter 2. Any other function,
//! and any member kind a function does not fit, stays unanswered.
//!
//! The run-on 7 of the data, with `-1` in parameter 3, names no other member than the one the
//! condition's first parameter names, so the condition reads as the plain one. Naming a member
//! there (`R1`, `R2`) is for [`RunOn::event_data_ignores_run_on_member`] to settle.

use crate::assets::db::conditions::Condition;

use super::{ConditionContext, ConditionError, RunOn, bad_parameter, flag_value};

pub const GET_EVENT_DATA: u16 = 576;

/// The run-on value of conditions that run on a member of the event.
pub(super) const RUN_ON_EVENT_DATA: u8 = 7;

const FUNCTION_IS_FORM: u32 = 0;
const FUNCTION_VALUE: u32 = 2;
const FUNCTION_HAS_KEYWORD: u32 = 3;

/// What one member of the event holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventMember<'a> {
    /// The event carries no such member.
    Absent,
    Keyword(&'a str),
    Location(&'a str),
    Reference(&'a str),
    /// A form other than a keyword or location.
    Form(&'a str),
    Value(i32),
}

/// The member a stored parameter names, as its two characters.
pub(super) fn member_name(packed: u32) -> [u8; 2] {
    let [_, _, first, second] = packed.to_le_bytes();
    [first, second]
}

pub(super) fn value(
    condition: &Condition,
    ctx: &dyn ConditionContext,
    run_on: &dyn RunOn,
) -> Result<f32, ConditionError> {
    let packed = condition
        .param1
        .num
        .and_then(|packed| u32::try_from(packed).ok())
        .ok_or_else(|| bad_parameter(condition, 1, "an event function and member"))?;
    let function = packed & 0xFFFF;
    let name = member_name(packed);
    let unanswered = || ConditionError::EventDataUnanswered {
        function,
        member: String::from_utf8_lossy(&name).into_owned(),
    };
    if !runs_on_own_member(condition, run_on) {
        return Err(unanswered());
    }
    let member = run_on.event_member(name).ok_or_else(unanswered)?;
    if member == EventMember::Absent {
        return Ok(0.0);
    }
    match (function, member) {
        (
            FUNCTION_IS_FORM,
            EventMember::Keyword(key) | EventMember::Location(key) | EventMember::Form(key),
        ) => {
            let wanted = record(condition)?;
            let is_wanted = match member {
                EventMember::Location(_) => run_on.event_location_is(key, wanted),
                _ => key == wanted,
            };
            Ok(f32::from(u8::from(is_wanted)))
        }
        (FUNCTION_VALUE, EventMember::Value(value)) => Ok(value as f32),
        (FUNCTION_HAS_KEYWORD, EventMember::Location(location)) => flag_value(
            ctx.location_has_keyword(location, record(condition)?),
            GET_EVENT_DATA,
        )
        .map_err(|_| unanswered()),
        (FUNCTION_HAS_KEYWORD, EventMember::Form(form)) => flag_value(
            ctx.form_has_keyword(form, record(condition)?),
            GET_EVENT_DATA,
        )
        .map_err(|_| unanswered()),
        (FUNCTION_HAS_KEYWORD, EventMember::Reference(reference)) => flag_value(
            ctx.reference_has_keyword(reference, record(condition)?),
            GET_EVENT_DATA,
        )
        .map_err(|_| unanswered()),
        _ => Err(unanswered()),
    }
}

/// Whether the run-on leaves the condition on the member its first parameter names.
fn runs_on_own_member(condition: &Condition, run_on: &dyn RunOn) -> bool {
    match condition.run_on {
        0 => true,
        RUN_ON_EVENT_DATA => {
            let names_member = condition
                .param3
                .and_then(|packed| u16::try_from(packed).ok())
                .is_some();
            !names_member || run_on.event_data_ignores_run_on_member()
        }
        _ => false,
    }
}

fn record(condition: &Condition) -> Result<&str, ConditionError> {
    condition
        .param2
        .record
        .as_deref()
        .ok_or_else(|| bad_parameter(condition, 2, "a record"))
}
