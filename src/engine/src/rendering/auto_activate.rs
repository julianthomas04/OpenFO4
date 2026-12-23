//! Dev hook `OPENFO4_AUTO_ACTIVATE="ref[@seconds],ref[@seconds],..."`: activates the listed
//! references in order without keyboard input, for unattended captures, each as the player
//! activates it with E (scripts first, then the engine's default: a load door teleports). A step
//! with `@seconds` is due once the player has been spawned that long (seconds of frame time,
//! counted from the first frame with a spawned player); a step without one is due a cooldown
//! after the previous step, as the door sequence always worked. A step whose reference is not in
//! a drawn cell yet, or whose door cannot teleport yet (loading, a teleport pending), waits for
//! it, at most [`STEP_WAIT_LIMIT_SECONDS`]; then it is skipped with a warning and the next step
//! takes its turn.

use tracing::warn;

use super::hook_world::HookWorld;

const ENV_VAR: &str = "OPENFO4_AUTO_ACTIVATE";

/// How long a due step waits for its reference, in seconds of frame time: far longer than a cell
/// or an interior takes to load, so only a reference that never comes (a typo, a reference of
/// another cell) is skipped.
pub(super) const STEP_WAIT_LIMIT_SECONDS: f32 = 30.0;
const TIME_SEPARATOR: char = '@';

/// One reference to activate, and when.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct AutoStep {
    pub reference: String,
    /// Seconds after the player spawned; `None` waits the cooldown after the previous step.
    pub at: Option<f32>,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub(super) enum AutoStepError {
    #[error("{ENV_VAR} entry {0:?} names no reference")]
    NoReference(String),
    #[error(
        "{ENV_VAR} entry {0:?}: the time after {TIME_SEPARATOR} is not a number of seconds, 0 or more"
    )]
    BadTime(String),
}

/// The steps of the list; an entry that cannot be read is reported and left out.
pub(super) fn parse_steps(list: &str) -> (Vec<AutoStep>, Vec<AutoStepError>) {
    let mut steps = Vec::new();
    let mut errors = Vec::new();
    for entry in list
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
    {
        match parse_step(entry) {
            Ok(step) => steps.push(step),
            Err(error) => errors.push(error),
        }
    }
    (steps, errors)
}

fn parse_step(entry: &str) -> Result<AutoStep, AutoStepError> {
    let (reference, at) = match entry.split_once(TIME_SEPARATOR) {
        Some((reference, time)) => {
            let seconds = time
                .trim()
                .parse::<f32>()
                .ok()
                .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
                .ok_or_else(|| AutoStepError::BadTime(entry.to_owned()))?;
            (reference.trim(), Some(seconds))
        }
        None => (entry, None),
    };
    if reference.is_empty() {
        return Err(AutoStepError::NoReference(entry.to_owned()));
    }
    Ok(AutoStep {
        reference: reference.to_owned(),
        at,
    })
}

/// Where the list stands.
pub(super) struct AutoActivate {
    steps: Vec<AutoStep>,
    next: usize,
    cooldown_frames: u32,
    cooldown_left: u32,
    spawned_seconds: f32,
    /// When the due step started waiting for its reference, in spawned seconds.
    waiting_since: Option<f32>,
}

/// Where the wait of a due step stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StepWait {
    /// The first frame it waits: worth a log line.
    Started,
    Continues,
    /// It waited [`STEP_WAIT_LIMIT_SECONDS`]: skip it.
    GaveUp,
}

impl AutoActivate {
    pub fn from_env(cooldown_frames: u32) -> Self {
        let list = crate::utils::optional_env_var(ENV_VAR).unwrap_or_default();
        let (steps, errors) = parse_steps(&list);
        for error in errors {
            warn!("{error}; the entry is left out");
        }
        Self::new(steps, cooldown_frames)
    }

    pub fn new(steps: Vec<AutoStep>, cooldown_frames: u32) -> Self {
        Self {
            steps,
            next: 0,
            cooldown_frames,
            cooldown_left: 0,
            spawned_seconds: 0.0,
            waiting_since: None,
        }
    }

    /// Counts one frame of `dt` seconds and returns the step due now, if any; it stays due until
    /// [`Self::consume`] is called.
    pub fn due(&mut self, dt: f32, world: HookWorld) -> Option<(usize, &AutoStep)> {
        let step = self.steps.get(self.next)?;
        if !world.is_ready() {
            return None;
        }
        self.spawned_seconds += dt;
        if self.cooldown_left > 0 {
            self.cooldown_left -= 1;
            return None;
        }
        match step.at {
            Some(at) if self.spawned_seconds < at => None,
            _ => Some((self.next, step)),
        }
    }

