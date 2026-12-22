//! Reads the developer switches of the audio from the environment, once, where the audio starts.

use std::path::PathBuf;

use crate::audio::AudioDiagnostics;
use crate::utils::env_opt;

/// The file the audio events are written to as JSON lines.
pub const EVENTS_VAR: &str = "OPENFO4_AUDIO_EVENTS";

/// The file the mix of everything that plays is written to, as a 32-bit float WAV.
pub const WAV_VAR: &str = "OPENFO4_AUDIO_WAV";

pub fn from_env() -> AudioDiagnostics {
    AudioDiagnostics {
        event_log: path_var(EVENTS_VAR),
        mix_wav: path_var(WAV_VAR),
    }
}

/// An empty variable counts as unset, so a script can clear it without removing it.
fn path_var(name: &str) -> Option<PathBuf> {
    env_opt::<PathBuf>(name).filter(|path| !path.as_os_str().is_empty())
}
