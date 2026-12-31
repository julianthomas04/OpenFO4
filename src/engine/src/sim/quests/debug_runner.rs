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

    /// The seconds the frame took: none for a frame time that is not a positive number.
    fn elapsed_seconds(self) -> f64 {
        if self.dt.is_finite() && self.dt > 0.0 {
            f64::from(self.dt)
        } else {
            0.0
        }
    }

    /// The seconds the frame adds to the game time and to a `wait`: none for a frame that does
    /// not count.
    fn counted_seconds(self) -> f64 {
        if self.counts() {
            self.elapsed_seconds()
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

/// The commands that parse and run before the first `wait`.
fn count_leading_commands(steps: &VecDeque<Result<DebugQuestCommand, DebugCommandError>>) -> usize {
    steps
        .iter()
        .take_while(|step| !matches!(step, Ok(DebugQuestCommand::Wait(_))))
        .filter(|step| step.is_ok())
        .count()
}

fn gate_open(after_wait: bool, leading: LeadingGate, frame: DebugFrame) -> bool {
    match (after_wait, leading) {
        (false, LeadingGate::NewGame) => true,
        (false, LeadingGate::WorldShown) | (true, _) => frame.counts(),
    }
}

/// The seconds of frame time a held command waits for its target before it runs anyway. A bound of
/// this debug tool, not a game value: in the logs of our own engine, the startup fragments of the
/// slowest start ended 23.13 s after the new game began.
pub const HOLD_GIVE_UP_SECONDS: f64 = 60.0;

/// The seconds of frame time between two log lines about a held command.
pub const HOLD_WARN_INTERVAL_SECONDS: f64 = 10.0;

/// Where a command runs.
pub trait DebugCommandTarget {
    fn run_command(&mut self, command: &DebugQuestCommand) -> Result<(), DebugCommandError>;

    /// Why the target is not ready for command yet, or None when it is.
    fn held_by(&self, _command: &DebugQuestCommand) -> Option<String> {
        None
    }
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
    hold: Option<Hold>,
    /// The leading commands that did not run yet; none for a runner that waits for the world.
    leading_unrun: usize,
}

/// A command the target holds back, and for how long.
#[derive(Debug, Default)]
struct Hold {
    /// The seconds of frame time, whether or not the world is shown.
    seconds: f64,
    next_warning: f64,
}

impl DebugQuestRunner {
    pub fn new(script: &str) -> Self {
        Self::with_leading_gate(script, LEADING_GATE)
    }

    pub fn with_leading_gate(script: &str, leading: LeadingGate) -> Self {
        let steps: VecDeque<_> = super::debug_commands::parse_debug_script(script).into();
        let leading_unrun = match leading {
            LeadingGate::NewGame => count_leading_commands(&steps),
            LeadingGate::WorldShown => 0,
        };
        Self {
            leading,
            steps,
            after_wait: false,
            wait_left: None,
            frames: 0,
            game_seconds: 0.0,
            hold: None,
            leading_unrun,
        }
    }

    pub fn is_finished(&self) -> bool {
        self.steps.is_empty() && self.wait_left.is_none()
    }

    /// Whether commands before the first `wait` are still to run, without the world shown.
    pub fn leading_unrun(&self) -> bool {
        self.leading_unrun > 0
    }

    pub fn tick(&mut self, target: &mut impl DebugCommandTarget, frame: DebugFrame) {
        self.game_seconds += frame.counted_seconds();
        self.advance_wait(frame);
        let mut frame_time_unspent = true;
        while self.wait_left.is_none() && gate_open(self.after_wait, self.leading, frame) {
            if self.is_held(target, frame, &mut frame_time_unspent) {
                break;
            }
            let Some(step) = self.steps.pop_front() else {
                break;
            };
            match step {
                Ok(DebugQuestCommand::Wait(duration)) => {
                    self.after_wait = true;
                    self.wait_left = Some(duration.as_secs_f64());
                    self.log("wait", &format!("{duration:?}"));
                }
                Ok(command) => {
                    self.run(target, &command);
                    self.leading_unrun = self.leading_unrun.saturating_sub(1);
                }
                Err(error) => tracing::warn!(
                    "quests: debug command failed at frame {}, game time {:.3} s: {error}",
                    self.frames,
                    self.game_seconds
                ),
            }
        }
        self.frames += 1;
    }

    /// Whether the next command waits for its target. A command that waited for `HOLD_GIVE_UP_SECONDS`
    /// is let go with an error in the log. The frame's time counts for the first hold looked at in a
    /// tick only: a hold that starts after a command ran in the same tick starts at zero.
    fn is_held(
        &mut self,
        target: &impl DebugCommandTarget,
        frame: DebugFrame,
        frame_time_unspent: &mut bool,
    ) -> bool {
        let Some(Ok(command)) = self.steps.front() else {
            self.hold = None;
            return false;
        };
        let Some(reason) = target.held_by(command) else {
            self.hold = None;
            return false;
        };
        let hold = self.hold.get_or_insert_with(Hold::default);
        if std::mem::take(frame_time_unspent) {
            hold.seconds += frame.elapsed_seconds();
        }
        if hold.seconds >= HOLD_GIVE_UP_SECONDS {
            tracing::error!(
                "quests: debug command {command:?} still waited for {reason} after {:.1} s and runs now",
                hold.seconds
            );
            self.hold = None;
            return false;
        }
        if hold.seconds >= hold.next_warning {
            tracing::warn!(
                "quests: debug command {command:?} waits for {reason}, {:.1} s so far",
                hold.seconds
            );
            hold.next_warning = hold.seconds + HOLD_WARN_INTERVAL_SECONDS;
        }
        true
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
    use crate::audio::test_support::SharedBuffer;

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

    fn setstage(quest: &str, stage: i32) -> DebugQuestCommand {
        DebugQuestCommand::SetStage {
            quest: quest.into(),
            stage,
        }
    }

    #[test]
    fn the_leading_commands_are_unrun_until_the_first_tick_runs_them() {
        let mut runner = DebugQuestRunner::new("setstage Alpha 5; wait 1; setstage Beta 2");
        let mut recorder = Recorder::default();

        assert!(runner.leading_unrun());
        runner.tick(&mut recorder, HIDDEN);

        assert_eq!(recorder.ran, [setstage("Alpha", 5)]);
        assert!(!runner.leading_unrun());
    }

    #[test]
    fn the_leading_commands_stay_unrun_while_the_gate_waits_for_the_world() {
        let mut runner =
            DebugQuestRunner::with_leading_gate("setstage Alpha 5", LeadingGate::WorldShown);
        let mut recorder = Recorder::default();

        runner.tick(&mut recorder, HIDDEN);

        assert!(!runner.leading_unrun());
        assert_eq!(recorder.ran, []);
    }

    #[test]
    fn a_script_without_a_runnable_leading_command_has_none_unrun() {
        for script in [
            "wait 1; setstage Alpha 5",
            "frobnicate; wait 1; setstage Alpha 5",
            "",
        ] {
            assert!(!DebugQuestRunner::new(script).leading_unrun(), "{script:?}");
        }
    }

    #[test]
    fn commands_after_the_first_wait_are_not_leading_commands() {
        let mut runner = DebugQuestRunner::new("start A; wait 0.25; start B");
        let mut recorder = Recorder::default();

        runner.tick(&mut recorder, SHOWN);
        let unrun_after_the_first_tick = runner.leading_unrun();
        runner.tick(&mut recorder, SHOWN);

        assert_eq!(recorder.ran, [start("A"), start("B")]);
        assert!(!unrun_after_the_first_tick);
    }

    #[test]
    fn a_leading_command_that_does_not_parse_does_not_count_and_the_next_one_does() {
        let mut runner = DebugQuestRunner::new("frobnicate; start A");

        assert!(runner.leading_unrun());
        runner.tick(&mut Recorder::default(), SHOWN);

        assert!(!runner.leading_unrun());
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

    const HOLD_REASON: &str = "2 startup fragment calls queued, 1 stacks running";

    /// Holds the commands that name `Alpha` while `held` is set.
    #[derive(Default)]
    struct Gated {
        held: bool,
        ran: Vec<DebugQuestCommand>,
    }

    impl DebugCommandTarget for Gated {
        fn run_command(&mut self, command: &DebugQuestCommand) -> Result<(), DebugCommandError> {
            self.ran.push(command.clone());
            Ok(())
        }

        fn held_by(&self, command: &DebugQuestCommand) -> Option<String> {
            (self.held && command.quest() == Some("Alpha")).then(|| HOLD_REASON.to_owned())
        }
    }

    fn set_stage(quest: &str, stage: i32) -> DebugQuestCommand {
        DebugQuestCommand::SetStage {
            quest: quest.into(),
            stage,
        }
    }

    fn held_for(seconds: f64) -> DebugFrame {
        DebugFrame {
            dt: seconds as f32,
            ..HIDDEN
        }
    }

    #[test]
    fn a_command_waits_while_its_target_holds_it_and_runs_on_the_first_frame_it_does_not() {
        let mut runner = DebugQuestRunner::new("setstage Alpha 5");
        let mut target = Gated {
            held: true,
            ..Gated::default()
        };

        runner.tick(&mut target, SHOWN);
        runner.tick(&mut target, SHOWN);
        assert_eq!(target.ran, []);
        assert!(!runner.is_finished());

        target.held = false;
        runner.tick(&mut target, SHOWN);

        assert_eq!(target.ran, [set_stage("Alpha", 5)]);
        assert!(runner.is_finished());
    }

    #[test]
    fn a_held_command_holds_back_the_commands_after_it_in_written_order() {
        let mut runner = DebugQuestRunner::new("setstage Alpha 5; start Beta; setstage Alpha 6");
        let mut target = Gated {
            held: true,
            ..Gated::default()
        };

        runner.tick(&mut target, SHOWN);
        assert_eq!(target.ran, []);

        target.held = false;
        runner.tick(&mut target, SHOWN);

        assert_eq!(
            target.ran,
            [set_stage("Alpha", 5), start("Beta"), set_stage("Alpha", 6)]
        );
    }

    #[test]
    fn a_command_the_target_does_not_hold_runs_at_once() {
        let mut runner = DebugQuestRunner::new("start Beta; wait 0");
        let mut target = Gated {
            held: true,
            ..Gated::default()
        };

        runner.tick(&mut target, SHOWN);

        assert_eq!(target.ran, [start("Beta")]);
    }

    #[test]
    fn the_hold_ends_after_the_give_up_time_of_frame_time_whether_or_not_the_world_is_shown() {
        let mut runner = DebugQuestRunner::new("setstage Alpha 5");
        let mut target = Gated {
            held: true,
            ..Gated::default()
        };

        runner.tick(&mut target, held_for(HOLD_GIVE_UP_SECONDS - 1.0));
        assert_eq!(target.ran, [], "one second short");

        runner.tick(&mut target, DebugFrame { dt: 1.0, ..PAUSED });

        assert_eq!(target.ran, [set_stage("Alpha", 5)]);
    }

    #[test]
    fn the_next_held_command_gets_its_own_give_up_time() {
        let mut runner = DebugQuestRunner::new("setstage Alpha 5; setstage Alpha 6");
        let mut target = Gated {
            held: true,
            ..Gated::default()
        };

        runner.tick(&mut target, held_for(HOLD_GIVE_UP_SECONDS));
        assert_eq!(target.ran, [set_stage("Alpha", 5)]);

        runner.tick(&mut target, held_for(1.0));
        assert_eq!(
            target.ran,
            [set_stage("Alpha", 5)],
            "the clock started anew"
        );

        runner.tick(&mut target, held_for(HOLD_GIVE_UP_SECONDS));
        assert_eq!(target.ran, [set_stage("Alpha", 5), set_stage("Alpha", 6)]);
    }

    #[test]
    fn a_hold_the_target_ended_does_not_count_toward_the_next_command() {
        let mut runner = DebugQuestRunner::new("setstage Alpha 5; wait 0; setstage Alpha 6");
        let mut target = Gated {
            held: true,
            ..Gated::default()
        };
        runner.tick(&mut target, held_for(HOLD_GIVE_UP_SECONDS - 1.0));
        target.held = false;
        runner.tick(&mut target, SHOWN);

        target.held = true;
        runner.tick(&mut target, DebugFrame { dt: 1.0, ..SHOWN });
        assert_eq!(target.ran, [set_stage("Alpha", 5)], "its own clock");

        let rest = (HOLD_GIVE_UP_SECONDS - 1.0) as f32;
        runner.tick(&mut target, DebugFrame { dt: rest, ..SHOWN });
        assert_eq!(
            target.ran,
            [set_stage("Alpha", 5), set_stage("Alpha", 6)],
            "the clock ran since the third tick"
        );
    }

    #[test]
    fn a_frame_time_that_is_not_a_positive_number_adds_nothing_to_the_hold() {
        for dt in [f32::NAN, -1.0e9, f32::INFINITY, f32::NEG_INFINITY] {
            let mut runner = DebugQuestRunner::new("setstage Alpha 5");
            let mut target = Gated {
                held: true,
                ..Gated::default()
            };

            runner.tick(&mut target, DebugFrame { dt, ..SHOWN });
            runner.tick(&mut target, DebugFrame { dt, ..SHOWN });

            assert_eq!(target.ran, [], "dt {dt}");
        }
    }

    #[test]
    fn giving_up_is_an_error_naming_the_command_and_what_was_left() {
        let log = SharedBuffer::default();
        let _capture = log.capture("error");
        let mut runner = DebugQuestRunner::new("setstage Alpha 5");
        let mut target = Gated {
            held: true,
            ..Gated::default()
        };

        runner.tick(&mut target, held_for(HOLD_GIVE_UP_SECONDS));

        let logged = log.drain();
        assert!(logged.contains("Alpha"), "{logged}");
        assert!(logged.contains(HOLD_REASON), "{logged}");
        assert!(logged.contains("ERROR"), "{logged}");
    }

    #[test]
    fn a_hold_is_a_warning_on_its_first_frame_and_then_once_per_interval() {
        let log = SharedBuffer::default();
        let _capture = log.capture("warn");
        let mut runner = DebugQuestRunner::new("setstage Alpha 5");
        let mut target = Gated {
            held: true,
            ..Gated::default()
        };

        runner.tick(&mut target, held_for(1.0));
        assert_eq!(log.drain().matches(HOLD_REASON).count(), 1, "first frame");

        runner.tick(&mut target, held_for(1.0));
        assert_eq!(
            log.drain().matches(HOLD_REASON).count(),
            0,
            "inside the interval"
        );

        runner.tick(&mut target, held_for(HOLD_WARN_INTERVAL_SECONDS));
        let logged = log.drain();
        assert_eq!(logged.matches(HOLD_REASON).count(), 1, "{logged}");
        assert!(logged.contains("WARN"), "{logged}");
        assert!(!logged.contains("ERROR"), "{logged}");
    }
}
