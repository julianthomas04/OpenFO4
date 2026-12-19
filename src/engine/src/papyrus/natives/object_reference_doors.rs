//! `ObjectReference`: opening, closing and locking. A lock is recorded for the scripts that read
//! it back; the engine enforces no locks.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome, done};
use crate::papyrus::LOG_TARGET;
use crate::papyrus::effects::ScriptEffect;
use crate::papyrus::value::Value;

natives! {
    "ObjectReference"."SetOpen" => set_open,
    "ObjectReference"."Lock" => lock,
    "ObjectReference"."IsLocked" => is_locked,
}

fn set_open(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let target = call.self_identity()?;
    let open = call.bool(0)?;
    call.emit(ScriptEffect::SetOpen { target, open });
    Ok(done())
}

fn lock(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let object = call.self_object()?;
    let locked = call.bool(0)?;
    let as_owner = call.bool(1)?;
    call.world.lock_states.insert(object.form, locked);
    tracing::info!(
        target: LOG_TARGET,
        "ObjectReference.Lock({locked}, {as_owner}) on {}: recorded for IsLocked; the engine enforces no locks",
        call.identity(object).key
    );
    Ok(done())
}

fn is_locked(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let object = call.self_object()?;
    if let Some(&locked) = call.world.lock_states.get(&object.form) {
        return Ok(NativeOutcome::Return(Value::Bool(locked)));
    }
    if call.world.reported_lock_reads.insert(object.form) {
        tracing::warn!(
            target: LOG_TARGET,
            "ObjectReference.IsLocked on {} from {}: no script set its lock and the engine reads no lock data; reports unlocked",
            call.identity(object).key,
            call.caller
        );
    }
    Ok(NativeOutcome::Return(Value::Bool(false)))
}
