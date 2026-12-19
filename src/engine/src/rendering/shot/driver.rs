//! The engine side of the shot: reads how ready the world is and writes the frame.

use std::time::Instant;

use glam::Vec3;
use winit::dpi::PhysicalSize;

use super::gate::{ShotFrame, ShotGate, ShotStep};
use super::replay::Replay;
use super::{LoadingScreenStage, Progress, ShotError};
use crate::bethesda_space;
use crate::game_flow::Phase;
use crate::rendering::State;
use crate::rendering::frame_capture::{FrameReadback, PendingFrame};
use crate::rendering::load_transition::ScreenRequest;
use crate::sim::HudSnapshot;

/// A frame copy recorded for the shot.
pub(in crate::rendering) enum ShotCapture {
    Single(PendingFrame),
    Replay(FrameReadback),
}

impl State {
    pub(in crate::rendering) fn shot_active(&self) -> bool {
        self.shot.is_some()
    }

    /// Whether the eye adapts at once: while the shot waits for the world and for its single frame,
    /// not while a replay plays, which shows the adaptation as the game does.
    pub(in crate::rendering) fn shot_adapts_at_once(&self) -> bool {
        self.shot.is_some() && !self.replay_owns_input()
    }

    /// Whether the shot keeps the HUD in the frame.
    pub(in crate::rendering) fn shot_shows_hud(&self) -> bool {
        self.shot.as_ref().is_some_and(|shot| shot.config.hud)
    }

    /// Feeds this frame's state of the world to the shot; an error ends the game.
    pub(in crate::rendering) fn drive_shot(&mut self) -> Result<(), ShotError> {
        let loading_screen_pending = self.shot_loading_screen_pending();
        let frame = self.shot_frame(loading_screen_pending);
        let Some(shot) = self.shot.as_mut() else {
            return Ok(());
        };
        if let Some(error) = shot.take_failure() {
            return Err(error);
        }
        if !matches!(shot.progress, Progress::Waiting) {
            return Ok(());
        }
        if shot.loading_screen == LoadingScreenStage::Opened && !self.load_screens.preview.is_open()
        {
            let reason = self
                .load_screens
                .preview
                .error
                .clone()
                .unwrap_or_else(|| "it was closed".to_owned());
            return self.fail_shot(ShotError::LoadingScreen(reason));
        }
        let Some(shot) = self.shot.as_mut() else {
            return Ok(());
        };
        let after = shot.loading_screen_opened.unwrap_or(shot.started).elapsed();
        match shot.gate.step(&frame, after) {
            ShotStep::Wait => Ok(()),
            ShotStep::Capture => {
                tracing::info!("shot: the world is ready after {:.1}s", after.as_secs_f32());
                self.log_shot_pose();
                self.begin_loading_screen_or_capture()
            }
            ShotStep::TimedOut(blocker) => {
                shot.progress = Progress::Reported;
                Err(ShotError::TimedOut { blocker, after })
            }
        }
    }

    /// Where the shot's camera stands and looks, beside the player's soles: the camera stays parked
    /// at the spawn point, so the frame and the aim come from there, not from the player's eye.
    fn log_shot_pose(&self) {
        let game_units = |position: Vec3| {
            let position = bethesda_space::position_from_engine(position);
            format!("({:.1}, {:.1}, {:.1})", position.x, position.y, position.z)
        };
        tracing::debug!(
            "shot: camera parked at {} looking yaw {:.1} pitch {:.1}; player soles at {}",
            game_units(self.camera.eye),
            self.camera_controller.yaw().to_degrees(),
            self.camera_controller.pitch().to_degrees(),
            self.sim.player_body().map_or_else(
                || "none (not spawned)".to_owned(),
                |body| game_units(body.feet)
            ),
        );
    }

    /// Opens the loading screen the shot was asked for, to be photographed once it is all shown;
    /// without one the frame is due.
    fn begin_loading_screen_or_capture(&mut self) -> Result<(), ShotError> {
        let Some(shot) = self.shot.as_mut() else {
            return Ok(());
        };
        let Some(name) = shot.loading_screen.take_wanted() else {
            shot.progress = match shot.replay_plan.take() {
                Some(plan) => Progress::Replaying(Box::new(Replay::start(plan)?)),
                None => Progress::Due,
            };
            return Ok(());
        };
        let settle_frames = shot.config.settle_frames;
        if let Err(error) = self.open_loading_screen_preview(&ScreenRequest::Named(name), true) {
            return self.fail_shot(ShotError::LoadingScreen(error.to_string()));
        }
        if let Some(shot) = self.shot.as_mut() {
            shot.gate = ShotGate::for_loading_screen(settle_frames);
            shot.loading_screen_opened = Some(Instant::now());
        }
        Ok(())
    }

