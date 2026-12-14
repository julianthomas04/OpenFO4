//! Turns a timeline into the input of each frame: the events whose time the replay clock has
//! reached, and the part of every running look that falls into the frame.

use winit::keyboard::KeyCode;

use super::timeline::{AngleAxis, Event, RecordEdge, TimedEvent, Timeline};

/// A timeline event that happens at one instant.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Key { code: KeyCode, pressed: bool },
    Angle { axis: AngleAxis, degrees: f64 },
    Mouse(MouseAction),
    Record(RecordEdge),
    Screenshot(String),
    End,
}

/// Mouse input the window would deliver as one event.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MouseAction {
    Wheel { lines: f64 },
    Pointer { x: f64, y: f64 },
}

/// The input of one frame: the instant events in timeline order, then the view turn the running
/// looks add up to over the frame.
#[derive(Debug, Default, PartialEq)]
pub struct FrameInput {
    pub actions: Vec<Action>,
    pub look_right_deg: f64,
    pub look_up_deg: f64,
}

#[derive(Debug)]
struct RunningLook {
    start_s: f64,
    over_s: f64,
    right_deg: f64,
    up_deg: f64,
    /// The share of the look already handed out, 0 to 1.
    applied: f64,
}

impl RunningLook {
    fn share_at(&self, now_s: f64) -> f64 {
        if self.over_s == 0.0 {
            1.0
        } else {
            ((now_s - self.start_s) / self.over_s).clamp(0.0, 1.0)
        }
    }
}

pub struct Scheduler {
    events: Vec<TimedEvent>,
    next: usize,
    looks: Vec<RunningLook>,
    ended: bool,
}

impl Scheduler {
    pub fn new(timeline: &Timeline) -> Self {
        Self {
            events: timeline.events().to_vec(),
            next: 0,
            looks: Vec::new(),
            ended: false,
        }
    }

