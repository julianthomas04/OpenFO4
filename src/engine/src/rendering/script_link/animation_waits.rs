//! The scripts that wait in `PlayAnimationAndWait` for an event of the animation they asked for,
//! and how each wait ends: with the event (true), or with false when the animation cannot play,
//! cannot raise the event, is replaced or can no longer raise anything, or its reference leaves
//! the world or is disabled. A clip that never passes the event also ends its wait; a behavior
//! graph's wait lasts until the event comes or the graph stops.
//!
//! An end the behavior graph causes is logged as an error: it ignored or failed the request, cannot
//! raise the event, or stopped, failed or was placed anew while the script waited. Every other end
//! without the event is a warning, as the game's own scripts meet them: the reference unloads, is
//! disabled or is cleared with every cell, another animation replaces the one waited on, or a clip
//! cannot play, lacks the marker, ends without it or is placed anew.

use super::LOG_TARGET;
use crate::anim::clip_seconds;
use crate::papyrus::{LatentToken, same_animation_event};
use crate::rendering::animated_objects::{AnimationLost, LostKind};
use crate::sim::{EntityId, refr_entity_id};

/// The seconds a wait outlasts the clip it started: a reversed or replaced clip never passes the
/// marker, and then nothing else would end the wait.
const SLACK_SECONDS: f32 = 1.0;

/// How the engine answered the request of a wait.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum WaitStart {
    /// The animation plays and replaced what played on the reference. A clip's wait gives up
    /// once its `clip_length` (and a slack) has passed; a behavior graph's wait (`None`) waits
    /// until the event comes.
    Playing { clip_length: Option<f32> },
    /// The animation plays and replaced what played, but cannot raise the event, for the reason.
    PlayingWithoutEvent(String),
    /// Nothing played, for the reason; what played before plays on.
    NotPlayed(String),
    /// The reference's behavior graph ignored the request; what played before plays on.
    IgnoredByGraph,
    /// The reference's behavior graph failed the request, for the reason: it is given up, and
    /// nothing it raised counts.
    GraphFailed(String),
    /// The reference's behavior graph took the request but can never raise the event, for the
    /// reason.
    GraphCannotRaise(String),
}

impl WaitStart {
    /// Whether the animation asked for replaced what played on the reference.
    pub(super) fn replaces(&self) -> bool {
        matches!(
            self,
            Self::Playing { .. } | Self::PlayingWithoutEvent(_) | Self::GraphCannotRaise(_)
        )
    }
}

/// How loudly an ending without the event is logged.
#[derive(Clone, Copy)]
enum Severity {
    /// The animation went as the engine plays it, without the event.
    Expected,
    /// The script asked for what the object cannot do, or the object broke.
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Progress {
    /// The engine has not answered the request yet.
    Requested,
    /// The animation plays; game seconds left until the wait gives up, `None` for never.
    Started { remaining: Option<f32> },
}

struct Wait {
    token: LatentToken,
    key: String,
    clip: String,
    event: String,
    /// The waiting script function, `Script.Function`.
    caller: String,
    progress: Progress,
}

impl Wait {
    fn is_started(&self) -> bool {
        matches!(self.progress, Progress::Started { .. })
    }
}

#[derive(Default)]
pub(super) struct AnimationWaits {
    waiting: Vec<Wait>,
    completed: Vec<(LatentToken, bool)>,
    steps: Vec<(EntityId, f32)>,
}

/// The seconds a clip moves in a step of `dt`: none for a step that is not a number.
fn moved_by(dt: f32) -> f32 {
    if dt.is_finite() {
        clip_seconds(dt)
    } else {
        0.0
    }
}

impl AnimationWaits {
    /// The script function `caller` asks for `clip` (a clip name, or the event of the object's
    /// behavior graph) on the reference `key` and waits for its `event`. Nothing ends the wait
    /// but an unload or a disable until the engine answers the request ([`Self::started`]).
    pub(super) fn begin(
        &mut self,
        token: LatentToken,
        key: &str,
        clip: &str,
        event: &str,
        caller: &str,
    ) {
        self.waiting.push(Wait {
            token,
            key: key.to_owned(),
            clip: clip.to_owned(),
            event: event.to_owned(),
            caller: caller.to_owned(),
            progress: Progress::Requested,
        });
    }

    /// The engine answered the request of the wait `token`. An animation that plays replaces
    /// what played on the reference: the waits started on it before end with false.
    pub(super) fn started(&mut self, token: LatentToken, start: WaitStart) {
        let Some(index) = self.waiting.iter().position(|wait| wait.token == token) else {
            tracing::warn!(target: LOG_TARGET, "no script waits for the animation wait {token:?}");
            return;
        };
        let mut wait = self.waiting.remove(index);
        if start.replaces() {
            self.replaced(&wait.key);
        }
        match start {
            WaitStart::Playing { clip_length } => {
                wait.progress = Progress::Started {
                    remaining: clip_length.map(|seconds| seconds + SLACK_SECONDS),
                };
                self.waiting.push(wait);
            }
            WaitStart::PlayingWithoutEvent(reason) | WaitStart::NotPlayed(reason) => {
                self.end(&wait, &reason, Severity::Expected);
            }
            WaitStart::IgnoredByGraph => {
                self.end(&wait, "its behavior graph ignored it", Severity::Error);
            }
            WaitStart::GraphFailed(reason) | WaitStart::GraphCannotRaise(reason) => {
                self.end(&wait, &reason, Severity::Error);
            }
        }
    }

