//! `Utility`: waiting, random numbers and global calls by name.

use super::{CallRequest, CallTarget, NativeCall, NativeEntry, NativeError, NativeOutcome};
use crate::papyrus::name::Name;
use crate::papyrus::value::Value;

pub(super) const NATIVES: &[NativeEntry] = &[
    NativeEntry {
        script: "Utility",
        function: "Wait",
        call: wait,
    },
    NativeEntry {
        script: "Utility",
        function: "RandomInt",
        call: random_int,
    },
    NativeEntry {
        script: "Utility",
        function: "RandomFloat",
        call: random_float,
    },
    NativeEntry {
        script: "Utility",
        function: "CallGlobalFunction",
        call: call_global_function,
    },
    NativeEntry {
        script: "Utility",
        function: "CallGlobalFunctionNoWait",
        call: call_global_function_no_wait,
    },
];

/// `Wait(float afSeconds)`, latent.
///
/// ASSUMED: a wait of zero or fewer seconds still yields until the next run.
fn wait(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    Ok(NativeOutcome::Wait {
        seconds: call.float(0)?,
    })
}

/// `RandomInt(int aiMin = 0, int aiMax = 100)`, both bounds inclusive.
///
/// ASSUMED: reversed bounds are swapped.
fn random_int(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let (a, b) = (call.int(0)?, call.int(1)?);
    let (low, high) = (a.min(b), a.max(b));
    let span = (i64::from(high) - i64::from(low) + 1) as usize;
    let offset = call.random.below(span) as i64;
    Ok(NativeOutcome::Return(Value::Int(
        (i64::from(low) + offset) as i32,
    )))
}

/// `RandomFloat(float afMin = 0.0, float afMax = 1.0)`.
///
/// ASSUMED: reversed bounds are swapped; the upper bound is not reached.
fn random_float(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let (a, b) = (call.float(0)?, call.float(1)?);
    let (low, high) = (a.min(b), a.max(b));
    let unit = call.random.unit();
    Ok(NativeOutcome::Return(Value::Float(
        low + unit * (high - low),
    )))
}

/// `Var CallGlobalFunction(string asScriptName, string asFuncName, Var[] aParams)`: the global
/// function, run on the caller's stack; its result comes back as a `Var`.
fn call_global_function(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    call_global(call, true)
}

/// `CallGlobalFunctionNoWait(string asScriptName, string asFuncName, Var[] aParams)`: the global
/// function, started on a stack of its own; the caller goes on at once.
fn call_global_function_no_wait(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    call_global(call, false)
}

fn call_global(call: &NativeCall<'_>, wait: bool) -> Result<NativeOutcome, NativeError> {
    let target = CallTarget::Global {
        script: Name::new(&call.string(0)?),
        function: Name::new(&call.string(1)?),
    };
    Ok(NativeOutcome::Call(CallRequest {
        target,
        args: call.arg(2)?.clone(),
        wait,
    }))
}
