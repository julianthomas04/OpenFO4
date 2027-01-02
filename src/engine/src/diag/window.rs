//! The window of a per-frame channel: it opens on a start edge, stays open through a stop
//! condition and a tail after it, and closes at a cap. Pure: facts and frame times in, steps out.

/// What the caller reports of one frame: the levels the window reads its edge and stop from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WindowFacts {
    /// Whether the start condition holds; the window opens when it newly holds.
    pub start: bool,
    /// Whether the stop condition holds; the first frame it holds is the last of the content.
    pub stop: bool,
}

/// How a window is shaped.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WindowRule {
    /// Seconds after the stop frame that are still logged.
    pub tail_seconds: f32,
    /// The longest the window stays open, in seconds.
    pub cap_seconds: f32,
    /// Log every Nth frame of the window.
    pub every: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseReason {
    Stop,
    Cap,
}

/// What a frame does to a window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum WindowStep {
    /// The window is closed and stays so.
    Quiet,
    /// The window opened on this frame, which is logged.
    Opened,
    /// The window is open and this frame is logged; `seconds` since the window opened.
    Logged { seconds: f32 },
    /// The window is open and this frame is left out by `every`.
    Skipped,
    /// The window closed on this frame, which is not logged.
    Closed {
        reason: CloseReason,
        frames: u32,
        seconds: f32,
    },
}

#[derive(Debug)]
enum State {
    Closed,
    Open {
        /// Seconds of the frames of this window before the current one.
        elapsed: f32,
        /// Frames of this window before the current one.
        seen: u32,
        logged: u32,
        /// Seconds of the stop frame and the frames after it, before the current one.
        since_stop: Option<f32>,
    },
}

#[derive(Debug)]
pub(crate) struct TraceWindow {
    rule: WindowRule,
    state: State,
    /// Whether the start condition held on the previous frame; `None` before the first frame,
    /// which is only a baseline.
    previous_start: Option<bool>,
}

impl TraceWindow {
    pub(crate) fn new(rule: WindowRule) -> Self {
        Self {
            rule,
            state: State::Closed,
            previous_start: None,
        }
    }

    /// Advances the window by a frame of `dt` seconds.
    pub(crate) fn observe(&mut self, facts: WindowFacts, dt: f32) -> WindowStep {
        let start_edge = self.previous_start == Some(false) && facts.start;
        self.previous_start = Some(facts.start);
        let opened = matches!(self.state, State::Closed) && start_edge;
        if opened {
            self.state = State::Open {
                elapsed: 0.0,
                seen: 0,
                logged: 0,
                since_stop: None,
            };
        }
        let State::Open {
            elapsed,
            seen,
            logged,
            since_stop,
        } = &mut self.state
        else {
            return WindowStep::Quiet;
        };
        let rule = self.rule;
        let closed_by = if *elapsed >= rule.cap_seconds {
            Some(CloseReason::Cap)
        } else if since_stop.is_some_and(|seconds| seconds > rule.tail_seconds) {
            Some(CloseReason::Stop)
        } else {
            None
        };
        if let Some(reason) = closed_by {
            let step = WindowStep::Closed {
                reason,
                frames: *logged,
                seconds: *elapsed,
            };
            self.state = State::Closed;
            return step;
        }
        if facts.stop && since_stop.is_none() {
            *since_stop = Some(0.0);
        }
        let seconds = *elapsed;
        let logs = *seen % rule.every.max(1) == 0;
        *seen += 1;
        *elapsed += dt;
        if let Some(since) = since_stop {
            *since += dt;
        }
        match (logs, opened) {
            (true, true) => {
                *logged += 1;
                WindowStep::Opened
            }
            (true, false) => {
                *logged += 1;
                WindowStep::Logged { seconds }
            }
            (false, _) => WindowStep::Skipped,
        }
    }
}
