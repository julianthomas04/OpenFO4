//! `Utility`: waiting and random numbers.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome};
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
