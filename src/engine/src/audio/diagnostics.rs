use std::path::PathBuf;

/// What the audio records for a developer, each part off unless its path is given. The audio code
/// never reads the environment: whoever starts the audio decides and passes this.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioDiagnostics {
    /// The file the audio events are written to as JSON lines (see `audio::event_log`).
    pub event_log: Option<PathBuf>,
    /// The 32-bit float WAV file the mix of everything that plays is written to (see
    /// `audio::wav_tap`).
    pub mix_wav: Option<PathBuf>,
}

impl AudioDiagnostics {
    /// Names the files being written, once the audio is up.
    pub fn announce(&self) {
        if self.is_requested() {
            let name = |path: &Option<PathBuf>| {
                path.as_ref()
                    .map_or_else(|| "off".to_string(), |path| path.display().to_string())
            };
            tracing::info!(
                "audio diagnostics: event log {}, mix recording {}",
                name(&self.event_log),
                name(&self.mix_wav)
            );
        }
    }

    /// Whether anything is asked for.
    pub fn is_requested(&self) -> bool {
        self.event_log.is_some() || self.mix_wav.is_some()
    }
}
