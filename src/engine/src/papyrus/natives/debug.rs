//! `Debug`: global functions that report to the player or the log.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome, done};
use crate::papyrus::effects::ScriptEffect;

pub(super) const NATIVES: &[NativeEntry] = &[
    NativeEntry {
        script: "Debug",
        function: "Notification",
        call: notification,
    },
    NativeEntry {
        script: "Debug",
        function: "Trace",
        call: trace,
    },
    NativeEntry {
        script: "Debug",
        function: "MessageBox",
        call: message_box,
    },
];

/// `Notification(string asNotificationText)`
fn notification(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let text = call.string(0)?;
    call.emit(ScriptEffect::Notify(text));
    Ok(done())
}

/// `Trace(string asTextToPrint, int aiSeverity = 0)`
fn trace(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let text = call.string(0)?;
    let severity = call.int(1)?;
    call.emit(ScriptEffect::Trace { text, severity });
    Ok(done())
}

/// `MessageBox(string asMessageBoxText)`
fn message_box(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let text = call.string(0)?;
    call.emit(ScriptEffect::MessageBox(text));
    Ok(done())
}
