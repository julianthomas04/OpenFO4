//! `Actor`: queries about characters.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome};
use crate::papyrus::value::Value;

pub(super) const NATIVES: &[NativeEntry] = &[
    NativeEntry {
        script: "Actor",
        function: "IsInCombat",
        call: is_in_combat,
    },
    NativeEntry {
        script: "Actor",
        function: "GetSitState",
        call: get_sit_state,
    },
];

/// `bool IsInCombat()`
fn is_in_combat(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let actor = call.self_identity()?;
    Ok(NativeOutcome::Return(Value::Bool(
        call.host.is_in_combat(&actor),
    )))
}

/// `int GetSitState()`: the host's answer for this actor, as the number the script sees.
fn get_sit_state(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let actor = call.self_identity()?;
    Ok(NativeOutcome::Return(Value::Int(
        call.host.sit_state(&actor).papyrus_value(),
    )))
}
