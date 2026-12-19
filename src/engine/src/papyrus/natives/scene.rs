//! `Scene`: the engine plays no scenes; starting or stopping one is logged.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome, done};
use crate::papyrus::LOG_TARGET;

natives! {
    "Scene"."Start" => start,
    "Scene"."Stop" => stop,
}

fn start(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    log_unplayed(call, "Start")
}

fn stop(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    log_unplayed(call, "Stop")
}

fn log_unplayed(call: &mut NativeCall<'_>, function: &str) -> Result<NativeOutcome, NativeError> {
    let scene = call.self_identity()?;
    tracing::info!(target: LOG_TARGET, "Scene.{function} on {}: no scene playback", scene.key);
    Ok(done())
}
