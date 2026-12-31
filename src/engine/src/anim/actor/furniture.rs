//! What the furniture slot reports to its caller: whether the furniture's graph has started, still
//! plays or has ended. The slot itself (which graph is swapped in, how the actor gets in and out)
//! is in [`super::loadout`].

use super::loadout::TRANSITION_TIMEOUT_SECONDS;

/// The keyword (form key) that makes a furniture put the player in first person. The player's
/// animator has first-person graphs only, so it is not a gate: a furniture without it is still
/// animated in first person, and the miss is logged.
pub const FORCE_FIRST_PERSON: &str = "0A56D7:Fallout4.esm";

/// The event the player's and the furniture's graphs both take as the exit request.
pub const EXIT_REQUEST_EVENT: &str = "standStart";

/// Whether the furniture's keywords (form keys) force the first-person view.
pub fn forces_first_person(keywords: &[String]) -> bool {
    keywords.iter().any(|keyword| keyword == FORCE_FIRST_PERSON)
}

/// Where the furniture animation is, as the caller sees it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FurniturePhase {
    /// No furniture animation was asked for.
    #[default]
    Inactive,
    /// Asked for; the furniture's graph is not yet playing its clip.
    Starting,
    Playing,
    /// The furniture's graph reached its end and holds the last pose until the actor leaves.
    Ended,
    /// The furniture animation or a graph swap failed.
    Failed,
}

/// What ends the furniture's animation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FurnitureEnd {
    /// The single-play clip played to its end.
    ClipEnd,
}

/// The furniture animation's progress while its graph is in the slot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum FurnitureProgress {
    Inactive,
    /// The graph is swapped in and no single-play clip has been seen playing yet.
    Starting {
        elapsed: f32,
    },
    Playing,
    Ended,
    Failed,
}

impl FurnitureProgress {
    pub fn phase(self) -> FurniturePhase {
        match self {
            Self::Inactive => FurniturePhase::Inactive,
            Self::Starting { .. } => FurniturePhase::Starting,
            Self::Playing => FurniturePhase::Playing,
            Self::Ended => FurniturePhase::Ended,
            Self::Failed => FurniturePhase::Failed,
        }
    }

    /// The progress after a tick of `dt` seconds. A graph that plays no single-play clip (a looping
    /// seat) stays starting until one plays, as long as the actor stays; past the transition
    /// timeout that is warned about once, since no graph data bounds a seat.
    pub fn observe(self, end: FurnitureEnd, single_play_left: Option<f32>, dt: f32) -> Self {
        match (self, end) {
            (Self::Starting { elapsed }, FurnitureEnd::ClipEnd) => match single_play_left {
                Some(left) if left > 0.0 => Self::Playing,
                Some(_) => Self::Ended,
                None => {
                    let before = elapsed;
                    let elapsed = before + dt;
                    if before <= TRANSITION_TIMEOUT_SECONDS && elapsed > TRANSITION_TIMEOUT_SECONDS
                    {
                        tracing::warn!(
                            "animation: the furniture graph played no single-play clip within \
                             {TRANSITION_TIMEOUT_SECONDS} s; the actor stays in its loop"
                        );
                    }
                    Self::Starting { elapsed }
                }
            },
            (Self::Playing, FurnitureEnd::ClipEnd) => match single_play_left {
                Some(left) if left > 0.0 => Self::Playing,
                Some(_) => Self::Ended,
                None => {
                    tracing::warn!(
                        "animation: the furniture single-play clip disappeared before ending"
                    );
                    Self::Failed
                }
            },
            (other, _) => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::test_support::SharedBuffer;

    fn starting() -> FurnitureProgress {
        FurnitureProgress::Starting { elapsed: 0.0 }
    }

    #[test]
    fn only_the_first_person_keyword_forces_first_person() {
        let keyword = |name: &str| name.to_owned();
        assert!(forces_first_person(&[
            keyword("000001:Fallout4.esm"),
            keyword(FORCE_FIRST_PERSON)
        ]));
        assert!(!forces_first_person(&[keyword("000001:Fallout4.esm")]));
        assert!(!forces_first_person(&[]));
    }

    #[test]
    fn a_clip_that_plays_is_playing_and_one_that_ran_out_has_ended() {
        let end = FurnitureEnd::ClipEnd;
        assert_eq!(
            starting().observe(end, Some(5.0), 0.1),
            FurnitureProgress::Playing
        );
        assert_eq!(
            FurnitureProgress::Playing.observe(end, Some(0.01), 0.1),
            FurnitureProgress::Playing
        );
        assert_eq!(
            FurnitureProgress::Playing.observe(end, Some(0.0), 0.1),
            FurnitureProgress::Ended
        );
        assert_eq!(
            FurnitureProgress::Playing.observe(end, None, 0.1),
            FurnitureProgress::Failed
        );
    }

    #[test]
    fn the_end_is_held() {
        let end = FurnitureEnd::ClipEnd;
        assert_eq!(
            FurnitureProgress::Ended.observe(end, Some(3.0), 0.1),
            FurnitureProgress::Ended
        );
        assert_eq!(
            FurnitureProgress::Failed.observe(end, Some(3.0), 0.1),
            FurnitureProgress::Failed
        );
        assert_eq!(
            FurnitureProgress::Inactive.observe(end, Some(3.0), 0.1),
            FurnitureProgress::Inactive
        );
    }

    #[test]
    fn a_graph_without_a_single_play_clip_stays_starting_past_the_timeout_and_warns_once() {
        let end = FurnitureEnd::ClipEnd;
        let log = SharedBuffer::default();
        let guard = log.capture("warn");
        let waiting = starting().observe(end, None, 1.0);
        let past = waiting.observe(end, None, TRANSITION_TIMEOUT_SECONDS);
        let later = past.observe(end, None, TRANSITION_TIMEOUT_SECONDS);
        drop(guard);

        assert_eq!(waiting, FurnitureProgress::Starting { elapsed: 1.0 });
        assert_eq!(
            past,
            FurnitureProgress::Starting {
                elapsed: 1.0 + TRANSITION_TIMEOUT_SECONDS
            }
        );
        assert!(matches!(later, FurnitureProgress::Starting { .. }));
        let warnings = log.drain();
        assert_eq!(warnings.matches("WARN").count(), 1, "{warnings}");
        assert!(
            warnings.contains("played no single-play clip within"),
            "{warnings}"
        );
    }

    #[test]
    fn a_single_play_clip_after_a_long_seat_is_still_followed_to_its_end() {
        let end = FurnitureEnd::ClipEnd;
        let seated = starting().observe(end, None, 3.0 * TRANSITION_TIMEOUT_SECONDS);

        let exiting = seated.observe(end, Some(22.0), 0.1);

        assert_eq!(exiting, FurnitureProgress::Playing);
        assert_eq!(
            exiting.observe(end, Some(0.0), 0.1),
            FurnitureProgress::Ended
        );
    }

    #[test]
    fn the_phases_are_the_callers_view_of_the_progress() {
        assert_eq!(
            FurnitureProgress::Inactive.phase(),
            FurniturePhase::Inactive
        );
        assert_eq!(starting().phase(), FurniturePhase::Starting);
        assert_eq!(FurnitureProgress::Playing.phase(), FurniturePhase::Playing);
        assert_eq!(FurnitureProgress::Ended.phase(), FurniturePhase::Ended);
        assert_eq!(FurnitureProgress::Failed.phase(), FurniturePhase::Failed);
    }
}
