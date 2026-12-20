//! The port a scene speaks its lines through, named as script audio's line contract names it:
//! a line is asked for by INFO, voice type and response number, and comes back as a token whose
//! end is drained once per frame.

use crate::utils::error_once;

/// Process-monotonic, never reused, never 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SoundWaitToken(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundWaitEnd {
    /// Played to its end.
    Finished,
    /// Stopped before its end.
    Cut,
    /// Could not start; the player logged why.
    Refused,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LineSource {
    /// Where the speaker stands, in Bethesda units.
    Speaker([f32; 3]),
    /// The player's own lines.
    Listener,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VoiceLineRequest {
    pub info: String,
    pub voice_type: String,
    pub response_number: u8,
    pub source: LineSource,
    pub output_model: Option<String>,
    /// `None`: the default object `DDSC`.
    pub category: Option<String>,
}

pub trait LinePlayer {
    /// Always returns a token; a refused line ends `Refused` on the next drain.
    fn play_line(&mut self, request: VoiceLineRequest) -> SoundWaitToken;
    /// Ends the line `Cut`; an unknown or ended token is a no-op.
    fn stop_line(&mut self, token: SoundWaitToken);
    /// The ends since the last call, in completion order.
    fn take_line_ends(&mut self) -> Vec<(SoundWaitToken, SoundWaitEnd)>;
}

/// The player until script audio's is wired: every line is refused on the next drain, so a scene
/// goes on as it would with a missing file.
#[derive(Debug, Default)]
pub struct UnwiredLines {
    issued: u64,
    refused: Vec<(SoundWaitToken, SoundWaitEnd)>,
}

impl LinePlayer for UnwiredLines {
    fn play_line(&mut self, request: VoiceLineRequest) -> SoundWaitToken {
        error_once("scenes: unwired line player", || {
            format!(
                "scenes: no voice line player is wired; every scene line is refused (first: INFO {} voice type {})",
                request.info, request.voice_type
            )
        });
        self.issued += 1;
        let token = SoundWaitToken(self.issued);
        self.refused.push((token, SoundWaitEnd::Refused));
        token
    }

    fn stop_line(&mut self, _token: SoundWaitToken) {}

    fn take_line_ends(&mut self) -> Vec<(SoundWaitToken, SoundWaitEnd)> {
        std::mem::take(&mut self.refused)
    }
}
