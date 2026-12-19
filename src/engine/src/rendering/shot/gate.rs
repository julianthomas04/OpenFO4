//! When the world is ready to be photographed: everything around the camera streamed in, the
//! weather settled and the eye adapted, for a run of consecutive frames.

use std::fmt;
use std::time::Duration;

/// How long the shot waits for the world before it gives up.
pub const SHOT_TIMEOUT: Duration = Duration::from_secs(300);
/// How long the shot waits for a loading screen it opened: a model and a background load in
/// seconds, so a longer wait means something is stuck.
pub const LOADING_SCREEN_TIMEOUT: Duration = Duration::from_secs(60);
/// The largest frame-to-frame change of the exposure, relative to it, that counts as adapted.
const EXPOSURE_TOLERANCE: f32 = 0.02;

/// What one frame reports about the world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShotFrame {
    /// A loading screen is to be photographed and its background, model and panel are not all
    /// shown yet.
    pub loading_screen_pending: bool,
    /// The loading screen and its fade are gone.
    pub world_shown: bool,
    /// A scripted screen fade still covers the picture.
    pub screen_faded: bool,
    /// The HUD is to be photographed and is not visible yet.
    pub hud_pending: bool,
    /// No cell of the detail or LOD ring is still loading or waiting to be integrated.
    pub cells_streamed: bool,
    /// Texture reads in flight or waiting for their upload.
    pub textures_pending: u32,
    /// The material bind group shows every texture slot as it is now.
    pub materials_bound: bool,
    /// No weather transition is running.
    pub weather_settled: bool,
    /// The player stands placed in the world, which a first-person shot needs for its body.
    pub player_placed: bool,
    /// The Pip-Boy is where the shot wants it: opened if it was asked to open, else anywhere.
    pub pipboy_ready: bool,
    /// The latest exposure the GPU reported; 0 until it reported one.
    pub exposure: f32,
}

/// The first condition a frame fails, in the order the world gets ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocker {
    LoadingScreen,
    Loading,
    ScreenFade,
    Cells,
    Textures(u32),
    Materials,
    Hud,
    Weather,
    Player,
    PipBoy,
    Exposure,
}

impl fmt::Display for Blocker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LoadingScreen => write!(
                f,
                "the loading screen's background, model and panel are not all shown yet"
            ),
            Self::Loading => write!(f, "the loading screen is still up"),
            Self::ScreenFade => write!(f, "a scripted screen fade still covers the picture"),
            Self::Cells => write!(f, "cells are still streaming"),
            Self::Textures(pending) => write!(f, "{pending} texture reads are still pending"),
            Self::Materials => write!(f, "the material bind group is not yet rebuilt"),
            Self::Hud => write!(f, "the HUD is not visible yet"),
            Self::Weather => write!(f, "a weather transition is still running"),
            Self::Player => write!(f, "the player is not placed in the world yet"),
            Self::PipBoy => write!(f, "the Pip-Boy is not opened yet"),
            Self::Exposure => write!(f, "the eye adaptation has not converged"),
        }
    }
}

/// What the shot does after a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShotStep {
    Wait,
    Capture,
    TimedOut(Blocker),
}

#[derive(Debug, Clone)]
pub struct ShotGate {
    settle_frames: u32,
    timeout: Duration,
    ready_frames: u32,
    previous_exposure: Option<f32>,
    last_blocker: Blocker,
}

impl ShotGate {
    pub fn new(settle_frames: u32) -> Self {
        Self::with_timeout(settle_frames, SHOT_TIMEOUT)
    }

    /// The gate of the loading screen stage, which gives up sooner.
    pub fn for_loading_screen(settle_frames: u32) -> Self {
        Self::with_timeout(settle_frames, LOADING_SCREEN_TIMEOUT)
    }

    fn with_timeout(settle_frames: u32, timeout: Duration) -> Self {
        Self {
            settle_frames,
            timeout,
            ready_frames: 0,
            previous_exposure: None,
            last_blocker: Blocker::Loading,
        }
    }

