//! The Pip-Boy's part of a frame: the view following the arm, the wrist screen's place in the
//! window, the screen texture painted before the world and the window overlay after it.

use egui::Vec2;
use glam::{Mat4, Vec3};

use super::State;
use super::beth_fov_to_vertical;
use super::camera::Camera;
use super::debug_skip::DebugPass;
use super::first_person::body::CameraPose;
use super::pipboy::screen_mapping::ProjectedScreen;
use super::texture_streaming::demand::ScreenView;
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
/// with: the menu camera's while the Pip-Boy is fully up and drawn on the wrist,
/// `world_vertical_fov_degrees` otherwise. Without a wrist Pip-Boy (free camera, player not
/// placed, no animation) the shell is over the window and the world keeps its own field of view.
/// Assumption: the raise and lower transition in vanilla is not measured yet, so the world's field
/// of view is kept until the Pip-Boy is fully up; pending the vanilla timing capture.
pub(super) fn view_vertical_fov_degrees(
    world_vertical_fov_degrees: f32,
    presence: PipBoyPresence,
    wrist_drawn: bool,
) -> f32 {
    if presence == PipBoyPresence::Up && wrist_drawn {
        PIPBOY_MENU_VERTICAL_FOV_DEGREES
    } else {
        world_vertical_fov_degrees
    }
}

/// The screen the texture streamer measures demand against: the narrowest field of view the frame
/// takes shows textures largest. That is the menu camera's while the Pip-Boy is up, which
/// magnifies the world behind it, and otherwise the world's without the sprint widening.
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
}

/// Sets this frame's view (the followed camera bone and the field of view together, so nothing
/// projects with last frame's) and returns the wrist screen as `project` places it in that view,
/// `None` while the Pip-Boy is not shown.
pub(super) fn follow_wrist(
    camera: &mut Camera,
    frame: WristFrame,
    followed: Option<CameraPose>,
    project: impl FnOnce(Mat4) -> Option<ProjectedScreen>,
) -> Option<ProjectedScreen> {
    aim_camera(camera, followed);
    camera.fovy = view_vertical_fov_degrees(
        frame.world_vertical_fov_degrees,
        frame.presence,
        followed.is_some(),
    );
    pipboy_shown(frame.open, frame.presence)
        .then(|| project(camera.build_view_projection_matrix()))
        .flatten()
}

impl State {
    fn pipboy_open_and_shown(&self) -> (bool, bool) {
        let open = self.sim.pipboy_snapshot().model.open;
        (open, pipboy_shown(open, self.sim.pipboy_presence()))
    }

