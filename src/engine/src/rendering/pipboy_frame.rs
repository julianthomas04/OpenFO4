//! The Pip-Boy's part of a frame: the view following the arm, the wrist screen's place in the
//! window, the screen texture painted before the world and the window overlay after it.

use egui::Vec2;
use glam::Vec3;

use super::State;
use super::camera::Camera;
use super::debug_skip::DebugPass;
use super::first_person::body::CameraPose;
use crate::sim::pipboy::PipBoyPresence;

/// Whether the Pip-Boy is shown: open, or still on its way down after closing.
fn pipboy_shown(open: bool, presence: PipBoyPresence) -> bool {
    open || !presence.is_down()
}

/// The vertical field of view, in degrees, of the camera vanilla renders the open Pip-Boy menu
/// through. It stays fixed across aspect ratios (the horizontal angle widens with the window) and
/// does not follow `fDefaultWorldFOV` or `fDefault1stPersonFOV`. Measured from vanilla captures by
/// fitting the converted Pip-Boy mesh at the animated `Camera` bone: at 1920x1080 (job
/// `20261213-0757-fov_base`) the focal length is 4524 px (4500 +-100), 13.7 degrees vertical; at
/// 1440x1080 (job `20261213-1636-fov_aspect`) it is 4601 px, 13.4 degrees vertical. A fixed
/// vertical angle predicts 4500 px at both sizes, a fixed horizontal one 3377 px at 1440x1080; the
/// latter fit worse (edge score 0.315 against 0.451).
pub(super) const PIPBOY_MENU_VERTICAL_FOV_DEGREES: f32 = 13.7;

/// The vertical field of view of the view that world and first-person meshes are both drawn
/// with: the menu camera's while the Pip-Boy is fully up, `world_vertical_fov_degrees` otherwise
/// (assumption: the raise and lower transition in vanilla is not measured yet, so the world's field
/// of view is kept until the Pip-Boy is fully up; pending the vanilla timing capture).
pub(super) fn view_vertical_fov_degrees(
    world_vertical_fov_degrees: f32,
    presence: PipBoyPresence,
) -> f32 {
    if presence == PipBoyPresence::Up {
        PIPBOY_MENU_VERTICAL_FOV_DEGREES
    } else {
        world_vertical_fov_degrees
    }
}

impl State {
    fn pipboy_open_and_shown(&self) -> (bool, bool) {
        let open = self.sim.pipboy_snapshot().model.open;
        (open, pipboy_shown(open, self.sim.pipboy_presence()))
    }

    /// After the first-person body is posed: the view takes the animated camera bone while the
    /// Pip-Boy is anywhere but down, and the shown Pip-Boy learns where its wrist screen is.
    pub(super) fn follow_pipboy_wrist(&mut self, followed: Option<CameraPose>) {
        aim_camera(&mut self.camera, followed);
        let (_, shown) = self.pipboy_open_and_shown();
        let projected = shown
            .then(|| {
                let window_px = Vec2::new(self.config.width as f32, self.config.height as f32);
                self.first_person
                    .pipboy_screen(self.camera.build_view_projection_matrix(), window_px)
            })
            .flatten();
        self.pipboy.set_wrist_screen(projected);
    }

    /// Paints the Pip-Boy while it is open or on its way, before the world is drawn so the wrist
    /// screen shows this frame; darkens the screen once it is down.
    pub(super) fn paint_pipboy_screen(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let (open, shown) = self.pipboy_open_and_shown();
        self.pipboy.sync_open(open, shown);
        if !shown {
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

    #[test]
    fn the_view_takes_the_menu_field_of_view_exactly_while_the_pipboy_is_up() {
        let world = 43.0;
        for (presence, expected) in [
            (PipBoyPresence::Down, world),
            (PipBoyPresence::Raising, world),
            (PipBoyPresence::Up, PIPBOY_MENU_VERTICAL_FOV_DEGREES),
            (PipBoyPresence::Lowering, world),
        ] {
            assert_eq!(view_vertical_fov_degrees(world, presence), expected);
        }
    }

    #[test]
    fn the_pipboy_is_shown_while_open_and_on_its_way_down_but_not_once_down() {
        assert!(pipboy_shown(true, PipBoyPresence::Raising));
        assert!(
            pipboy_shown(true, PipBoyPresence::Down),
            "opened before the arm moved"
        );
        assert!(pipboy_shown(false, PipBoyPresence::Lowering));
        assert!(!pipboy_shown(false, PipBoyPresence::Down));
    }
}
