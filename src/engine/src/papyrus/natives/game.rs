//! `Game`: global queries about the game, and the screen fade.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome, done};
use crate::papyrus::effects::{FadeColour, ScreenFadeRequest, ScriptEffect};

const STAY_FADED_ARGUMENT: usize = 4;

pub(super) const NATIVES: &[NativeEntry] = &[
    NativeEntry {
        script: "Game",
        function: "GetPlayer",
        call: get_player,
    },
    NativeEntry {
        script: "Game",
        function: "FadeOutGame",
        call: fade_out_game,
    },
];

/// `Actor GetPlayer()`
#[allow(
    clippy::unnecessary_wraps,
    reason = "every native has the signature of the native table"
)]
fn get_player(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let player = call.host.player();
    Ok(NativeOutcome::Return(call.host_object(player)))
}

/// `FadeOutGame(bool abFadingOut, bool abBlackFade, float afSecsBeforeFade, float afFadeDuration,
/// bool abStayFaded = false)`: not latent, the script carries on while the host runs the delay and
/// the fade. `abBlackFade` false fades to white, which the nuke flash of the first quest relies
/// on. A negative time counts as none.
fn fade_out_game(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let fading_out = call.bool(0)?;
    let colour = if call.bool(1)? {
        FadeColour::Black
    } else {
        FadeColour::White
    };
    let delay_seconds = call.float(2)?.max(0.0);
    let duration_seconds = call.float(3)?.max(0.0);
    let stay_faded = call.args.len() > STAY_FADED_ARGUMENT && call.bool(STAY_FADED_ARGUMENT)?;
    call.emit(ScriptEffect::FadeScreen(ScreenFadeRequest {
        fading_out,
        colour,
        delay_seconds,
        duration_seconds,
        stay_faded,
    }));
    Ok(done())
}
