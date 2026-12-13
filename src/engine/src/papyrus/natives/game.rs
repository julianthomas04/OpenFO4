//! `Game`: global queries about the game.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome, returns};

pub(super) const NATIVES: &[NativeEntry] = &[NativeEntry {
    script: "Game",
    function: "GetPlayer",
    call: get_player,
}];

/// `Actor GetPlayer()`
fn get_player(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let player = call.host.player();
    returns(call.host_object(player))
}
