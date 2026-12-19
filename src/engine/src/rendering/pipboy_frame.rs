//! The Pip-Boy's part of a frame: the view following the arm, the wrist screen's place in the
//! window, the screen texture painted before the world and the window overlay after it.

use egui::Vec2;
use glam::{Mat4, Vec3};

use super::State;
use super::beth_fov_to_vertical;
use super::camera::Camera;
use super::debug_skip::DebugPass;
use super::first_person::body::{CameraPose, FollowedView};
use super::hud::DisplayView;
use super::pipboy::screen_mapping::ProjectedScreen;
use super::pipboy_camera_trace::WristCamera;
use super::texture_streaming::demand::ScreenView;
use super::viewmodel_view;
use crate::sim::pipboy::PipBoyPresence;

/// Whether the Pip-Boy is shown: open, or still on its way down after closing.
fn pipboy_shown(open: bool, presence: PipBoyPresence) -> bool {
    open || !presence.is_down()
}

/// Bethesda degrees one unit of the clips' `Camera Control` channel adds to the first-person
/// field of view. Default, no game field gives it: derived from one case, `pipboyIdle`'s key of
/// -5.5909 against the vanilla menu camera fit on the converted Pip-Boy (focal length 4524 px at
/// 1920x1080, jobs `20261213-0757-fov_base` and `20261213-1636-fov_aspect`: 13.6 degrees
/// vertical, 23.9 Bethesda degrees), which is 80 minus 56.1, 10.0 per unit. The 80 equals the default
/// `fDefault1stPersonFOV`, but a capture with that key at 30 left the raised Pip-Boy's size unchanged,
/// so the base of the first-person meshes' view angle is not that key; see
/// [`FIRST_PERSON_MESH_FOV_BASE`].
/// Not yet checked against a second measured case: the sprint clips' +0.95 to +0.99 predict 9.5
/// to 9.9 degrees of widening, and the only sprint figure at hand, `SPRINT_FOV_ADJUST`, is
/// feel-tuned and not measured for the world or for the first-person meshes.
const FIRST_PERSON_FOV_PER_CAMERA_CONTROL: f32 = 10.0;
/// The Bethesda field of view the first-person meshes (weapon, arms, Pip-Boy) are drawn with
/// before the clips' `Camera Control` channel moves it. Measured in the original as independent of
/// `fDefault1stPersonFOV`: with that setting at 30, two weapons kept their size (ratios 1.0002 and
/// 1.0000 against the default) and the Pip-Boy glass its scale (1.0000). Whether it is a constant
/// or the setting `fDefaultFOV` is not established.
pub(super) const FIRST_PERSON_MESH_FOV_BASE: f32 = 80.0;
/// The Bethesda field of view a channel value may move the first-person one to; keeps the
/// projection usable whatever a clip keys.
const FIRST_PERSON_FOV_RANGE: std::ops::RangeInclusive<f32> = 1.0..=179.0;

/// The vertical field of view, in degrees, the first-person meshes (the viewmodel pass) are drawn
/// with: [`FIRST_PERSON_MESH_FOV_BASE`], moved by the clips' `Camera Control` channel while the
/// arm leads the field of view (`arm`: the Pip-Boy is anywhere but down; the channel ramps to
/// -5.59 over its raise and back over the lower), and by the sprint widening otherwise. The world
/// keeps its own field of view throughout, as vanilla's background does (capture
/// `game-harness_selfanim-pipboy-timing-capture.md`: no change of scale while it is visible), and
/// so does not move the meshes' when its setting differs.
pub(super) fn viewmodel_vertical_fov_degrees(
    sprint_fov_adjust_beth: f32,
    arm: Option<&FollowedView>,
) -> f32 {
    let fov = match arm {
        Some(view) => {
            FIRST_PERSON_MESH_FOV_BASE + FIRST_PERSON_FOV_PER_CAMERA_CONTROL * view.camera_control
        }
        None => FIRST_PERSON_MESH_FOV_BASE + sprint_fov_adjust_beth,
    };
    beth_fov_to_vertical(fov.clamp(
        *FIRST_PERSON_FOV_RANGE.start(),
        *FIRST_PERSON_FOV_RANGE.end(),
    ))
}

