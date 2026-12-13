//! `Game`: global queries about the game.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome};

pub(super) const NATIVES: &[NativeEntry] = &[NativeEntry {
    script: "Game",
    function: "GetPlayer",
    call: get_player,
}];

/// `Actor GetPlayer()`
#[allow(
    clippy::unnecessary_wraps,
    reason = "every native has the signature of the native table"
)]
fn get_player(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let player = call.host.player();
    Ok(NativeOutcome::Return(call.host_object(player)))
}