    /// The input from the previous call up to `now_s` seconds of replay time: every event at or
    /// before `now_s` not handed out yet, and of every look the share of its duration that has
    /// passed since. Nothing is handed out after `end`.
    pub fn advance_to(&mut self, now_s: f64) -> FrameInput {
        let mut input = FrameInput::default();
        if self.ended {
            return input;
        }
        while !self.ended {
            let Some(timed) = self
                .events
                .get(self.next)
                .filter(|timed| timed.at_s <= now_s)
            else {
                break;
            };
            self.next += 1;
            let action = match &timed.event {
                Event::Look {
                    right_deg,
                    up_deg,
                    over_s,
                } => {
                    self.looks.push(RunningLook {
                        start_s: timed.at_s,
                        over_s: *over_s,
                        right_deg: *right_deg,
                        up_deg: *up_deg,
                        applied: 0.0,
                    });
                    continue;
                }
                Event::Key { code, pressed } => Action::Key {
                    code: *code,
                    pressed: *pressed,
                },
                Event::Angle { axis, degrees } => Action::Angle {
                    axis: *axis,
                    degrees: *degrees,
                },
                Event::Wheel { lines } => Action::Mouse(MouseAction::Wheel { lines: *lines }),
                Event::Pointer { x, y } => Action::Mouse(MouseAction::Pointer { x: *x, y: *y }),
                Event::Record(edge) => Action::Record(*edge),
                Event::Screenshot(name) => Action::Screenshot(name.clone()),
                Event::End => {
                    self.ended = true;
                    Action::End
                }
            };
            input.actions.push(action);
        }
        for look in &mut self.looks {
            let share = look.share_at(now_s);
            let step = share - look.applied;
            look.applied = share;
            input.look_right_deg += look.right_deg * step;
            input.look_up_deg += look.up_deg * step;
        }
        self.looks.retain(|look| look.applied < 1.0);
        input
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rendering::shot::replay::timeline::{HEADER, parse_timeline};

    fn scheduler(body: &str) -> Scheduler {
        Scheduler::new(&parse_timeline(&format!("{HEADER}\n{body}")).unwrap())
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    fn key(code: KeyCode, pressed: bool) -> Action {
        Action::Key { code, pressed }
    }

    #[test]
    fn a_held_key_goes_down_and_up_in_the_frames_that_reach_its_times() {
        let mut schedule = scheduler("0.3 key KeyW down\n4.3 key KeyW up\n5 end");
        assert_eq!(schedule.advance_to(0.29), FrameInput::default());
        assert_eq!(
            schedule.advance_to(0.31).actions,
            [key(KeyCode::KeyW, true)]
        );
        assert_eq!(schedule.advance_to(4.29), FrameInput::default());
        assert_eq!(
            schedule.advance_to(4.3).actions,
            [key(KeyCode::KeyW, false)],
            "a time is reached inclusively"
        );
        assert_eq!(schedule.advance_to(4.9), FrameInput::default());
    }

    #[test]
    fn a_tap_shorter_than_a_frame_keeps_both_edges_in_order() {
        let mut schedule = scheduler("1 key KeyR down\n1.05 key KeyR up\n2 end");
        assert_eq!(
            schedule.advance_to(1.07).actions,
            [key(KeyCode::KeyR, true), key(KeyCode::KeyR, false)]
        );
    }

    #[test]
    fn events_at_time_zero_come_with_the_first_frame() {
        let mut schedule =
            scheduler("0 record start\n0 key Tab down\n1 key Tab up\n1 record stop\n1 end");
        assert_eq!(
            schedule.advance_to(0.0).actions,
            [Action::Record(RecordEdge::Start), key(KeyCode::Tab, true)]
        );
    }

    #[test]
    fn a_look_is_spread_over_its_duration_in_proportion_to_each_frame() {
        let mut schedule = scheduler("1 look 90 -30 3\n10 end");
        let first = schedule.advance_to(1.0);
        assert!(close(first.look_right_deg, 0.0));
        let quarter = schedule.advance_to(1.75);
        assert!(close(quarter.look_right_deg, 22.5), "{quarter:?}");
        assert!(close(quarter.look_up_deg, -7.5), "{quarter:?}");
        let rest = schedule.advance_to(3.25);
        assert!(close(rest.look_right_deg, 45.0), "{rest:?}");
        let beyond = schedule.advance_to(5.0);
        assert!(
            close(beyond.look_right_deg, 22.5),
            "only what is left of the look: {beyond:?}"
        );
        assert!(close(schedule.advance_to(6.0).look_right_deg, 0.0));
    }

    #[test]
    fn uneven_frames_hand_out_exactly_the_whole_look() {
        let mut schedule = scheduler("0.01 look 264 0 3\n20 end");
        let mut now = 0.0;
        let mut total = 0.0;
        let mut step = 0.007;
        while now < 4.0 {
            now += step;
            step = if step > 0.03 { 0.007 } else { step * 1.9 };
            total += schedule.advance_to(now).look_right_deg;
        }
        assert!(close(total, 264.0), "{total}");
    }

    #[test]
    fn a_look_over_no_time_turns_at_once_and_overlapping_looks_add_up() {
        let mut schedule = scheduler("1 look 10 0 0\n1 look 0 4 2\n1.5 look 6 0 1\n9 end");
        let at_once = schedule.advance_to(1.0);
        assert!(close(at_once.look_right_deg, 10.0) && close(at_once.look_up_deg, 0.0));
        let both = schedule.advance_to(2.0);
        assert!(close(both.look_up_deg, 2.0), "{both:?}");
        assert!(close(both.look_right_deg, 3.0), "{both:?}");
    }

    #[test]
    fn a_look_that_starts_inside_a_frame_counts_only_from_its_start() {
        let mut schedule = scheduler("1 look 100 0 1\n9 end");
        schedule.advance_to(0.9);
        let frame = schedule.advance_to(1.1);
        assert!(close(frame.look_right_deg, 10.0), "{frame:?}");
    }

    #[test]
    fn a_wheel_and_a_pointer_move_come_as_instant_actions_in_timeline_order() {
        let mut schedule = scheduler("1 pointer 10 20\n1 wheel -2.5\n1.5 wheel 1\n9 end");
        assert_eq!(
            schedule.advance_to(1.2).actions,
            [
                Action::Mouse(MouseAction::Pointer { x: 10.0, y: 20.0 }),
                Action::Mouse(MouseAction::Wheel { lines: -2.5 })
            ]
        );
        assert_eq!(
            schedule.advance_to(1.5).actions,
            [Action::Mouse(MouseAction::Wheel { lines: 1.0 })]
        );
    }

    #[test]
    fn nothing_comes_after_the_end() {
        let mut schedule = scheduler("0 look 50 0 10\n1 screenshot a\n1 end");
        let last = schedule.advance_to(1.0);
        assert_eq!(
            last.actions,
            [Action::Screenshot("a".to_owned()), Action::End]
        );
        assert!(
            close(last.look_right_deg, 5.0),
            "the end frame still turns up to its time"
        );
        assert_eq!(schedule.advance_to(2.0), FrameInput::default());
    }
}