/// The screen the texture streamer measures demand against: the narrowest field of view the
/// world is drawn with, the world's without the sprint widening.
pub(super) fn streaming_screen(
    world_vertical_fov_degrees: f32,
    frame_vertical_fov_degrees: f32,
    window_px: (u32, u32),
) -> ScreenView {
    ScreenView {
        vertical_fov: world_vertical_fov_degrees
            .min(frame_vertical_fov_degrees)
            .to_radians(),
        width: window_px.0,
        height: window_px.1,
    }
}

/// What the Pip-Boy decides about this frame's view, read after the sim has ticked.
#[derive(Clone, Copy)]
pub(super) struct WristFrame {
    pub open: bool,
    pub presence: PipBoyPresence,
    pub world_vertical_fov_degrees: f32,
    /// The sprint's widening of the view in Bethesda degrees; the meshes follow it when no arm
    /// leads the view.
    pub sprint_fov_adjust_beth: f32,
}

/// This frame's view of the first-person meshes.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct WristView {
    pub viewmodel_vertical_fov_degrees: f32,
    /// The wrist screen as the viewmodel camera places it; `None` while the Pip-Boy is not shown.
    pub screen: Option<ProjectedScreen>,
}

/// Sets this frame's view (the followed camera bone and the world's field of view together, so
/// nothing projects with last frame's) and returns the viewmodel's field of view with the wrist
/// screen as `project` places it through the viewmodel camera: a view relative to the followed
/// eye, as the rig is (`viewmodel_view`).
pub(super) fn follow_wrist(
    camera: &mut Camera,
    frame: WristFrame,
    followed: Option<&FollowedView>,
    project: impl FnOnce(Mat4) -> Option<ProjectedScreen>,
) -> WristView {
    aim_camera(camera, followed.map(|view| view.pose));
    camera.fovy = frame.world_vertical_fov_degrees;
    let arm_leads_fov = followed.filter(|_| !frame.presence.is_down());
    let viewmodel_vertical_fov_degrees =
        viewmodel_vertical_fov_degrees(frame.sprint_fov_adjust_beth, arm_leads_fov);
    let screen = pipboy_shown(frame.open, frame.presence)
        .then(|| {
            let pose = viewmodel_view::viewmodel_pose(camera, followed.map(|view| &view.pose));
            project(viewmodel_view::view_projection(
                camera,
                &pose,
                viewmodel_vertical_fov_degrees,
            ))
        })
        .flatten();
    WristView {
        viewmodel_vertical_fov_degrees,
        screen,
    }
}

impl State {
    fn pipboy_open_and_shown(&self) -> (bool, bool) {
        let open = self.sim.pipboy_snapshot().model.open;
        (open, pipboy_shown(open, self.sim.pipboy_presence()))
    }

    /// After the first-person body is posed: the frame's view takes the animated camera bone, the
    /// viewmodel its field of view (the `Camera Control` channel's while the Pip-Boy is anywhere
    /// but down), and the shown Pip-Boy learns where its wrist screen is.
    pub(super) fn follow_pipboy_wrist(&mut self, followed: Option<FollowedView>) {
        let (open, _) = self.pipboy_open_and_shown();
        let frame = WristFrame {
            open,
            presence: self.sim.pipboy_presence(),
            world_vertical_fov_degrees: beth_fov_to_vertical(self.world_fov_beth + self.fov_adjust),
            sprint_fov_adjust_beth: self.fov_adjust,
        };
        let window_px = Vec2::new(self.config.width as f32, self.config.height as f32);
        let first_person = &self.first_person;
        let view = follow_wrist(
            &mut self.camera,
            frame,
            followed.as_ref(),
            |view_projection| first_person.pipboy_screen(view_projection, window_px),
        );
        self.record_wrist_camera(WristCamera {
            presence: frame.presence,
            followed,
            world_vertical_fov_degrees: frame.world_vertical_fov_degrees,
            viewmodel_vertical_fov_degrees: view.viewmodel_vertical_fov_degrees,
            glass: view
                .screen
                .as_ref()
                .and_then(ProjectedScreen::glass_window_bounds),
        });
        self.pipboy.set_wrist_screen(view.screen);
    }

