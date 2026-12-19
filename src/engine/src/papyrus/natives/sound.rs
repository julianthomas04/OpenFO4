//! `Sound`: playing a sound descriptor, waiting for it and changing a playing instance. The host
//! answers a play at once, so a script gets the id of the instance, or 0 when the sound could not
//! start.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome, done};
use crate::papyrus::effects::{ScriptEffect, SoundRequest, StartedSound};
use crate::papyrus::value::Value;

const SCRIPT: &str = "Sound";

/// The id Papyrus reads as "no instance".
const NO_INSTANCE: i32 = 0;

pub(super) const NATIVES: &[NativeEntry] = &[
    NativeEntry {
        script: SCRIPT,
        function: "Play",
        call: play,
    },
    NativeEntry {
        script: SCRIPT,
        function: "PlayAndWait",
        call: play_and_wait,
    },
    NativeEntry {
        script: SCRIPT,
        function: "StopInstance",
        call: stop_instance,
    },
    NativeEntry {
        script: SCRIPT,
        function: "SetInstanceVolume",
        call: set_instance_volume,
    },
];

/// Asks the host to start the sound this call is made on, at the source in argument 0.
fn start(call: &mut NativeCall<'_>) -> Result<Option<StartedSound>, NativeError> {
    let sound = call.self_identity()?;
    let source = call.object(0)?.map(|object| call.identity(object));
    let caller = call.caller;
    Ok(call.sounds.play(&SoundRequest {
        script: caller.as_str(),
        sound: &sound,
        source: source.as_ref(),
    }))
}

/// `int Play(ObjectReference akSource)`: the sound sounds at the source, or at the listener when
/// the source is None. Answers the id of the instance, or 0 when the sound could not start.
fn play(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let id = start(call)?.map_or(NO_INSTANCE, |started| started.id);
    Ok(NativeOutcome::Return(Value::Int(id)))
}

/// `bool PlayAndWait(ObjectReference akSource)`, latent: the script resumes once the host
/// completes the call, with true when the sound played to its end and false when it was cut short.
/// A sound that could not start answers false at once. See `ScriptLink`'s sound waits.
fn play_and_wait(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let Some(started) = start(call)? else {
        return Ok(NativeOutcome::Return(Value::Bool(false)));
    };
    let token = call.latent_token;
    call.emit(ScriptEffect::SoundWait {
        token,
        id: started.id,
        seconds: started.seconds,
    });
    Ok(NativeOutcome::Host(token))
}

/// `StopInstance(int aiPlaybackInstanceID)`, global.
fn stop_instance(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let id = call.int(0)?;
    call.sounds.stop(id);
    call.emit(ScriptEffect::SoundStopped { id });
    Ok(done())
}

/// `SetInstanceVolume(int aiPlaybackInstanceID, float afVolume)`, global.
fn set_instance_volume(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let id = call.int(0)?;
    let volume = call.float(1)?;
    call.sounds.set_volume(id, volume);
    Ok(done())
}
