//! `Weather`: the sky weather forms.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome, done};
use crate::papyrus::effects::ScriptEffect;

pub(super) const NATIVES: &[NativeEntry] = &[NativeEntry {
    script: "Weather",
    function: "ForceActive",
    call: force_active,
}];

/// `ForceActive(bool abOverride = false)`: the sky weather becomes this one now. With
/// `abOverride` it stays until `Weather.ReleaseOverride`; the host decides what it does of that.
fn force_active(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let weather = call.self_identity()?;
    let hold = !call.args.is_empty() && call.bool(0)?;
    call.emit(ScriptEffect::ForceWeather { weather, hold });
    Ok(done())
}
