//! `Game`: how the Pip-Boy is presented. The engine has neither the HDR mask nor the plugin
//! sequence; each call is logged.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome, done};
use crate::papyrus::LOG_TARGET;

natives! {
    "Game"."EnablePipboyHDRMask" => enable_pipboy_hdr_mask,
    "Game"."ShowPipboyPlugin" => show_pipboy_plugin,
}

fn enable_pipboy_hdr_mask(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let enabled = call.bool(0)?;
    tracing::info!(target: LOG_TARGET, "Game.EnablePipboyHDRMask({enabled}): no Pip-Boy HDR mask");
    Ok(done())
}

#[allow(
    clippy::unnecessary_wraps,
    reason = "every native has the signature of the native table"
)]
fn show_pipboy_plugin(_: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    tracing::info!(target: LOG_TARGET, "Game.ShowPipboyPlugin: no Pip-Boy plugin sequence");
    Ok(done())
}
