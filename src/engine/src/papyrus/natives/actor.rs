//! `Actor`: queries about characters.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome};
use crate::papyrus::value::Value;

pub(super) const NATIVES: &[NativeEntry] = &[NativeEntry {
    script: "Actor",
    function: "IsInCombat",
    call: is_in_combat,
}];

/// `bool IsInCombat()`
fn is_in_combat(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let actor = call.self_identity()?;
    Ok(NativeOutcome::Return(Value::Bool(
        call.host.is_in_combat(&actor),
    )))
}