    /// The due step cannot be carried out this frame: how its wait stands.
    pub fn wait(&mut self) -> StepWait {
        match self.waiting_since {
            None => {
                self.waiting_since = Some(self.spawned_seconds);
                StepWait::Started
            }
            Some(since) if self.spawned_seconds - since >= STEP_WAIT_LIMIT_SECONDS => {
                StepWait::GaveUp
            }
            Some(_) => StepWait::Continues,
        }
    }

    /// The due step was carried out or skipped: the next one waits its turn.
    pub fn consume(&mut self) {
        self.next += 1;
        self.waiting_since = None;
        self.cooldown_left = self.steps.get(self.next).map_or(0, |step| {
            if step.at.is_some() {
                0
            } else {
                self.cooldown_frames
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::hook_world::{READY, SPAWNED_BEFORE_THE_REVEAL};
    use super::*;

    fn step(reference: &str, at: Option<f32>) -> AutoStep {
        AutoStep {
            reference: reference.to_owned(),
            at,
        }
    }

    #[test]
    fn entries_parse_with_and_without_a_time() {
        let (steps, errors) = parse_steps(" 0AB6AF:Fallout4.esm@3 , 0AB6AF:Fallout4.esm@8.5,DOOR ");

        assert_eq!(errors, []);
        assert_eq!(
            steps,
            [
                step("0AB6AF:Fallout4.esm", Some(3.0)),
                step("0AB6AF:Fallout4.esm", Some(8.5)),
                step("DOOR", None),
            ]
        );
    }

    #[test]
    fn unreadable_entries_are_reported_and_left_out() {
        let (steps, errors) = parse_steps("A@soon,@3,B@-1,C");

        assert_eq!(steps, [step("C", None)]);
        assert_eq!(
            errors,
            [
                AutoStepError::BadTime("A@soon".into()),
                AutoStepError::NoReference("@3".into()),
                AutoStepError::BadTime("B@-1".into()),
            ]
        );
    }

    /// The frames (1-based, 1 s each) at which steps fall due and are consumed at once.
    fn due_frames(auto: &mut AutoActivate, frames: u32, spawned_from: u32) -> Vec<(u32, usize)> {
        let mut fired = Vec::new();
        for frame in 1..=frames {
            let world = HookWorld {
                player_spawned: frame >= spawned_from,
                revealed: true,
            };
            if let Some((index, _)) = auto.due(1.0, world) {
                fired.push((frame, index));
                auto.consume();
            }
        }
        fired
    }

    #[test]
    fn timed_steps_fall_due_at_their_seconds_after_the_spawn() {
        let mut auto = AutoActivate::new(vec![step("S", Some(3.0)), step("S", Some(8.0))], 100);

        assert_eq!(due_frames(&mut auto, 20, 5), [(7, 0), (12, 1)]);
    }

    #[test]
    fn an_untimed_step_waits_the_cooldown_after_the_previous_one() {
        let mut auto = AutoActivate::new(vec![step("A", None), step("B", None)], 2);

        assert_eq!(due_frames(&mut auto, 10, 1), [(1, 0), (4, 1)]);
    }

    #[test]
    fn a_step_that_waits_the_limit_gives_up_and_its_wait_starts_afresh_for_the_next() {
        let mut auto = AutoActivate::new(vec![step("GHOST", None), step("NEXT", None)], 0);
        assert!(auto.due(1.0, READY).is_some());
        assert_eq!(auto.wait(), StepWait::Started);
        let mut waits = Vec::new();
        for _ in 0..30 {
            auto.due(1.0, READY);
            waits.push(auto.wait());
        }

        assert!(waits[..29].iter().all(|wait| *wait == StepWait::Continues));
        assert_eq!(waits[29], StepWait::GaveUp);
        auto.consume();
        assert_eq!(auto.due(1.0, READY).map(|(index, _)| index), Some(1));
        assert_eq!(auto.wait(), StepWait::Started);
    }

    #[test]
    fn a_step_is_not_due_before_the_reveal_and_is_due_after_it() {
        let mut auto = AutoActivate::new(vec![step("A", None)], 0);

        let before = auto.due(1.0, SPAWNED_BEFORE_THE_REVEAL).is_some();
        let after = auto.due(1.0, READY).map(|(index, _)| index);

        assert!(!before);
        assert_eq!(after, Some(0));
    }

    #[test]
    fn a_due_step_that_is_not_consumed_stays_due() {
        let mut auto = AutoActivate::new(vec![step("A", Some(1.0))], 0);

        assert!(auto.due(1.0, READY).is_some());
        assert!(auto.due(1.0, READY).is_some());
        auto.consume();
        assert!(auto.due(1.0, READY).is_none());
    }
}
