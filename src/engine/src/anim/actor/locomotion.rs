use super::bindings::GraphBindings;
use super::inputs::LocomotionSignals;

/// The locomotion state the graphs only learn through edges (start and stop events), kept between
/// ticks, and the speed smoothing the graphs leave to the caller.
#[derive(Clone, Debug, Default)]
pub(super) struct LocomotionTracker {
    /// Graph units.
    smoothed_speed: f32,
    moving: bool,
    sprinting: bool,
    sneaking: bool,
    airborne: bool,
}

impl LocomotionTracker {
    /// Appends this tick's variable writes (by name, in graph units) and events.
    pub fn update(
        &mut self,
        bindings: &GraphBindings,
        signals: &LocomotionSignals,
        jump: bool,
        dt: f32,
        writes: &mut Vec<(&'static str, f32)>,
        events: &mut Vec<&'static str>,
    ) {
        let locomotion = &bindings.locomotion;
        // The smoothed speed carries over between ticks: an infinite speed would poison it for good.
        let speed = if signals.speed.is_finite() {
            signals.speed.max(0.0) * locomotion.speed_scale
        } else {
            0.0
        };
        self.smoothed_speed += (speed - self.smoothed_speed)
            * smoothing_factor(dt, locomotion.speed_smoothing_seconds);

        let moving = speed > locomotion.moving_threshold;
        edge(
            &mut self.moving,
            moving,
            locomotion.move_start,
            locomotion.move_stop,
            events,
        );
        edge(
            &mut self.sprinting,
            signals.sprinting,
            locomotion.sprint_start,
            locomotion.sprint_stop,
            events,
        );
        edge(
            &mut self.sneaking,
            signals.sneaking,
            locomotion.sneak_start,
            locomotion.sneak_stop,
            events,
        );
        if jump && !self.airborne {
            self.airborne = true;
            events.push(locomotion.jump_start);
        } else if !signals.grounded && !self.airborne {
            self.airborne = true;
            events.push(locomotion.jump_fall);
        } else if signals.grounded && self.airborne && !jump {
            self.airborne = false;
            events.push(locomotion.jump_land);
        }

        writes.extend(
            locomotion
                .speed_variables
                .iter()
                .map(|&name| (name, self.smoothed_speed)),
        );
        writes.extend(
            locomotion
                .direction_variables
                .iter()
                .map(|&name| (name, signals.direction.rem_euclid(1.0))),
        );
        let look = &bindings.look;
        writes.extend(
            look.turn_input_variables
                .iter()
                .map(|&name| (name, signals.turn_input * look.input_scale)),
        );
        writes.extend(
            look.pitch_input_variables
                .iter()
                .map(|&name| (name, signals.pitch_input * look.input_scale)),
        );
        writes.extend(
            look.turn_left_rate_variables
                .iter()
                .map(|&name| (name, -signals.turn_rate * look.rate_scale)),
        );
        let jump_sync = if self.airborne {
            locomotion.jump_sync_falling
        } else {
            locomotion.jump_sync_grounded
        };
        writes.extend([
            (locomotion.moving_sync, flag(self.moving)),
            (locomotion.sprint_variable, flag(self.sprinting)),
            (locomotion.sprint_sync, flag(self.sprinting)),
            (locomotion.sneak_variable, flag(self.sneaking)),
            (locomotion.airborne_variable, flag(self.airborne)),
            (locomotion.jump_sync, jump_sync as f32),
        ]);
    }
}

/// How far a first-order lag with time constant `seconds` closes the gap in `dt`.
fn smoothing_factor(dt: f32, seconds: f32) -> f32 {
    if seconds <= 0.0 {
        1.0
    } else {
        1.0 - (-dt.max(0.0) / seconds).exp()
    }
}

fn edge(
    state: &mut bool,
    now: bool,
    rising: &'static str,
    falling: &'static str,
    events: &mut Vec<&'static str>,
) {
    if *state != now {
        *state = now;
        events.push(if now { rising } else { falling });
    }
}

fn flag(value: bool) -> f32 {
    if value { 1.0 } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::actor::first_person::FIRST_PERSON_BINDINGS;

    const DT: f32 = 1.0 / 60.0;

    fn grounded(speed: f32) -> LocomotionSignals {
        LocomotionSignals {
            speed,
            grounded: true,
            ..LocomotionSignals::default()
        }
    }

    fn airborne(speed: f32) -> LocomotionSignals {
        LocomotionSignals {
            grounded: false,
            ..grounded(speed)
        }
    }

    /// Runs the tracker over `steps` (signals, jump) and returns each step's events.
    fn events_of(steps: &[(LocomotionSignals, bool)]) -> Vec<Vec<&'static str>> {
        let mut tracker = LocomotionTracker::default();
        steps
            .iter()
            .map(|(signals, jump)| {
                let mut events = Vec::new();
                tracker.update(
                    &FIRST_PERSON_BINDINGS,
                    signals,
                    *jump,
                    DT,
                    &mut Vec::new(),
                    &mut events,
                );
                events
            })
            .collect()
    }

