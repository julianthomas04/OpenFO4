//! Runs a debug quest script over time: the commands in written order, a `wait` holding back
//! the ones after it.

use std::collections::VecDeque;

use super::debug_commands::{DebugCommandError, DebugQuestCommand};
use crate::sim::SimWorld;

/// What the runner needs to know about one frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DebugFrame {
    /// The player can see the world: no loading screen or fade covers it.
    pub world_shown: bool,
    /// The Pip-Boy is open; nothing else counts as a pause.
    pub paused: bool,
    /// Seconds the frame took.
    pub dt: f32,
}

impl DebugFrame {
    /// A frame that counts for a `wait`: the world is shown and not paused.
    fn counts(self) -> bool {
        self.world_shown && !self.paused
    }

    /// The seconds the frame adds to the game time and to a `wait`: none for a frame that does
    /// not count or a frame time that is not a positive number.
    fn counted_seconds(self) -> f64 {
        if self.counts() && self.dt.is_finite() && self.dt > 0.0 {
            f64::from(self.dt)
        } else {
            0.0
        }
    }
}

/// When the commands before the first `wait` run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeadingGate {
    /// On the first tick, which the caller makes at the beginning of the new game.
    NewGame,
    /// On the first frame that counts, like the commands after a `wait`.
    WorldShown,
}

/// The timing of the leading commands the switch uses; the one place that decides it.
pub const LEADING_GATE: LeadingGate = LeadingGate::NewGame;

fn gate_open(after_wait: bool, leading: LeadingGate, frame: DebugFrame) -> bool {
    match (after_wait, leading) {
        (false, LeadingGate::NewGame) => true,
        (false, LeadingGate::WorldShown) | (true, _) => frame.counts(),
    }
}

/// Where a command runs.
pub trait DebugCommandTarget {
    fn run_command(&mut self, command: &DebugQuestCommand) -> Result<(), DebugCommandError>;
}

impl DebugCommandTarget for SimWorld {
    fn run_command(&mut self, command: &DebugQuestCommand) -> Result<(), DebugCommandError> {
        self.run_quest_debug(command)
    }
}

/// A script being run. Call [`tick`](Self::tick) once a frame, the first time at the beginning
/// of the new game.
///
/// The commands before the first `wait` run on that first tick. A `wait` holds back the commands
/// after it until the given seconds of frames that count have passed; `wait 0` lets the next
/// frame that counts through. All commands that are due on one frame run on it, in written order.
#[derive(Debug)]
pub struct DebugQuestRunner {
    leading: LeadingGate,
    steps: VecDeque<Result<DebugQuestCommand, DebugCommandError>>,
    after_wait: bool,
    wait_left: Option<f64>,
    frames: u64,
    game_seconds: f64,
}

impl DebugQuestRunner {
    pub fn new(script: &str) -> Self {
        Self::with_leading_gate(script, LEADING_GATE)
    }

    pub fn with_leading_gate(script: &str, leading: LeadingGate) -> Self {
        Self {
            leading,
            steps: super::debug_commands::parse_debug_script(script).into(),
            after_wait: false,
            wait_left: None,
            frames: 0,
            game_seconds: 0.0,
        }
    }

    pub fn is_finished(&self) -> bool {
        self.steps.is_empty() && self.wait_left.is_none()
    }

    pub fn tick(&mut self, target: &mut impl DebugCommandTarget, frame: DebugFrame) {
        self.game_seconds += frame.counted_seconds();
        self.advance_wait(frame);
        while self.wait_left.is_none() && gate_open(self.after_wait, self.leading, frame) {
            let Some(step) = self.steps.pop_front() else {
                break;
            };
            match step {
                Ok(DebugQuestCommand::Wait(duration)) => {
                    self.after_wait = true;
                    self.wait_left = Some(duration.as_secs_f64());
                    self.log("wait", &format!("{duration:?}"));
                }
                Ok(command) => self.run(target, &command),
                Err(error) => tracing::warn!(
                    "quests: debug command failed at frame {}, game time {:.3} s: {error}",
                    self.frames,
                    self.game_seconds
                ),
            }
        }
        self.frames += 1;
    }

    fn advance_wait(&mut self, frame: DebugFrame) {
        let Some(left) = self.wait_left else {
            return;
        };
        let left = left - frame.counted_seconds();
        self.wait_left = (left > 0.0).then_some(left);
    }

    fn run(&self, target: &mut impl DebugCommandTarget, command: &DebugQuestCommand) {
        self.log("run", &format!("{command:?}"));
        if let Err(error) = target.run_command(command) {
            tracing::warn!(
                "quests: debug command {command:?} failed at frame {}, game time {:.3} s: {error}",
                self.frames,
                self.game_seconds
            );
        }
    }

