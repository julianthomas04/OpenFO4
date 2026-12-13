//! `ScriptObject`: states and timers of a script instance.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome, done};
use crate::papyrus::name::Name;
use crate::papyrus::value::Value;

const SCRIPT: &str = "ScriptObject";

pub(super) const NATIVES: &[NativeEntry] = &[
    NativeEntry {
        script: SCRIPT,
        function: "GotoState",
        call: goto_state,
    },
    NativeEntry {
        script: SCRIPT,
        function: "GetState",
        call: get_state,
    },
    NativeEntry {
        script: SCRIPT,
        function: "StartTimer",
        call: start_timer,
    },
    NativeEntry {
        script: SCRIPT,
        function: "CancelTimer",
        call: cancel_timer,
    },
];

/// `GotoState(string asNewState)`
fn goto_state(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    Ok(NativeOutcome::ChangeState {
        instance: call.self_instance()?,
        state: Name::new(&call.string(0)?),
    })
}

/// `string GetState()`
fn get_state(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let instance = call.self_instance()?;
    let state = call
        .world
        .instances
        .get(instance)
        .ok_or(NativeError::NoInstance)?
        .state
        .to_string();
    Ok(NativeOutcome::Return(Value::string(&state)))
}

/// `StartTimer(float afInterval, int aiTimerID = 0)`; a running timer with the same id is
/// replaced.
fn start_timer(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let instance = call.self_instance()?;
    let (seconds, id) = (call.float(0)?, call.int(1)?);
    if !call.world.start_timer(instance, id, seconds) {
        return Err(NativeError::NoInstance);
    }
    Ok(done())
}

/// `CancelTimer(int aiTimerID = 0)`
fn cancel_timer(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let instance = call.self_instance()?;
    let id = call.int(0)?;
    if !call.world.cancel_timer(instance, id) {
        return Err(NativeError::NoInstance);
    }
    Ok(done())
}
