//! `Game`: what the start of a new game asks of the HUD and the save system. The engine has
//! neither a character-creation HUD mode nor saves; each call is logged.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome, done};
use crate::papyrus::LOG_TARGET;
use crate::utils::info_once;

natives! {
    "Game"."SetCharGenHUDMode" => set_char_gen_hud_mode,
    "Game"."RequestAutoSave" => request_auto_save,
}

/// `SetCharGenHUDMode(int aiCGHUDMode)`: 0 is the standard HUD, the others reduced HUDs of
/// character creation (PUBLIC: <https://falloutck.uesp.net/wiki/SetCharGenHUDMode_-_Game>). The
/// engine's HUD is always the standard one.
fn set_char_gen_hud_mode(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let mode = call.int(0)?;
    tracing::info!(
        target: LOG_TARGET,
        "Game.SetCharGenHUDMode({mode}): the HUD has no character creation mode and stays standard"
    );
    Ok(done())
}

/// `RequestAutoSave()`: asks for an autosave (PUBLIC:
/// <https://falloutck.uesp.net/wiki/RequestAutoSave_-_Game>). The engine has no save system.
#[allow(
    clippy::unnecessary_wraps,
    reason = "every native has the signature of the native table"
)]
fn request_auto_save(_: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    info_once("Game.RequestAutoSave", || {
        "Game.RequestAutoSave: no save system, the game is not saved (logged once per session)"
            .to_owned()
    });
    Ok(done())
}