    fn fail_shot(&mut self, error: ShotError) -> Result<(), ShotError> {
        if let Some(shot) = self.shot.as_mut() {
            shot.progress = Progress::Reported;
        }
        Err(error)
    }

    /// Whether the loading screen being photographed is not yet all shown.
    fn shot_loading_screen_pending(&mut self) -> bool {
        let opened = self
            .shot
            .as_ref()
            .is_some_and(|shot| shot.loading_screen == LoadingScreenStage::Opened);
        opened && !self.loading_screen_fully_shown()
    }

    fn shot_frame(&self, loading_screen_pending: bool) -> ShotFrame {
        let first_person = self
            .shot
            .as_ref()
            .is_some_and(|shot| shot.config.first_person);
        ShotFrame {
            loading_screen_pending,
            world_shown: self.flow.phase() == Phase::InGame && self.flow.overlay_alpha() == 0.0,
            screen_faded: self.screen_fade.covers_world(),
            hud_pending: self.shot_shows_hud() && !self.hud_shown(&self.sim.hud_snapshot()),
            cells_streamed: self.streamer.fully_streamed(),
            textures_pending: self.texture_residency.stats.pending,
            materials_bound: !self.material_bg_dirty,
            weather_settled: self
                .sim
                .weather_snapshot()
                .is_none_or(|weather| weather.previous.is_none()),
            player_placed: !first_person || self.sim.player_eye().is_some(),
            pipboy_ready: !first_person || self.pipboy_env.open.is_none(),
            exposure: self.lighting.exposure.readout.exposure,
        }
    }

    /// The HUD feed the frame draws: the player has spawned and the flow shows the HUD.
    pub(in crate::rendering) fn hud_shown(&self, snapshot: &HudSnapshot) -> bool {
        snapshot.visible && self.flow.hud_visible()
    }

    /// Records the copy of the finished frame when the shot is due or the replay wants it.
    pub(in crate::rendering) fn begin_shot_capture(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::Texture,
    ) -> Option<ShotCapture> {
        let replay_wants_frame = self.replay_wants_frame();
        let shot = self.shot.as_mut()?;
        if !matches!(shot.progress, Progress::Due) && !replay_wants_frame {
            return None;
        }
        let expected = shot.config.window_size;
        let actual = PhysicalSize::new(frame.width(), frame.height());
        let recorded = if actual != expected {
            Err(ShotError::SizeMismatch { expected, actual })
        } else if replay_wants_frame {
            FrameReadback::encode(&self.device, encoder, frame)
                .map(ShotCapture::Replay)
                .map_err(|error| ShotError::Replay(error.into()))
        } else {
            PendingFrame::record(&self.device, encoder, frame, shot.config.path.clone())
                .map(ShotCapture::Single)
                .map_err(ShotError::from)
        };
        match recorded {
            Ok(capture) => Some(capture),
            Err(error) => {
                shot.progress = Progress::Failed(error);
                None
            }
        }
    }

    /// Writes the frame once its copy has been submitted: the single frame, after which the game
    /// quits, or a replay frame.
    pub(in crate::rendering) fn finish_shot_capture(&mut self, capture: Option<ShotCapture>) {
        let pending = match capture {
            Some(ShotCapture::Single(pending)) => pending,
            Some(ShotCapture::Replay(readback)) => return self.finish_replay_frame(Some(readback)),
            None => return self.finish_replay_frame(None),
        };
        let written = pending.write(&self.device);
        let Some(shot) = self.shot.as_mut() else {
            return;
        };
        match written {
            Ok(path) => {
                tracing::info!("shot: wrote {}", path.display());
                shot.progress = Progress::Written;
                self.quit_requested = true;
            }
            Err(error) => shot.progress = Progress::Failed(error.into()),
        }
    }
}
