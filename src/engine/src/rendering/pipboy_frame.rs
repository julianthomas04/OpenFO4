//! The Pip-Boy's part of a frame: the view following the arm, the wrist screen's place in the
//! window, the screen texture painted before the world and the window overlay after it.

use egui::Vec2;
use glam::Vec3;

use super::State;
use super::camera::Camera;
use super::debug_skip::DebugPass;
use super::first_person::body::CameraPose;

impl State {
    /// After the first-person body is posed: the view takes the animated camera bone while the
    /// Pip-Boy is anywhere but down, and the Pip-Boy learns where its wrist screen is.
    pub(super) fn follow_pipboy_wrist(&mut self, followed: Option<CameraPose>) {
        aim_camera(&mut self.camera, followed);
        let window_px = Vec2::new(self.config.width as f32, self.config.height as f32);
        let projected = self
            .first_person
            .pipboy_screen(self.camera.build_view_projection_matrix(), window_px);
        self.pipboy.set_wrist_screen(projected);
    }

    /// Paints the Pip-Boy while it is open or on its way, before the world is drawn so the wrist
    /// screen shows this frame; darkens the screen once it is down.
    pub(super) fn paint_pipboy_screen(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let open = self.sim.pipboy_snapshot().model.open;
        self.pipboy.sync_open(open);
        if !open && self.sim.pipboy_presence().is_down() {
            self.pipboy.darken_screen(encoder);
            return;
        }
        if self.debug_skip.skips(DebugPass::PipBoy) {
            return;
        }
        let snapshot = self.sim.pipboy_snapshot();
        self.pipboy.paint(
            &self.device,
            &self.queue,
            encoder,
            [self.config.width, self.config.height],
            &self.gpu_profiler,
            &snapshot,
        );
    }

    /// Draws what the Pip-Boy puts over the window: the shell when it is not on the wrist, and
    /// the hint bar.
    pub(super) fn render_pipboy_window(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        shows_interface: bool,
    ) {
        if !shows_interface || self.debug_skip.skips(DebugPass::PipBoy) {
            return;
        }
        self.pipboy.render_window(
            &self.device,
            &self.queue,
            encoder,
            view,
            [self.config.width, self.config.height],
            &self.gpu_profiler,
        );
    }
}

/// Puts the view on the followed camera bone, or keeps the player's view upright without one.
fn aim_camera(camera: &mut Camera, followed: Option<CameraPose>) {
    match followed {
        Some(pose) => {
            camera.eye = pose.eye;
            camera.target = pose.eye + pose.forward;
            camera.up = pose.up;
        }
        None => camera.up = Vec3::Y,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera() -> Camera {
        Camera {
            eye: Vec3::new(1.0, 2.0, 3.0),
            target: Vec3::new(1.0, 2.0, 2.0),
            up: Vec3::Y,
            aspect: 1.0,
            fovy: 70.0,
            znear: 0.1,
            zfar: 1000.0,
        }
    }

    #[test]
    fn a_followed_bone_moves_and_turns_the_view_and_none_rights_it_again() {
        let mut camera = camera();
        let pose = CameraPose {
            eye: Vec3::new(5.0, 6.0, 7.0),
            forward: Vec3::X,
            up: Vec3::new(0.0, 0.8, 0.6),
        };
        aim_camera(&mut camera, Some(pose));
        assert_eq!(
            (camera.eye, camera.target, camera.up),
            (pose.eye, pose.eye + Vec3::X, pose.up)
        );
        aim_camera(&mut camera, None);
        assert_eq!(camera.up, Vec3::Y);
        assert_eq!(camera.eye, pose.eye, "the eye is the player's to set");
    }
}
