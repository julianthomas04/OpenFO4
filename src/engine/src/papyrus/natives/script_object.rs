//! `ScriptObject`: timers of a script instance. `GotoState` and `GetState` are not native: the
//! game's `ScriptObject` implements them in script over the implicit `::State` variable.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome, done};

const SCRIPT: &str = "ScriptObject";

pub(super) const NATIVES: &[NativeEntry] = &[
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
