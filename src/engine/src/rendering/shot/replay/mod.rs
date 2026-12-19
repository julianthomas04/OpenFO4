//! Dev-only input replay of the shot mode: with `OPENFO4_SHOT_INPUT=<timeline>`, once the world
//! is ready the shot plays the timeline's keys, view turns, mouse-wheel notches and cursor
//! positions through the same paths real input takes, records frames, screenshots and a per-frame
//! trace into the folder `OPENFO4_SHOT` names, and quits at the timeline's `end`.
//! `OPENFO4_SHOT_FIXED_DT=<seconds>`, from 0.0001 to 0.25, steps every frame by that time instead
//! of the measured one. A replay seeds the player's animation graph choices (the idle fidgets)
//! with a fixed default, so equal input replays to equal animation;
//! `OPENFO4_GRAPH_SEED=<whole number>` replaces that seed, to run one timeline under several
//! seeds, and anything but a whole number is an error.
//! The timeline format is in [`timeline`], the output in [`recorder`].
//!
//! While the replay runs the window ignores real keyboard, mouse and focus-loss events, so
//! nothing but the timeline drives the player.

mod driver;
mod key_names;
mod recorder;
mod schedule;
mod timeline;
mod trace;

use std::path::{Path, PathBuf};

pub use recorder::OutputFolderError;
pub use timeline::TimelineError;
pub use trace::{TraceColumns, TraceRow};

#[cfg(test)]
pub(crate) use driver::inject_mouse;
#[cfg(test)]
pub(crate) use schedule::MouseAction;

use super::config::ReplayRequest;
use crate::rendering::frame_capture::ReadbackError;
use recorder::{FrameStamp, Recorder, RecorderError};
use schedule::Scheduler;
use timeline::Timeline;
use trace::TraceShapeError;

/// A replay that cannot begin; found at start-up, before the world loads.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ReplaySetupError {
    #[error("cannot read the input timeline {path}: {reason}")]
    ReadInput { path: PathBuf, reason: String },
    #[error("input timeline {path}: {source}")]
    Timeline {
        path: PathBuf,
        source: TimelineError,
    },
    #[error(transparent)]
    Output(#[from] OutputFolderError),
}

/// A failure that ends a running replay and the game with it.
#[derive(Debug, thiserror::Error)]
pub enum ReplayError {
    #[error(transparent)]
    Recorder(#[from] RecorderError),
    #[error(transparent)]
    Trace(#[from] TraceShapeError),
    #[error("cannot read back the replay frame: {0}")]
    Readback(#[from] ReadbackError),
    #[error("the replay was used after it finished")]
    Finished,
}

/// What a replay needs to begin once the world is ready.
#[derive(Debug)]
pub struct ReplayPlan {
    timeline: Timeline,
    fixed_dt: Option<f64>,
    output: PathBuf,
}

impl ReplayPlan {
    /// Reads the timeline and readies the output folder `output`.
    pub fn prepare(request: &ReplayRequest, output: &Path) -> Result<Self, ReplaySetupError> {
        let text = std::fs::read_to_string(&request.input).map_err(|error| {
            ReplaySetupError::ReadInput {
                path: request.input.clone(),
                reason: error.to_string(),
            }
        })?;
        let timeline =
            timeline::parse_timeline(&text).map_err(|source| ReplaySetupError::Timeline {
                path: request.input.clone(),
                source,
            })?;
        recorder::prepare_output(output)?;
        tracing::info!(
            "replay: {} events over {:.2}s from {}, writing into {}",
            timeline.events().len(),
            timeline.duration_s(),
            request.input.display(),
            output.display()
        );
        Ok(Self {
            timeline,
            fixed_dt: request.fixed_dt,
            output: output.to_owned(),
        })
    }
}

/// A running replay.
pub struct Replay {
    scheduler: Scheduler,
    /// Taken when the replay finishes.
    recorder: Option<Recorder>,
    fixed_dt: Option<f64>,
    /// Replay time of the frame being simulated and rendered.
    now_s: f64,
    /// The measured or fixed time of this frame.
    frame_dt_s: f64,
    /// How far this frame's input turned the view, degrees right and up.
    look_delta_deg: (f32, f32),
    /// Screenshots to take from the frame being rendered.
    screenshots_due: Vec<String>,
    /// The timeline reached `end`; the replay finishes after this frame is rendered.
    ended: bool,
}

impl Replay {
    pub fn start(plan: ReplayPlan) -> Result<Self, ReplayError> {
        let recorder = Recorder::start(plan.output, trace::header())?;
        Ok(Self {
            scheduler: Scheduler::new(&plan.timeline),
            recorder: Some(recorder),
            fixed_dt: plan.fixed_dt,
            now_s: 0.0,
            frame_dt_s: 0.0,
            look_delta_deg: (0.0, 0.0),
            screenshots_due: Vec::new(),
            ended: false,
        })
    }

    fn stamp(&self, sim_steps: u32) -> FrameStamp {
        FrameStamp {
            time_s: self.now_s,
            dt_s: self.frame_dt_s,
            sim_steps,
        }
    }

    fn recorder(&mut self) -> Result<&mut Recorder, ReplayError> {
        self.recorder.as_mut().ok_or(ReplayError::Finished)
    }

    /// Whether the frame being rendered is to be read back.
    fn wants_frame(&self) -> bool {
        !self.screenshots_due.is_empty() || self.recorder.as_ref().is_some_and(Recorder::recording)
    }
}
