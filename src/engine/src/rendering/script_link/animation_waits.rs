//! The scripts that wait in `PlayAnimationAndWait` for a marker of the clip they started, and
//! how each wait ends: with the marker (true), or with false when the clip cannot play, lacks
//! the marker, never passes it, or its reference leaves the world.

use super::LOG_TARGET;
use crate::anim::clip_seconds;
use crate::papyrus::{LatentToken, same_animation_event};

/// The seconds a wait outlasts the clip it started: a reversed or replaced clip never passes the
/// marker, and then nothing else would end the wait.
const SLACK_SECONDS: f32 = 1.0;

struct Wait {
    token: LatentToken,
    key: String,
    clip: String,
    event: String,
    /// Game seconds left until the wait gives up; `None` until the engine started the clip.
    remaining: Option<f32>,
}

#[derive(Default)]
pub(super) struct AnimationWaits {
    waiting: Vec<Wait>,
    completed: Vec<(LatentToken, bool)>,
}

impl AnimationWaits {
    /// A script asks for `clip` on the reference `key` and waits for its `event`. The clip replaces
    /// whatever played on the reference, so the scripts that waited on that end with false.
    pub(super) fn begin(&mut self, token: LatentToken, key: &str, clip: &str, event: &str) {
        self.replaced(key);
        self.waiting.push(Wait {
            token,
            key: key.to_owned(),
            clip: clip.to_owned(),
            event: event.to_owned(),
            remaining: None,
        });
    }

    /// The engine tried to start the clip of the wait `token`: it plays for `Ok` seconds, or
    /// could not play for the reason in `Err`.
    pub(super) fn started(&mut self, token: LatentToken, outcome: Result<f32, String>) {
        let Some(index) = self.waiting.iter().position(|wait| wait.token == token) else {
            tracing::warn!(target: LOG_TARGET, "no script waits for the animation wait {token:?}");
            return;
        };
        match outcome {
            Ok(seconds) => self.waiting[index].remaining = Some(seconds + SLACK_SECONDS),
            Err(reason) => self.end(index, &reason),
        }
    }

    /// Another clip took the place of the one playing on `key`: whoever waited on that one resumes
    /// with false.
    pub(super) fn replaced(&mut self, key: &str) {
        while let Some(index) = self.waiting.iter().position(|wait| wait.key == key) {
            self.end(index, "another clip replaced it");
        }
    }

    /// An engine action replaced the current clip, not a queued action later in this frame.
    pub(super) fn replaced_started(&mut self, key: &str) {
        while let Some(index) = self
            .waiting
            .iter()
            .position(|wait| wait.key == key && wait.remaining.is_some())
        {
            self.end(index, "another clip replaced it");
        }
    }

    /// The clip of `key` passed the marker `name`: the scripts waiting for it resume with true.
    pub(super) fn marker(&mut self, key: &str, name: &str) {
        let (reached, waiting): (Vec<Wait>, Vec<Wait>) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|wait| {
                wait.remaining.is_some()
                    && wait.key == key
                    && same_animation_event(&wait.event, name)
            });
        self.waiting = waiting;
        self.completed
            .extend(reached.into_iter().map(|wait| (wait.token, true)));
    }

    /// `key` left the world, or was disabled: whoever waits on it resumes with false.
    pub(super) fn release(&mut self, key: &str, reason: &str) {
        while let Some(index) = self.waiting.iter().position(|wait| wait.key == key) {
            self.end(index, reason);
        }
    }

    /// A frame of `dt` seconds passes: a wait whose clip should have passed the marker long ago
    /// resumes with false. The wait counts what the clip moves in that frame, which is not more
    /// than the clip player moves it in one.
    pub(super) fn advance(&mut self, dt: f32) {
        let seconds = if dt.is_finite() {
            clip_seconds(dt)
        } else {
            0.0
        };
        for wait in &mut self.waiting {
            if let Some(remaining) = &mut wait.remaining {
                *remaining -= seconds;
            }
        }
        while let Some(index) = self
            .waiting
            .iter()
            .position(|wait| wait.remaining.is_some_and(|remaining| remaining <= 0.0))
        {
            self.end(index, "the clip ended without passing the marker");
        }
    }

    pub(super) fn take_completed(&mut self) -> Vec<(LatentToken, bool)> {
        std::mem::take(&mut self.completed)
    }

    fn end(&mut self, index: usize, reason: &str) {
        let wait = self.waiting.remove(index);
        tracing::warn!(
            target: LOG_TARGET,
            "PlayAnimationAndWait({:?}, {:?}) on {} ends without the event: {reason}",
            wait.clip,
            wait.event,
            wait.key
        );
        self.completed.push((wait.token, false));
    }
}