    /// Another animation took the place of the one playing on `key`: whoever waited on that one
    /// resumes with false. A wait whose request the engine has not answered yet is not waiting on
    /// anything that plays, and goes on.
    pub(super) fn replaced(&mut self, key: &str) {
        self.end_where(
            |wait| wait.key == key && wait.is_started(),
            "another animation replaced it",
            Severity::Expected,
        );
    }

    /// The animation of `key` passed the marker or raised the event `name`: the scripts waiting
    /// for it resume with true.
    pub(super) fn marker(&mut self, key: &str, name: &str) {
        let (reached, waiting): (Vec<Wait>, Vec<Wait>) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|wait| {
                wait.is_started() && wait.key == key && same_animation_event(&wait.event, name)
            });
        self.waiting = waiting;
        for wait in reached {
            self.resume_with_the_event(&wait);
        }
    }

    /// `key` left the world, or was disabled: whoever waits on it resumes with false.
    pub(super) fn release(&mut self, key: &str, reason: &str) {
        self.end_where(|wait| wait.key == key, reason, Severity::Expected);
    }

    /// The animation playing on the object of `lost` can no longer raise any event: whoever waits
    /// on it resumes with false, as an error when a behavior graph's state was lost. A wait whose
    /// request is not answered yet gets its answer from that request.
    pub(super) fn lost(&mut self, lost: &AnimationLost) {
        let severity = match lost.kind {
            LostKind::Graph => Severity::Error,
            LostKind::Clip => Severity::Expected,
        };
        self.end_where(
            |wait| wait.key == lost.key && wait.is_started(),
            &lost.reason,
            severity,
        );
    }

    /// The seconds the animated objects were handed in this frame's tick; see
    /// [`Self::advance`].
    pub(super) fn follow_steps(&mut self, steps: &[(EntityId, f32)]) {
        self.steps.clear();
        self.steps.extend_from_slice(steps);
    }

    /// A frame of `dt` seconds passes: a clip's wait whose clip should have passed the marker long
    /// ago resumes with false. The wait counts what its clip moves in that frame: the step the
    /// object was handed in the tick ([`Self::follow_steps`]), at most what the clip player moves
    /// a clip in one frame. A clip that was not ticked, as one that ended without the marker, counts
    /// the frame.
    pub(super) fn advance(&mut self, dt: f32) {
        let frame = moved_by(dt);
        for wait in &mut self.waiting {
            if let Progress::Started {
                remaining: Some(remaining),
            } = &mut wait.progress
            {
                let entity = refr_entity_id(&wait.key);
                *remaining -= self
                    .steps
                    .iter()
                    .find(|(stepped, _)| *stepped == entity)
                    .map_or(frame, |&(_, step)| moved_by(step));
            }
        }
        self.end_where(
            |wait| {
                matches!(wait.progress, Progress::Started { remaining: Some(remaining) } if remaining <= 0.0)
            },
            "the clip ended without passing the marker",
            Severity::Expected,
        );
    }

    /// The script stack waiting on `token` ended without its answer: the wait goes, also when it
    /// has ended and only its resumption is pending, so that nothing completes a stack that is gone.
    pub(super) fn abandon(&mut self, token: LatentToken) {
        if let Some(index) = self.waiting.iter().position(|wait| wait.token == token) {
            let wait = self.waiting.remove(index);
            tracing::info!(
                target: LOG_TARGET,
                "PlayAnimationAndWait({:?}, {:?}) by {} on {}: the waiting script stack ended, the wait goes",
                wait.clip,
                wait.event,
                wait.caller,
                wait.key
            );
        }
        self.completed.retain(|(completed, _)| *completed != token);
    }

    #[cfg(test)]
    pub(super) fn is_waiting(&self, token: LatentToken) -> bool {
        self.waiting.iter().any(|wait| wait.token == token)
    }

    pub(super) fn take_completed(&mut self) -> Vec<(LatentToken, bool)> {
        std::mem::take(&mut self.completed)
    }

    fn end_where(&mut self, ends: impl Fn(&Wait) -> bool, reason: &str, severity: Severity) {
        let (ended, waiting): (Vec<Wait>, Vec<Wait>) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(ends);
        self.waiting = waiting;
        for wait in ended {
            self.end(&wait, reason, severity);
        }
    }

    fn resume_with_the_event(&mut self, wait: &Wait) {
        tracing::info!(
            target: LOG_TARGET,
            "PlayAnimationAndWait({:?}, {:?}) by {} on {}: the event came, the script resumes with true",
            wait.clip,
            wait.event,
            wait.caller,
            wait.key
        );
        self.completed.push((wait.token, true));
    }

    fn end(&mut self, wait: &Wait, reason: &str, severity: Severity) {
        let line = format!(
            "PlayAnimationAndWait({:?}, {:?}) by {} on {} ends without the event: {reason}",
            wait.clip, wait.event, wait.caller, wait.key
        );
        match severity {
            Severity::Expected => tracing::warn!(target: LOG_TARGET, "{line}"),
            Severity::Error => tracing::error!(target: LOG_TARGET, "{line}"),
        }
        self.completed.push((wait.token, false));
    }
}
