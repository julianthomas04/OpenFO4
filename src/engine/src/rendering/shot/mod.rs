//! Dev-only screenshot mode: `OPENFO4_SHOT=<file.png>` starts in the world with the camera parked
//! at the spawn, waits until the world around it is ready, writes one frame without any
//! interface and quits; with `OPENFO4_SHOT_HUD=1` the HUD stays in the frame and the shot waits
//! until the player has spawned. With `OPENFO4_SHOT_LOADSCREEN=<editor id or form key>` as well, it then
//! opens that loading screen over the world with its camera pinned, waits until its background,
//! model and panel are shown, and photographs that instead.
//!
//! With `OPENFO4_SHOT_FIRST_PERSON=1` the player walks at the spawn instead of a parked free
//! camera, so the first-person body is drawn; `OPENFO4_PIPBOY_OPEN` then opens the Pip-Boy and
//! the shot waits until it is open. The wrist screen is part of the scene and is painted; the
//! window interface (hint bar, developer UI, and the HUD unless `OPENFO4_SHOT_HUD=1`) stays
//! hidden.
//!
//! With `OPENFO4_SHOT_INPUT=<timeline>` the shot replays timed input from the first-person view
//! once the world is ready, instead of writing one frame, and `OPENFO4_SHOT` names the folder it
//! writes into (see [`replay`]).
//!
//! With the dev option `OPENFO4_DEV_EQUIP=<form key>[,<form key>...]` as well, those items are
//! in the player's inventory and equipped from the start, so a carried weapon or worn armor is in
//! the frame (see `sim::dev_equip`). A drawn weapon takes about two seconds to come up, so raise
//! `OPENFO4_SHOT_SETTLE_FRAMES` for a weapon shot.

mod config;
mod driver;
mod gate;
pub mod replay;

use std::time::{Duration, Instant};

use winit::dpi::PhysicalSize;

pub use config::{
    ReplayRequest, SHOT_ENV, SHOT_HUD_ENV, SHOT_INPUT_ENV, SHOT_LOADING_SCREEN_ENV, ShotConfig,
    ShotConfigError, replay_requested, shot_parks_camera, shot_requested,
};
pub use gate::Blocker;

use crate::rendering::frame_capture::FrameCaptureError;
use gate::ShotGate;
use replay::{Replay, ReplayError, ReplayPlan};

/// A failure that ends the shot and the game with an error.
#[derive(Debug, thiserror::Error)]
pub enum ShotError {
    #[error("the world was not ready after {}s: {blocker}", .after.as_secs())]
    TimedOut { blocker: Blocker, after: Duration },
    #[error(
        "the frame is {}x{} but {}x{} was asked for; the window could not take the capture size",
        .actual.width, .actual.height, .expected.width, .expected.height
    )]
    SizeMismatch {
        expected: PhysicalSize<u32>,
        actual: PhysicalSize<u32>,
    },
    #[error("cannot show the loading screen: {0}")]
    LoadingScreen(String),
    #[error(transparent)]
    Capture(#[from] FrameCaptureError),
    #[error("replay: {0}")]
    Replay(#[from] ReplayError),
}

/// How far the shot is with the loading screen it was asked to photograph.
#[derive(Debug, PartialEq, Eq)]
enum LoadingScreenStage {
    /// The world is photographed.
    NotWanted,
    /// To be opened once the world is ready.
    Wanted(String),
    Opened,
}

impl LoadingScreenStage {
    /// The screen to open now, which moves the stage on to `Opened`.
    fn take_wanted(&mut self) -> Option<String> {
        match std::mem::replace(self, Self::Opened) {
            Self::Wanted(name) => Some(name),
            other => {
                *self = other;
                None
            }
        }
    }
}

/// Where the shot stands.
enum Progress {
    Waiting,
    /// The next rendered frame is the one to write.
    Due,
    /// The input timeline is playing.
    Replaying(Box<Replay>),
    /// The frame is written; the game is quitting.
    Written,
    /// The shot failed while rendering; the next update ends the game with it.
    Failed(ShotError),
    /// The failure has been handed to the event loop.
    Reported,
}

pub struct ShotSession {
    config: ShotConfig,
    gate: ShotGate,
    loading_screen: LoadingScreenStage,
    /// When the loading screen was opened, which its own deadline counts from.
    loading_screen_opened: Option<Instant>,
    started: Instant,
    progress: Progress,
    /// The replay to start once the world is ready, instead of writing one frame.
    replay_plan: Option<ReplayPlan>,
}

impl ShotSession {
    /// Readies the replay the shot asks for, if any: its timeline is read and its output folder
    /// made ready now, so a mistake shows before the world loads.
    pub fn new(config: ShotConfig) -> Result<Self, ShotConfigError> {
        let loading_screen = config
            .loading_screen
            .clone()
            .map_or(LoadingScreenStage::NotWanted, LoadingScreenStage::Wanted);
        let replay_plan = config
            .replay
            .as_ref()
            .map(|request| ReplayPlan::prepare(request, &config.path))
            .transpose()?;
        Ok(Self {
            gate: ShotGate::new(config.settle_frames),
            loading_screen,
            loading_screen_opened: None,
            config,
            started: Instant::now(),
            progress: Progress::Waiting,
            replay_plan,
        })
    }

    /// The failure of the render side, handed out once.
    fn take_failure(&mut self) -> Option<ShotError> {
        match std::mem::replace(&mut self.progress, Progress::Reported) {
            Progress::Failed(error) => Some(error),
            other => {
                self.progress = other;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wanted_screen_is_taken_once_and_leaves_the_stage_opened() {
        let mut stage = LoadingScreenStage::Wanted("LSDog".to_owned());
        assert_eq!(stage.take_wanted().as_deref(), Some("LSDog"));
        assert_eq!(stage, LoadingScreenStage::Opened);
        assert_eq!(stage.take_wanted(), None);
        assert_eq!(stage, LoadingScreenStage::Opened);
    }

    #[test]
    fn a_shot_of_the_world_wants_no_screen() {
        let mut stage = LoadingScreenStage::NotWanted;
        assert_eq!(stage.take_wanted(), None);
        assert_eq!(stage, LoadingScreenStage::NotWanted);
    }
}
