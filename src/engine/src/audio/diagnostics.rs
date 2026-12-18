use std::path::PathBuf;

/// What the audio records for a developer, each part off unless its path is given. The audio code
/// never reads the environment: whoever starts the audio decides and passes this.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioDiagnostics {
    /// The file the audio events are written to as JSON lines (see `audio::event_log`).
    pub event_log: Option<PathBuf>,
}
