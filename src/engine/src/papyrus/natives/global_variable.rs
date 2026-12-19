//! `GlobalVariable`: the numbers the game keeps by name. `GetValueInt`, `SetValueInt` and `Mod`
//! are scripted on top of these two.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome, acknowledge, answer};
use crate::papyrus::value::Value;

natives! {
    "GlobalVariable"."GetValue" => get_value,
    "GlobalVariable"."SetValue" => set_value,
}

/// `float GetValue()`
fn get_value(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let global = call.self_identity()?;
    answer(call.quests.global_value(&global), Value::Float)
}

/// `SetValue(float afNewValue)`
fn set_value(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let global = call.self_identity()?;
    let value = call.float(0)?;
    acknowledge(call.quests.set_global_value(&global, value))
}
