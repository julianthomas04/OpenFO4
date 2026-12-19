//! The scripts that wait in `Sound.PlayAndWait`, and how each wait ends: with true when the sound
//! has played for its whole length, with false when it was cut short.
//!
//! The length is the one the engine measured from the sound file, counted in game seconds, so the
//! wait does not depend on an audio device. A sound that loops has no length: its wait lasts until
//! the sounds are cut.

use crate::papyrus::LatentToken;

/// How long a sound plays: `Some(seconds)`, or `None` when it loops and never ends by itself.
pub(super) type SoundSeconds = Option<f32>;

struct Wait {
    token: LatentToken,
    seconds: SoundSeconds,
}

#[derive(Default)]
pub(super) struct SoundWaits {
    waiting: Vec<Wait>,
    completed: Vec<(LatentToken, bool)>,
}

impl SoundWaits {
    /// A script waits for a sound that plays for `seconds`, or until the sounds are cut when it
    /// loops (`None`).
    pub(super) fn begin(&mut self, token: LatentToken, seconds: SoundSeconds) {
        self.waiting.push(Wait { token, seconds });
    }

    /// A frame of `dt` game seconds passes: a sound whose length is over resumes its script with
    /// true.
    pub(super) fn advance(&mut self, dt: f32) {
        let passed = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        let mut still_playing = Vec::with_capacity(self.waiting.len());
        for mut wait in std::mem::take(&mut self.waiting) {
            if let Some(remaining) = &mut wait.seconds {
                *remaining -= passed;
                if *remaining <= 0.0 {
                    self.completed.push((wait.token, true));
                    continue;
                }
            }
            still_playing.push(wait);
        }
        self.waiting = still_playing;
    }

    /// The sounds were cut (the player left the world): whoever waits resumes with false.
    pub(super) fn cut(&mut self) {
        let completed = &mut self.completed;
        completed.extend(self.waiting.drain(..).map(|wait| (wait.token, false)));
    }

    pub(super) fn take_completed(&mut self) -> Vec<(LatentToken, bool)> {
        std::mem::take(&mut self.completed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: LatentToken = LatentToken(7);

    fn waiting(seconds: SoundSeconds) -> SoundWaits {
        let mut waits = SoundWaits::default();
        waits.begin(TOKEN, seconds);
        waits
    }

    #[test]
    fn a_wait_ends_with_true_when_the_length_has_passed_and_not_before() {
        let mut waits = waiting(Some(2.0));

        waits.advance(1.5);
        assert_eq!(waits.take_completed(), []);

        waits.advance(0.5);
        assert_eq!(waits.take_completed(), [(TOKEN, true)]);
        waits.advance(10.0);
        assert_eq!(waits.take_completed(), [], "it ends once");
    }

    #[test]
    fn a_looping_sound_waits_until_the_sounds_are_cut_and_then_resumes_with_false() {
        let mut waits = waiting(None);

        waits.advance(3_600.0);
        assert_eq!(waits.take_completed(), []);

        waits.cut();
        assert_eq!(waits.take_completed(), [(TOKEN, false)]);
    }

    #[test]
    fn a_cut_ends_the_waits_of_finite_sounds_with_false() {
        let mut waits = waiting(Some(5.0));

        waits.cut();

        assert_eq!(waits.take_completed(), [(TOKEN, false)]);
    }

    #[test]
    fn a_frame_time_that_is_not_a_number_or_negative_moves_no_wait() {
        let mut waits = waiting(Some(1.0));

        waits.advance(f32::NAN);
        waits.advance(-4.0);

        assert_eq!(waits.take_completed(), []);
    }
}