    /// Paints the Pip-Boy while its menu is open, before the world is drawn so the wrist screen
    /// shows this frame; darkens the screen when the menu closes, while the arm is still lowering,
    /// as vanilla's screen goes blank with the close, not once the arm is down.
    pub(super) fn paint_pipboy_screen(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let (open, shown) = self.pipboy_open_and_shown();
        self.pipboy.sync_open(open, shown);
        if !open {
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
        view: DisplayView<'_>,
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

    /// `pipboyIdle`'s `Camera Control` key.
    const RAISED_CAMERA_CONTROL: f32 = -5.5909;

    fn followed(camera_control: f32) -> FollowedView {
        FollowedView {
            pose: CameraPose {
                eye: Vec3::ZERO,
                forward: Vec3::NEG_Z,
                up: Vec3::Y,
            },
            camera_control,
        }
    }

    #[test]
    fn the_viewmodel_takes_the_mesh_base_moved_by_the_camera_control_channel() {
        let viewmodel =
            |camera_control| viewmodel_vertical_fov_degrees(0.0, Some(&followed(camera_control)));
        assert!((viewmodel(0.0) - beth_fov_to_vertical(80.0)).abs() < 1e-4);
        // The vanilla menu camera fit: 4524 px focal length at 1080 pixels high, 13.6 degrees.
        let raised = viewmodel(RAISED_CAMERA_CONTROL);
        assert!((raised - 13.6).abs() < 0.15, "{raised}");
    }

    #[test]
    fn without_a_followed_view_the_viewmodel_keeps_the_mesh_base_and_follows_the_sprint_widening() {
        assert_eq!(
            viewmodel_vertical_fov_degrees(0.0, None),
            beth_fov_to_vertical(FIRST_PERSON_MESH_FOV_BASE)
        );
        assert_eq!(
            viewmodel_vertical_fov_degrees(10.0, None),
            beth_fov_to_vertical(FIRST_PERSON_MESH_FOV_BASE + 10.0)
        );
    }

    #[test]
    fn a_channel_value_beyond_any_usable_field_of_view_is_held_at_the_narrowest() {
        let narrowest = viewmodel_vertical_fov_degrees(0.0, Some(&followed(-20.0)));
        assert!((narrowest - beth_fov_to_vertical(1.0)).abs() < 1e-5);
    }

    mod frame_order {
        use egui::Pos2;

        use glam::Quat;

        use super::*;
        use crate::rendering::first_person::body::{BodyView, followed_view};
        use crate::rendering::first_person::test_eyes::{LARGE_COORDINATES, NEAR_ORIGIN};
        use crate::rendering::pipboy::screen_mapping::{
            ScreenMapping, ScreenSurface, WindowToStage,
        };
        use crate::rendering::pipboy::stage::StageFit;

        const WORLD_VFOV_DEGREES: f32 = 43.0;
        const WINDOWS: [Vec2; 2] = [Vec2::new(1920.0, 1080.0), Vec2::new(1440.0, 1080.0)];
        const TEXTURE: Vec2 = Vec2::new(800.0, 400.0);
        const ROW_HEIGHT: f32 = 40.0;
        const AIMED_ROW: u32 = 7;
        const AIMED_UV: Vec2 = Vec2::new(0.3, (AIMED_ROW as f32 + 0.5) * ROW_HEIGHT / TEXTURE.y);

        const WRIST_EYE: Vec3 = Vec3::new(1.0, 0.5, 12.0);

        /// The screen square, drawn at the world's origin, in the space relative to the eye.
        fn to_view() -> Mat4 {
            Mat4::from_translation(-WRIST_EYE) * Mat4::from_rotation_y(0.3)
        }

        fn wrist_view(camera_control: f32) -> FollowedView {
            FollowedView {
                pose: CameraPose {
                    eye: WRIST_EYE,
                    forward: -WRIST_EYE.normalize(),
                    up: Vec3::Y,
                },
                camera_control,
            }
        }

        /// The camera as the previous frame left it, with `fovy_degrees` it was drawn with.
        fn camera_of_last_frame(fovy_degrees: f32, window: Vec2) -> Camera {
            Camera {
                aspect: window.x / window.y,
                fovy: fovy_degrees,
                ..camera()
            }
        }

        fn frame(presence: PipBoyPresence) -> WristFrame {
            WristFrame {
                open: true,
                presence,
                world_vertical_fov_degrees: WORLD_VFOV_DEGREES,
                sprint_fov_adjust_beth: 0.0,
            }
        }

        /// The wrist view as the frame loop places it, with the real surface projection.
        fn wrist(
            camera: &mut Camera,
            frame: WristFrame,
            followed: Option<&FollowedView>,
            window: Vec2,
        ) -> WristView {
            let surface = ScreenSurface::facing_square();
            follow_wrist(camera, frame, followed, |view_projection| {
                Some(surface.project(to_view(), view_projection, window))
            })
        }

        /// The window pixel the aimed texture point is drawn at through `view_projection`.
        fn aimed_pixel_drawn_by(view_projection: Mat4, window: Vec2) -> Pos2 {
            let on_square = Vec3::new(AIMED_UV.x * 2.0 - 1.0, 1.0 - AIMED_UV.y * 2.0, 0.0);
            let clip = view_projection * to_view() * on_square.extend(1.0);
            let ndc = clip.truncate().truncate() / clip.w;
            Pos2::new(
                f32::midpoint(ndc.x, 1.0) * window.x,
                f32::midpoint(1.0, -ndc.y) * window.y,
            )
        }

        fn row_under(pointer: Pos2, screen: &ProjectedScreen) -> Option<u32> {
            let mapping = ScreenMapping {
                projected: screen,
                texture_fit: StageFit::new(TEXTURE, TEXTURE, 1.0),
                texture_px: TEXTURE,
            };
            let stage = mapping.window_to_stage(pointer)?;
            Some((stage.y / ROW_HEIGHT).floor() as u32)
        }

        #[test]
        fn every_frame_of_the_raise_and_lower_maps_the_pointer_as_the_viewmodel_draws_the_screen() {
            for window in WINDOWS {
                for (presence, camera_control) in [
                    (PipBoyPresence::Raising, -1.2),
                    (PipBoyPresence::Up, RAISED_CAMERA_CONTROL),
                    (PipBoyPresence::Lowering, -4.1),
                ] {
                    let mut camera = camera_of_last_frame(13.6, window);
                    let followed = wrist_view(camera_control);
                    let view = wrist(&mut camera, frame(presence), Some(&followed), window);
                    assert_eq!(camera.fovy, WORLD_VFOV_DEGREES, "the world keeps its view");
                    let drawn_by = viewmodel_view::view_projection(
                        &camera,
                        &followed.pose,
                        view.viewmodel_vertical_fov_degrees,
                    );
                    assert_eq!(
                        row_under(
                            aimed_pixel_drawn_by(drawn_by, window),
                            &view.screen.unwrap()
                        ),
                        Some(AIMED_ROW),
                        "{window} {presence:?}"
                    );
                }
            }
        }

        /// How far the animation moves the Pip-Boy's screen per frame, in model units: a fifth of
        /// the spacing of f32 values at the far spawn.
        const SCREEN_STEP: f32 = 2e-4;

        const FRAMES: usize = 40;

        /// The glass of the wrist screen with the player's eye at `eye` and the arm `frame` steps
        /// into an animation, the view held still: the body placed as `followed_view` places it,
        /// the screen's joint at a model point about where the raised Pip-Boy has it.
        fn glass_with_the_player_at(eye: Vec3, frame_index: usize) -> egui::Rect {
            let window = WINDOWS[0];
            let view = BodyView {
                eye,
                yaw: 0.8,
                pitch: 0.3,
                eye_drop: 0.0,
            };
            let rest = Mat4::from_translation(Vec3::new(0.0, 12.0, 0.0));
            let animated = Mat4::from_rotation_translation(
                Quat::from_rotation_y(0.1),
                Vec3::new(0.2, 12.4, -0.3),
            );
            let (transform, followed) = followed_view(&view, rest, animated, RAISED_CAMERA_CONTROL);
            let joint = Mat4::from_translation(Vec3::new(
                0.5 + frame_index as f32 * SCREEN_STEP,
                11.9,
                -12.6,
            ));
            let surface = ScreenSurface::facing_square();
            let mut camera = camera_of_last_frame(13.6, window);
            let view = follow_wrist(
                &mut camera,
                frame(PipBoyPresence::Up),
                Some(&followed),
                |view_projection| Some(surface.project(transform * joint, view_projection, window)),
            );
            view.screen.unwrap().glass_window_bounds().unwrap()
        }

        #[test]
        fn the_wrist_screen_moves_as_smoothly_at_large_coordinates_as_near_the_origin() {
            let near: Vec<_> = (0..FRAMES)
                .map(|frame_index| glass_with_the_player_at(NEAR_ORIGIN, frame_index))
                .collect();
            assert!(
                near.windows(2)
                    .all(|pair| (pair[1].center() - pair[0].center()).length() > 0.03),
                "the animation moves the glass by a visible fraction of a pixel per frame"
            );
            for eye in LARGE_COORDINATES {
                for (frame_index, near) in near.iter().enumerate() {
                    let far = glass_with_the_player_at(eye, frame_index);
                    assert!(
                        (far.min - near.min).abs().max_elem() < 1e-3
                            && (far.max - near.max).abs().max_elem() < 1e-3,
                        "{eye}, frame {frame_index}: {far:?} vs {near:?}"
                    );
                }
            }
        }

        #[test]
        fn an_open_pipboy_without_a_drawn_wrist_keeps_the_world_field_of_view_and_the_mesh_base() {
            let window = WINDOWS[0];
            let mut camera = camera_of_last_frame(13.6, window);
            let view = wrist(&mut camera, frame(PipBoyPresence::Up), None, window);
            assert_eq!(camera.fovy, WORLD_VFOV_DEGREES);
            assert_eq!(
                view.viewmodel_vertical_fov_degrees,
                beth_fov_to_vertical(FIRST_PERSON_MESH_FOV_BASE)
            );
        }

        #[test]
        fn a_closed_pipboy_that_is_down_places_no_wrist_screen() {
            let window = WINDOWS[0];
            let mut camera = camera_of_last_frame(WORLD_VFOV_DEGREES, window);
            let closed = WristFrame {
                open: false,
                ..frame(PipBoyPresence::Down)
            };
            let view = wrist(&mut camera, closed, Some(&wrist_view(0.0)), window);
            assert_eq!(view.screen, None);
        }
    }

    mod streaming_demand {
        use super::*;

        const WINDOW_PX: (u32, u32) = (1920, 1080);

        #[test]
        fn the_streamer_measures_against_the_world_without_the_sprint_widening() {
            let wider_in_a_sprint = streaming_screen(43.0, 47.0, WINDOW_PX);
            assert_eq!(wider_in_a_sprint.vertical_fov, 43f32.to_radians());
            assert_eq!(
                (wider_in_a_sprint.width, wider_in_a_sprint.height),
                WINDOW_PX
            );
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
