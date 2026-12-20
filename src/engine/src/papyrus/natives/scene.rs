//! `Scene`: the quest system's scene runner starts, stops and answers for the scenes. A refused
//! start (an unknown scene, a quest that is not running) is a script error, as in the original.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome, acknowledge, answer};
use crate::papyrus::value::Value;

natives! {
    "Scene"."Start" => start,
    "Scene"."Stop" => stop,
    "Scene"."IsPlaying" => is_playing,
}

/// `Start()`: the scene plays from the next frame on.
fn start(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let scene = call.self_identity()?;
    let (quests, variables) = call.quests_with_variables();
    acknowledge(quests.scene_start(&scene, &variables))
}

/// `Stop()`: the scene ends at the next frame without its On End stage.
fn stop(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let scene = call.self_identity()?;
    acknowledge(call.quests.scene_stop(&scene))
}

/// `bool IsPlaying()`: true from `Start` until the scene ends or `Stop`.
fn is_playing(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let scene = call.self_identity()?;
    answer(call.quests.scene_is_playing(&scene), Value::Bool)
}