    /// Takes one frame's report, `elapsed` after the shot began. The shot is taken once the
    /// world has been ready for `settle_frames` frames in a row; a frame that is not ready starts
    /// the count over. Past [`SHOT_TIMEOUT`] the shot gives up instead of taking a frame that is
    /// not ready.
    pub fn step(&mut self, frame: &ShotFrame, elapsed: Duration) -> ShotStep {
        let blocker = self.blocker(frame);
        self.previous_exposure = Some(frame.exposure);
        match blocker {
            Some(blocker) => {
                self.ready_frames = 0;
                self.last_blocker = blocker;
            }
            None => self.ready_frames = self.ready_frames.saturating_add(1),
        }
        if self.ready_frames >= self.settle_frames {
            ShotStep::Capture
        } else if elapsed >= self.timeout {
            ShotStep::TimedOut(self.last_blocker)
        } else {
            ShotStep::Wait
        }
    }

    fn blocker(&self, frame: &ShotFrame) -> Option<Blocker> {
        if frame.loading_screen_pending {
            Some(Blocker::LoadingScreen)
        } else if !frame.world_shown {
            Some(Blocker::Loading)
        } else if frame.screen_faded {
            Some(Blocker::ScreenFade)
        } else if !frame.cells_streamed {
            Some(Blocker::Cells)
        } else if frame.textures_pending > 0 {
            Some(Blocker::Textures(frame.textures_pending))
        } else if !frame.materials_bound {
            Some(Blocker::Materials)
        } else if frame.hud_pending {
            Some(Blocker::Hud)
        } else if !frame.weather_settled {
            Some(Blocker::Weather)
        } else if !frame.player_placed {
            Some(Blocker::Player)
        } else if !frame.pipboy_ready {
            Some(Blocker::PipBoy)
        } else if !exposure_converged(self.previous_exposure, frame.exposure) {
            Some(Blocker::Exposure)
        } else {
            None
        }
    }
}

/// Whether the exposure has arrived and moved by no more than the tolerance since the frame before.
fn exposure_converged(previous: Option<f32>, current: f32) -> bool {
    let Some(previous) = previous else {
        return false;
    };
    current.is_finite()
        && current > 0.0
        && (current - previous).abs() <= current * EXPOSURE_TOLERANCE
}

#[cfg(test)]
mod tests {
    use super::*;

    const EARLY: Duration = Duration::from_secs(1);

    fn ready() -> ShotFrame {
        ShotFrame {
            loading_screen_pending: false,
            world_shown: true,
            screen_faded: false,
            hud_pending: false,
            cells_streamed: true,
            textures_pending: 0,
            materials_bound: true,
            weather_settled: true,
            player_placed: true,
            pipboy_ready: true,
            exposure: 1.0,
        }
    }

    fn steps(gate: &mut ShotGate, frame: &ShotFrame, count: u32) -> Vec<ShotStep> {
        (0..count).map(|_| gate.step(frame, EARLY)).collect()
    }

    #[test]
    fn the_shot_is_taken_after_the_settle_frames_of_a_ready_world() {
        let mut gate = ShotGate::new(3);
        let taken = steps(&mut gate, &ready(), 4);
        // The first frame has no earlier exposure to compare against.
        assert_eq!(
            taken,
            [
                ShotStep::Wait,
                ShotStep::Wait,
                ShotStep::Wait,
                ShotStep::Capture
            ]
        );
    }

    #[test]
    fn a_frame_that_is_not_ready_starts_the_count_over() {
        let mut gate = ShotGate::new(2);
        steps(&mut gate, &ready(), 2);
        let streaming = ShotFrame {
            cells_streamed: false,
            ..ready()
        };
        assert_eq!(gate.step(&streaming, EARLY), ShotStep::Wait);
        assert_eq!(gate.step(&ready(), EARLY), ShotStep::Wait);
        assert_eq!(gate.step(&ready(), EARLY), ShotStep::Capture);
    }

