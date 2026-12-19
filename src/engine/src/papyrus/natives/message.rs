//! `Message`: messages and message boxes. The engine shows no message box: a box on the answer
//! list gets its listed button, every other `Show` returns `MESSAGE_NOT_SHOWN`.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome, done};
use crate::papyrus::LOG_TARGET;
use crate::papyrus::value::Value;

natives! {
    "Message"."Show" => show,
    "Message"."ClearHelpMessages" => clear_help_messages,
}

/// The button pressed for a message box, by message form key.
/// `CharGenFinalChangesMenu`: of its three buttons, 2 is the one its script finishes the menus on.
const MESSAGE_ANSWERS: &[(&str, i32)] = &[("19EDEF:Fallout4.esm", 2)];

/// What `Show` returns for a message that is no box or could not be shown.
const MESSAGE_NOT_SHOWN: i32 = -1;

fn show(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let object = call.self_object()?;
    let key = call.identity(object).key;
    let answer = MESSAGE_ANSWERS
        .iter()
        .find_map(|&(listed, button)| listed.eq_ignore_ascii_case(&key).then_some(button));
    if let Some(button) = answer {
        tracing::info!(
            target: LOG_TARGET,
            "Message.Show on {key} from {}: answered with button {button}; no message-box UI",
            call.caller
        );
        return Ok(NativeOutcome::Return(Value::Int(button)));
    }
    if call.world.reported_messages.insert(object.form) {
        tracing::warn!(
            target: LOG_TARGET,
            "Message.Show on {key} from {}: returns {MESSAGE_NOT_SHOWN}; no message-box UI and no answer for it",
            call.caller
        );
    }
    Ok(NativeOutcome::Return(Value::Int(MESSAGE_NOT_SHOWN)))
}

#[allow(
    clippy::unnecessary_wraps,
    reason = "every native has the signature of the native table"
)]
fn clear_help_messages(_: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    tracing::info!(target: LOG_TARGET, "Message.ClearHelpMessages: no help-message UI");
    Ok(done())
}