    fn log(&self, what: &str, command: &str) {
        tracing::info!(
            "quests: debug {what} {command} at frame {}, game time {:.3} s",
            self.frames,
            self.game_seconds
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Recorder {
        ran: Vec<DebugQuestCommand>,
        refuse: Option<DebugQuestCommand>,
    }

    impl DebugCommandTarget for Recorder {
        fn run_command(&mut self, command: &DebugQuestCommand) -> Result<(), DebugCommandError> {
            self.ran.push(command.clone());
            if self.refuse.as_ref() == Some(command) {
                return Err(DebugCommandError::Refused("no".into()));
            }
            Ok(())
        }
    }

    const SHOWN: DebugFrame = DebugFrame {
        world_shown: true,
        paused: false,
        dt: 0.25,
    };
    const HIDDEN: DebugFrame = DebugFrame {
        world_shown: false,
        ..SHOWN
    };
    const PAUSED: DebugFrame = DebugFrame {
        paused: true,
        ..SHOWN
    };

    fn start(quest: &str) -> DebugQuestCommand {
        DebugQuestCommand::Start(quest.into())
    }

    fn ran_after(script: &str, frames: &[DebugFrame]) -> Vec<Vec<DebugQuestCommand>> {
        let mut runner = DebugQuestRunner::new(script);
        let mut recorder = Recorder::default();
        frames
            .iter()
            .map(|frame| {
                runner.tick(&mut recorder, *frame);
                std::mem::take(&mut recorder.ran)
            })
            .collect()
    }

    #[test]
    fn the_leading_commands_wait_for_the_world_when_the_gate_says_so() {
        let mut runner = DebugQuestRunner::with_leading_gate("start A", LeadingGate::WorldShown);
        let mut recorder = Recorder::default();

        runner.tick(&mut recorder, HIDDEN);
        assert_eq!(recorder.ran, []);
        runner.tick(&mut recorder, SHOWN);

        assert_eq!(recorder.ran, [start("A")]);
    }

    #[test]
    fn a_script_without_a_wait_runs_whole_on_the_first_tick_even_while_the_world_is_hidden() {
        let ran = ran_after("start A; start B; start C", &[HIDDEN, SHOWN]);

        assert_eq!(ran, [vec![start("A"), start("B"), start("C")], vec![]]);
    }

    #[test]
    fn the_commands_after_a_wait_run_when_the_seconds_have_passed_in_written_order() {
        let ran = ran_after(
            "start A; wait 0.5; start B; start C",
            &[SHOWN, SHOWN, SHOWN, SHOWN],
        );

        assert_eq!(
            ran,
            [
                vec![start("A")],
                vec![],
                vec![start("B"), start("C")],
                vec![]
            ]
        );
    }

    #[test]
    fn commands_between_two_waits_run_on_one_frame() {
        let ran = ran_after(
            "wait 0.25; start A; start B; wait 0.25; start C",
            &[SHOWN, SHOWN, SHOWN],
        );

        assert_eq!(
            ran,
            [vec![], vec![start("A"), start("B")], vec![start("C")]]
        );
    }

    #[test]
    fn a_wait_of_zero_lets_the_next_frame_through_and_not_the_same_one() {
        let ran = ran_after("start A; wait 0; start B", &[SHOWN, SHOWN]);

        assert_eq!(ran, [vec![start("A")], vec![start("B")]]);
    }

    #[test]
    fn a_wait_counts_only_frames_with_the_world_shown_and_not_paused() {
        let ran = ran_after("wait 0.5; start A", &[SHOWN, HIDDEN, PAUSED, SHOWN, SHOWN]);

        assert_eq!(ran, [vec![], vec![], vec![], vec![], vec![start("A")]]);
    }

    #[test]
    fn a_wait_of_zero_does_not_let_a_hidden_or_paused_frame_through() {
        let ran = ran_after("wait 0; start A", &[SHOWN, HIDDEN, PAUSED, SHOWN]);

        assert_eq!(ran, [vec![], vec![], vec![], vec![start("A")]]);
    }

    #[test]
    fn a_command_that_fails_or_does_not_parse_does_not_stop_the_ones_after_it() {
        let mut runner = DebugQuestRunner::new("start A; frobnicate; start B");
        let mut recorder = Recorder {
            refuse: Some(start("A")),
            ..Recorder::default()
        };

        runner.tick(&mut recorder, SHOWN);

        assert_eq!(recorder.ran, [start("A"), start("B")]);
        assert!(runner.is_finished());
    }

    #[test]
    fn the_runner_is_finished_only_after_its_last_wait_has_passed() {
        let mut runner = DebugQuestRunner::new("start A; wait 0.25");
        let mut recorder = Recorder::default();

        runner.tick(&mut recorder, SHOWN);
        assert!(!runner.is_finished());
        runner.tick(&mut recorder, SHOWN);

        assert!(runner.is_finished());
    }

    #[test]
    fn a_wait_does_not_end_on_a_frame_time_that_is_not_a_positive_number() {
        for dt in [f32::NAN, -10.0, f32::INFINITY, f32::NEG_INFINITY] {
            let mut runner = DebugQuestRunner::new("wait 5; start A");
            let mut recorder = Recorder::default();
            let odd = DebugFrame { dt, ..SHOWN };

            runner.tick(&mut recorder, SHOWN);
            runner.tick(&mut recorder, odd);
            runner.tick(&mut recorder, odd);

            assert_eq!(recorder.ran, [], "dt {dt}");
            assert!(!runner.is_finished(), "dt {dt}");
        }
    }
}