    /// After the first-person body is posed: the frame's view takes the animated camera bone while
    /// the Pip-Boy is anywhere but down, and the shown Pip-Boy learns where its wrist screen is.
    pub(super) fn follow_pipboy_wrist(&mut self, followed: Option<CameraPose>) {
        let (open, _) = self.pipboy_open_and_shown();
        let frame = WristFrame {
            open,
            presence: self.sim.pipboy_presence(),
            world_vertical_fov_degrees: beth_fov_to_vertical(self.world_fov_beth + self.fov_adjust),
        };
        let window_px = Vec2::new(self.config.width as f32, self.config.height as f32);
        let first_person = &self.first_person;
        let projected = follow_wrist(&mut self.camera, frame, followed, |view_projection| {
            first_person.pipboy_screen(view_projection, window_px)
        });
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
    fn the_view_takes_the_menu_field_of_view_exactly_while_the_pipboy_is_up_and_drawn_on_the_wrist()
    {
        let world = 43.0;
        for (presence, wrist_drawn, expected) in [
            (PipBoyPresence::Down, true, world),
            (PipBoyPresence::Raising, true, world),
            (PipBoyPresence::Up, true, PIPBOY_MENU_VERTICAL_FOV_DEGREES),
            (PipBoyPresence::Up, false, world),
            (PipBoyPresence::Lowering, true, world),
        ] {
            assert_eq!(
                view_vertical_fov_degrees(world, presence, wrist_drawn),
                expected,
                "{presence:?}, wrist drawn: {wrist_drawn}"
            );
        }
    }

    mod frame_order {
        use egui::Pos2;

        use super::*;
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

        fn to_world() -> Mat4 {
            Mat4::from_rotation_y(0.3)
        }

        fn wrist_pose() -> CameraPose {
            let eye = Vec3::new(1.0, 0.5, 12.0);
            CameraPose {
                eye,
                forward: -eye.normalize(),
                up: Vec3::Y,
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
            }
        }

        /// The wrist screen as the frame loop places it, with the real surface projection.
        fn wrist_screen(
            camera: &mut Camera,
            presence: PipBoyPresence,
            followed: Option<CameraPose>,
            window: Vec2,
        ) -> Option<ProjectedScreen> {
            let surface = ScreenSurface::facing_square();
            follow_wrist(camera, frame(presence), followed, |view_projection| {
                Some(surface.project(to_world(), view_projection, window))
            })
        }

        /// The window pixel the aimed texture point is drawn at by the camera the frame draws with.
        fn aimed_pixel_drawn_by(camera: &Camera, window: Vec2) -> Pos2 {
            let on_square = Vec3::new(AIMED_UV.x * 2.0 - 1.0, 1.0 - AIMED_UV.y * 2.0, 0.0);
            let clip = camera.build_view_projection_matrix() * to_world() * on_square.extend(1.0);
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
        fn the_frame_that_raises_the_pipboy_up_maps_the_pointer_with_the_menu_field_of_view() {
            for window in WINDOWS {
                let mut camera = camera_of_last_frame(WORLD_VFOV_DEGREES, window);
                let screen =
                    wrist_screen(&mut camera, PipBoyPresence::Up, Some(wrist_pose()), window)
                        .unwrap();
                assert_eq!(camera.fovy, PIPBOY_MENU_VERTICAL_FOV_DEGREES);
                assert_eq!(
                    row_under(aimed_pixel_drawn_by(&camera, window), &screen),
                    Some(AIMED_ROW),
                    "{window}"
                );
            }
        }

        #[test]
        fn the_frame_that_lowers_the_pipboy_maps_the_pointer_with_the_world_field_of_view() {
            for window in WINDOWS {
                let mut camera = camera_of_last_frame(PIPBOY_MENU_VERTICAL_FOV_DEGREES, window);
                let screen = wrist_screen(
                    &mut camera,
                    PipBoyPresence::Lowering,
                    Some(wrist_pose()),
                    window,
                )
                .unwrap();
                assert_eq!(camera.fovy, WORLD_VFOV_DEGREES);
                assert_eq!(
                    row_under(aimed_pixel_drawn_by(&camera, window), &screen),
                    Some(AIMED_ROW),
                    "{window}"
                );
            }
        }

        #[test]
        fn an_open_pipboy_without_a_drawn_wrist_keeps_the_world_field_of_view() {
            let window = WINDOWS[0];
            let mut camera = camera_of_last_frame(PIPBOY_MENU_VERTICAL_FOV_DEGREES, window);
            wrist_screen(&mut camera, PipBoyPresence::Up, None, window);
            assert_eq!(camera.fovy, WORLD_VFOV_DEGREES);
        }

        #[test]
        fn a_closed_pipboy_that_is_down_places_no_wrist_screen() {
            let window = WINDOWS[0];
            let mut camera = camera_of_last_frame(WORLD_VFOV_DEGREES, window);
            let closed = WristFrame {
                open: false,
                ..frame(PipBoyPresence::Down)
            };
            let surface = ScreenSurface::facing_square();
            let screen = follow_wrist(&mut camera, closed, Some(wrist_pose()), |view| {
                Some(surface.project(to_world(), view, window))
            });
            assert_eq!(screen, None);
        }
    }

    mod streaming_demand {
        use glam::Vec3;

        use super::*;
        use crate::assets::types::texture::TextureLayout;
        use crate::rendering::texture_streaming::ResidencyPolicy;
        use crate::rendering::texture_streaming::demand::DemandView;

        const WINDOW_PX: (u32, u32) = (1920, 1080);
        const POLICY: ResidencyPolicy = ResidencyPolicy {
            global_skip: 0,
            max_anisotropy: 16,
        };

        fn layout_2048() -> TextureLayout {
            TextureLayout {
                format: wgpu::TextureFormat::Bc1RgbaUnorm,
                block_bytes: 8,
                block_dim: 4,
                width: 2048,
                height: 2048,
                mip_count: 12,
                data_offset: 0,
            }
        }

        /// Mips the streamer skips for a 2048 texture tiled every 2 m (140 units) on a wall
        /// `distance` units away, through `screen`.
        fn skip_for(screen: ScreenView, distance: f32) -> u32 {
            let view = DemandView::new(Some(Vec3::ZERO), screen, 0.0);
            let wall = Vec3::new(0.0, 0.0, -distance);
            let demand = view.pixels_per_uv(wall, wall, 140.0);
            POLICY.initial_skip(demand, &layout_2048())
        }

        #[test]
        fn the_world_behind_the_menu_camera_asks_for_finer_mips_than_the_world_field_of_view() {
            let world = streaming_screen(43.0, 43.0, WINDOW_PX);
            let menu = streaming_screen(43.0, PIPBOY_MENU_VERTICAL_FOV_DEGREES, WINDOW_PX);
            // 5 m, 20 m and 50 m behind the Pip-Boy: 70 engine units to the metre.
            let skips: Vec<(u32, u32)> = [350.0, 1400.0, 3500.0]
                .map(|distance| (skip_for(world, distance), skip_for(menu, distance)))
                .into();
            assert_eq!(skips, [(1, 0), (3, 2), (5, 3)]);
        }

        #[test]
        fn the_streamer_measures_against_the_narrowest_view_the_frame_takes() {
            let wider_in_a_sprint = streaming_screen(43.0, 47.0, WINDOW_PX);
            assert_eq!(wider_in_a_sprint.vertical_fov, 43f32.to_radians());
            let menu_up = streaming_screen(43.0, PIPBOY_MENU_VERTICAL_FOV_DEGREES, WINDOW_PX);
            assert_eq!(
                menu_up.vertical_fov,
                PIPBOY_MENU_VERTICAL_FOV_DEGREES.to_radians()
            );
            assert_eq!((menu_up.width, menu_up.height), WINDOW_PX);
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
