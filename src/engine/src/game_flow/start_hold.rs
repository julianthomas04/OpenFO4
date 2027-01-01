//! A debug start keeps the world hidden until the player is seated, the start ends or the hold
//! gives up: shown earlier, the player stands in front of the furniture.

/// Seconds of load time after which the hold gives up and the world is revealed with a warning.
/// Not a game value: chosen above the debug runner's own patience and below the load's
/// no-progress timeout.
pub const REVEAL_HOLD_PATIENCE_SECONDS: f64 = 75.0;

/// What a frame knows of an armed debug start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartProgress {
    leading_unrun: bool,
    stage_work_in_flight: bool,
    occupies_furniture: bool,
}

impl StartProgress {
    pub fn new(leading_unrun: bool, stage_work_in_flight: bool, occupies_furniture: bool) -> Self {
        Self {
            leading_unrun,
            stage_work_in_flight,
            occupies_furniture,
        }
    }
}

/// Holds the reveal while an armed debug start is in progress. Ends once, for one of three
/// reasons, and never holds again.
#[derive(Debug, Clone, Default)]
pub struct StartHold {
    first_pending: Option<f64>,
    ended: bool,
}

impl StartHold {
    /// Whether the reveal is held on the frame at `now` seconds into the load. `None` is a load
    /// with no armed debug start.
    pub fn holds(&mut self, progress: Option<StartProgress>, now: f64) -> bool {
        if self.ended {
            return false;
        }
        let Some(progress) = progress else {
            return false;
        };
        if progress.occupies_furniture {
            self.ended = true;
            tracing::info!("the debug start put the player into furniture; the world is revealed");
            return false;
        }
        if !progress.leading_unrun && !progress.stage_work_in_flight {
            self.ended = true;
            tracing::info!(
                "the debug start ended without putting the player into furniture; the world is revealed"
            );
            return false;
        }
        let first_pending = *self.first_pending.get_or_insert(now);
        if now - first_pending >= REVEAL_HOLD_PATIENCE_SECONDS {
            self.ended = true;
            tracing::warn!(
                "the debug start has not put the player into furniture after {REVEAL_HOLD_PATIENCE_SECONDS} s \
                 (leading commands unrun: {}, stage work in flight: {}); the world is revealed",
                progress.leading_unrun,
                progress.stage_work_in_flight
            );
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::test_support::SharedBuffer;
    use crate::sim::quests::HOLD_GIVE_UP_SECONDS;

    const PATIENCE: f64 = REVEAL_HOLD_PATIENCE_SECONDS;

    fn progress(
        leading_unrun: bool,
        stage_work_in_flight: bool,
        occupies_furniture: bool,
    ) -> StartProgress {
        StartProgress::new(leading_unrun, stage_work_in_flight, occupies_furniture)
    }

    fn pending() -> StartProgress {
        progress(false, true, false)
    }

    fn lines_of(level: &str, run: impl FnOnce()) -> Vec<String> {
        let log = SharedBuffer::default();
        let guard = log.capture(level);
        run();
        drop(guard);
        log.drain().lines().map(str::to_owned).collect()
    }

    #[test]
    fn an_armed_start_holds_exactly_while_it_is_unfinished_and_the_player_is_not_in_furniture() {
        for leading_unrun in [false, true] {
            for stage_work_in_flight in [false, true] {
                for occupies_furniture in [false, true] {
                    let held = StartHold::default().holds(
                        Some(progress(
                            leading_unrun,
                            stage_work_in_flight,
                            occupies_furniture,
                        )),
                        0.0,
                    );

                    assert_eq!(
                        held,
                        !occupies_furniture && (leading_unrun || stage_work_in_flight),
                        "unrun {leading_unrun}, in flight {stage_work_in_flight}, \
                         occupies {occupies_furniture}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_load_with_no_armed_start_is_never_held() {
        let mut hold = StartHold::default();

        assert!(!hold.holds(None, 0.0));
        assert!(!hold.holds(None, PATIENCE * 2.0));
    }

    #[test]
    fn a_hold_that_waited_stays_until_the_player_is_in_furniture_and_then_never_returns() {
        let mut hold = StartHold::default();
        assert!(hold.holds(Some(pending()), 0.0));
        assert!(hold.holds(Some(progress(true, false, false)), 1.0));

        let after_seat = hold.holds(Some(progress(false, true, true)), 2.0);
        let work_again = hold.holds(Some(pending()), 3.0);

        assert!(!after_seat);
        assert!(!work_again);
    }

    #[test]
    fn a_start_that_ends_without_seating_releases_the_hold_for_good() {
        let mut hold = StartHold::default();
        assert!(hold.holds(Some(pending()), 0.0));

        let finished = hold.holds(Some(progress(false, false, false)), 1.0);
        let work_again = hold.holds(Some(pending()), 2.0);

        assert!(!finished);
        assert!(!work_again);
    }

    #[test]
    fn the_hold_gives_up_when_the_patience_since_its_first_pending_frame_has_passed() {
        let mut hold = StartHold::default();
        let first = 10.0;
        assert!(hold.holds(Some(pending()), first));

        let just_before = hold.holds(Some(pending()), first + PATIENCE - 0.001);
        let at_patience = hold.holds(Some(pending()), first + PATIENCE);
        let later = hold.holds(Some(pending()), first + PATIENCE + 1.0);

        assert!(just_before);
        assert!(!at_patience);
        assert!(!later);
    }

    #[test]
    fn the_patience_counts_from_the_first_pending_frame_not_from_the_start_of_the_load() {
        let mut hold = StartHold::default();
        assert!(!hold.holds(None, 0.0));

        assert!(hold.holds(Some(pending()), PATIENCE * 2.0));
        assert!(hold.holds(Some(pending()), PATIENCE * 2.0 + PATIENCE - 0.001));
    }

    #[test]
    fn giving_up_warns_once_naming_what_is_still_pending() {
        let mut hold = StartHold::default();
        let warnings = lines_of("warn", || {
            hold.holds(Some(progress(true, false, false)), 0.0);
            hold.holds(Some(progress(true, false, false)), PATIENCE);
            hold.holds(Some(progress(true, false, false)), PATIENCE + 1.0);
        });

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].ends_with(
                "the debug start has not put the player into furniture after 75 s \
                 (leading commands unrun: true, stage work in flight: false); the world is revealed"
            ),
            "{warnings:?}"
        );
    }

    #[test]
    fn releasing_for_the_seat_or_for_the_end_of_the_start_is_logged_once_and_is_no_warning() {
        let mut seated = StartHold::default();
        let mut ended = StartHold::default();

        let (seat_lines, seat_warnings) = (
            lines_of("info", || {
                seated.holds(Some(pending()), 0.0);
                seated.holds(Some(progress(false, true, true)), 1.0);
                seated.holds(Some(progress(false, true, true)), 2.0);
            }),
            lines_of("warn", || {
                seated.holds(Some(progress(false, true, true)), 3.0);
            }),
        );
        let end_lines = lines_of("info", || {
            ended.holds(Some(pending()), 0.0);
            ended.holds(Some(progress(false, false, false)), 1.0);
            ended.holds(Some(progress(false, false, false)), 2.0);
        });

        assert_eq!(seat_lines.len(), 1, "{seat_lines:?}");
        assert!(
            seat_lines[0]
                .ends_with("the debug start put the player into furniture; the world is revealed"),
            "{seat_lines:?}"
        );
        assert!(seat_warnings.is_empty(), "{seat_warnings:?}");
        assert_eq!(end_lines.len(), 1, "{end_lines:?}");
        assert!(
            end_lines[0].ends_with("the debug start ended without putting the player into furniture; the world is revealed"),
            "{end_lines:?}"
        );
    }

    #[test]
    fn the_patience_lies_between_the_debug_runners_and_the_loads_no_progress_timeout() {
        assert!([HOLD_GIVE_UP_SECONDS, PATIENCE].is_sorted_by(|sooner, later| sooner < later));
        assert!(PATIENCE < f64::from(super::super::NO_PROGRESS_TIMEOUT_SECONDS));
    }
}