    #[test]
    fn each_condition_alone_holds_the_shot() {
        let frames = [
            ShotFrame {
                loading_screen_pending: true,
                ..ready()
            },
            ShotFrame {
                world_shown: false,
                ..ready()
            },
            ShotFrame {
                screen_faded: true,
                ..ready()
            },
            ShotFrame {
                hud_pending: true,
                ..ready()
            },
            ShotFrame {
                cells_streamed: false,
                ..ready()
            },
            ShotFrame {
                textures_pending: 1,
                ..ready()
            },
            ShotFrame {
                materials_bound: false,
                ..ready()
            },
            ShotFrame {
                weather_settled: false,
                ..ready()
            },
            ShotFrame {
                player_placed: false,
                ..ready()
            },
            ShotFrame {
                pipboy_ready: false,
                ..ready()
            },
            ShotFrame {
                exposure: 0.0,
                ..ready()
            },
        ];
        for frame in frames {
            let mut gate = ShotGate::new(1);
            assert!(
                steps(&mut gate, &frame, 10)
                    .iter()
                    .all(|step| *step == ShotStep::Wait),
                "{frame:?}"
            );
        }
    }

    #[test]
    fn an_exposure_still_moving_beyond_the_tolerance_is_not_converged() {
        assert!(!exposure_converged(None, 1.0));
        assert!(!exposure_converged(Some(1.0), 1.1));
        assert!(!exposure_converged(Some(1.0), f32::NAN));
        assert!(exposure_converged(Some(1.0), 1.0));
        assert!(exposure_converged(Some(1.01), 1.0));
    }

    #[test]
    fn a_world_never_ready_times_out_with_what_blocked_it() {
        let mut gate = ShotGate::new(1);
        let textures = ShotFrame {
            textures_pending: 4,
            ..ready()
        };
        assert_eq!(gate.step(&textures, EARLY), ShotStep::Wait);
        assert_eq!(
            gate.step(&textures, SHOT_TIMEOUT),
            ShotStep::TimedOut(Blocker::Textures(4))
        );
    }

    #[test]
    fn a_pending_hud_does_not_hide_what_the_world_still_waits_for() {
        let hud_pending = ShotFrame {
            hud_pending: true,
            ..ready()
        };
        let cases = [
            (
                ShotFrame {
                    cells_streamed: false,
                    ..hud_pending
                },
                Blocker::Cells,
            ),
            (
                ShotFrame {
                    textures_pending: 2,
                    ..hud_pending
                },
                Blocker::Textures(2),
            ),
            (
                ShotFrame {
                    materials_bound: false,
                    ..hud_pending
                },
                Blocker::Materials,
            ),
            (hud_pending, Blocker::Hud),
        ];
        for (frame, expected) in cases {
            let mut gate = ShotGate::new(1);
            assert_eq!(
                gate.step(&frame, SHOT_TIMEOUT),
                ShotStep::TimedOut(expected),
                "{frame:?}"
            );
        }
    }

    #[test]
    fn the_loading_screen_stage_gives_up_long_before_the_world_does() {
        let held = ShotFrame {
            loading_screen_pending: true,
            ..ready()
        };
        let elapsed = LOADING_SCREEN_TIMEOUT;
        assert_eq!(
            ShotGate::for_loading_screen(1).step(&held, elapsed),
            ShotStep::TimedOut(Blocker::LoadingScreen)
        );
        assert_eq!(ShotGate::new(1).step(&held, elapsed), ShotStep::Wait);
    }

    #[test]
    fn a_ready_world_is_taken_even_on_the_frame_of_the_timeout() {
        let mut gate = ShotGate::new(2);
        gate.step(&ready(), EARLY);
        gate.step(&ready(), EARLY);
        assert_eq!(gate.step(&ready(), SHOT_TIMEOUT), ShotStep::Capture);
    }
}