    #[test]
    fn starting_and_stopping_are_sent_once_on_the_change() {
        let events = events_of(&[
            (grounded(0.0), false),
            (grounded(30.0), false),
            (grounded(30.0), false),
            (grounded(0.0), false),
        ]);
        assert_eq!(
            events,
            [vec![], vec!["moveStart"], vec![], vec!["moveStop"]]
        );
    }

    #[test]
    fn a_jump_from_a_run_starts_as_any_jump_and_lands_without_a_fall_event() {
        let events = events_of(&[
            (grounded(30.0), false),
            (airborne(30.0), true),
            (airborne(30.0), false),
            (grounded(30.0), false),
        ]);
        assert_eq!(
            events,
            [
                vec!["moveStart"],
                vec!["jumpStart"],
                vec![],
                vec!["jumpLand"]
            ]
        );
    }

    #[test]
    fn leaving_the_ground_without_a_jump_falls() {
        let events = events_of(&[
            (grounded(0.0), false),
            (grounded(0.0), true),
            (grounded(0.0), false),
            (airborne(0.0), false),
            (grounded(0.0), false),
        ]);
        assert_eq!(
            events,
            [
                vec![],
                vec!["jumpStart"],
                vec!["jumpLand"],
                vec!["jumpFall"],
                vec!["jumpLand"]
            ]
        );
    }

    /// The first-person look variables one tick of `signals` writes, by name.
    fn look_writes(signals: LocomotionSignals) -> impl Fn(&str) -> f32 {
        let mut writes = Vec::new();
        LocomotionTracker::default().update(
            &FIRST_PERSON_BINDINGS,
            &signals,
            false,
            DT,
            &mut writes,
            &mut Vec::new(),
        );
        move |variable: &str| {
            writes
                .iter()
                .find(|(name, _)| *name == variable)
                .unwrap_or_else(|| panic!("{variable} is not written: {writes:?}"))
                .1
        }
    }

    /// Logged in the original's graph: `fControllerXRaw` and `fControllerYRaw` reach ±100 at a
    /// full input, right and up positive.
    #[test]
    fn the_look_input_reaches_the_controller_variables_with_100_at_a_full_input() {
        for (turn_input, pitch_input) in [(1.0, -1.0), (-0.35, 0.45), (0.0, 0.0)] {
            let written = look_writes(LocomotionSignals {
                turn_input,
                pitch_input,
                ..grounded(0.0)
            });
            assert_eq!(written("fControllerXRaw"), 100.0 * turn_input);
            assert_eq!(written("fControllerYRaw"), 100.0 * pitch_input);
        }
    }

    /// Logged in the original's graph: `TurnDelta` is minus the turn rate in degrees per second.
    #[test]
    fn turn_delta_is_minus_the_turn_rate_in_degrees_per_second() {
        for turn_rate in [1.0_f32, -0.5] {
            let written = look_writes(LocomotionSignals {
                turn_rate,
                ..grounded(0.0)
            });
            let expected = -turn_rate.to_degrees();
            assert!(
                (written("TurnDelta") - expected).abs() < 1e-4,
                "{turn_rate} rad/s: {}",
                written("TurnDelta")
            );
        }
    }

    #[test]
    fn speed_reaches_the_graph_smoothed_and_in_graph_units() {
        let mut tracker = LocomotionTracker::default();
        let mut writes = Vec::new();
        for _ in 0..120 {
            writes.clear();
            tracker.update(
                &FIRST_PERSON_BINDINGS,
                &grounded(20.0),
                false,
                DT,
                &mut writes,
                &mut Vec::new(),
            );
        }
        let speed = writes
            .iter()
            .find(|(name, _)| *name == "FirstPersonSpeedSmoothed")
            .unwrap()
            .1;
        assert!((speed - 200.0).abs() < 0.1, "{speed}");

        let mut first = Vec::new();
        LocomotionTracker::default().update(
            &FIRST_PERSON_BINDINGS,
            &grounded(20.0),
            false,
            DT,
            &mut first,
            &mut Vec::new(),
        );
        let first_speed = first.iter().find(|(name, _)| *name == "Speed").unwrap().1;
        assert!(first_speed > 0.0 && first_speed < 200.0, "{first_speed}");
    }
}
