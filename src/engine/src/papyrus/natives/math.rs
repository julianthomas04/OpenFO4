//! `Math`: the arithmetic natives, as the Creation Kit documents the `Math` script. The
//! trigonometric functions take and return angles in degrees.
//!
//! The edges the documentation leaves open, each ASSUMED, not verified against the original:
//! - a value outside a function's domain (the square root of a negative number, the arcsine
//!   of 2) gives the IEEE result, NaN;
//! - `Floor` and `Ceiling` of a value beyond the `Int` range give the nearest `Int` (the
//!   original's cast may give the smallest `Int` instead);
//! - `Floor` and `Ceiling` of NaN give 0 (the original may give the smallest `Int`).

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome};
use crate::papyrus::value::Value;

pub(super) const NATIVES: &[NativeEntry] = &[
    entry("abs", abs),
    entry("acos", acos),
    entry("asin", asin),
    entry("atan", atan),
    entry("cos", cos),
    entry("sin", sin),
    entry("tan", tan),
    entry("sqrt", sqrt),
    entry("pow", pow),
    entry("DegreesToRadians", degrees_to_radians),
    entry("RadiansToDegrees", radians_to_degrees),
    entry("Floor", floor),
    entry("Ceiling", ceiling),
];

const fn entry(
    function: &'static str,
    call: fn(&mut NativeCall<'_>) -> Result<NativeOutcome, NativeError>,
) -> NativeEntry {
    NativeEntry {
        script: "Math",
        function,
        call,
    }
}

/// Applies `apply` to the one `Float` argument.
fn unary(
    call: &NativeCall<'_>,
    apply: impl FnOnce(f32) -> f32,
) -> Result<NativeOutcome, NativeError> {
    Ok(NativeOutcome::Return(Value::Float(apply(call.float(0)?))))
}

/// Rounds the one `Float` argument to an `Int` with `round`.
fn to_int(
    call: &NativeCall<'_>,
    round: impl FnOnce(f32) -> f32,
) -> Result<NativeOutcome, NativeError> {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a float cast saturates at the Int range and turns NaN into 0, the assumed edges above"
    )]
    let int = round(call.float(0)?) as i32;
    Ok(NativeOutcome::Return(Value::Int(int)))
}

/// `float abs(float afValue)`.
fn abs(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    unary(call, f32::abs)
}

/// `float acos(float afValue)`, in degrees.
fn acos(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    unary(call, |value| value.acos().to_degrees())
}

/// `float asin(float afValue)`, in degrees.
fn asin(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    unary(call, |value| value.asin().to_degrees())
}

/// `float atan(float afValue)`, in degrees.
fn atan(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    unary(call, |value| value.atan().to_degrees())
}

/// `float cos(float afValue)` of an angle in degrees.
fn cos(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    unary(call, |degrees| degrees.to_radians().cos())
}

/// `float sin(float afValue)` of an angle in degrees.
fn sin(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    unary(call, |degrees| degrees.to_radians().sin())
}

/// `float tan(float afValue)` of an angle in degrees.
fn tan(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    unary(call, |degrees| degrees.to_radians().tan())
}

/// `float sqrt(float afValue)`.
fn sqrt(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    unary(call, f32::sqrt)
}

/// `float pow(float x, float y)`: `x` to the power `y`.
fn pow(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let (base, exponent) = (call.float(0)?, call.float(1)?);
    Ok(NativeOutcome::Return(Value::Float(base.powf(exponent))))
}

/// `float DegreesToRadians(float afDegrees)`.
fn degrees_to_radians(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    unary(call, f32::to_radians)
}

/// `float RadiansToDegrees(float afRadians)`.
fn radians_to_degrees(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    unary(call, f32::to_degrees)
}

/// `int Floor(float afValue)`: the largest integer not above the value.
fn floor(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    to_int(call, f32::floor)
}

/// `int Ceiling(float afValue)`: the smallest integer not below the value.
fn ceiling(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    to_int(call, f32::ceil)
}

#[cfg(test)]
mod tests;
