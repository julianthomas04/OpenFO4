//! The viewmodel pass's view: the world camera's orientation through the first-person meshes' own
//! field of view, in a frame whose origin is the view's eye.
//!
//! Everything the pass draws, culls and projects is relative to that eye (see
//! `first_person::body::followed_view`), so no coordinate of the first-person rig is a world
//! position of thousands of engine units, where an f32 is too coarse for a model this close. The
//! frame uniform hands the eye's world position to the shaders as `viewmodel.yzw`, for the few
//! things that need the world position of a fragment (lighting, shadow lookups).

use glam::{Mat4, Vec4};

use super::camera::Camera;
use super::first_person::body::CameraPose;
use super::lighting::frame_uniform::FrameUniform;

/// The pose the viewmodel is viewed from: the followed camera bone's, or the world camera's own
/// while no first-person body is shown (nothing is drawn then).
pub(super) fn viewmodel_pose(camera: &Camera, followed: Option<&CameraPose>) -> CameraPose {
    followed.copied().unwrap_or_else(|| CameraPose {
        eye: camera.eye,
        forward: camera.forward(),
        up: camera.up,
    })
}

/// The view-projection of the viewmodel pass: relative to `pose.eye`, with a vertical field of
/// view of `vertical_fov_degrees`.
pub(super) fn view_projection(
    camera: &Camera,
    pose: &CameraPose,
    vertical_fov_degrees: f32,
) -> Mat4 {
    camera.projection_with_fovy(vertical_fov_degrees) * pose.eye_relative_view()
}

/// The frame uniform of the viewmodel pass: `world`'s, viewed from `pose` with the projection of
/// `camera`, the world camera, and a vertical field of view of `viewmodel_vertical_fov_degrees`.
pub(super) fn viewmodel_frame_uniform(
    world: &FrameUniform,
    camera: &Camera,
    pose: &CameraPose,
    viewmodel_vertical_fov_degrees: f32,
) -> FrameUniform {
    let view_proj = view_projection(camera, pose, viewmodel_vertical_fov_degrees);
    let half_angle_tangent = |fovy_degrees: f32| (fovy_degrees.to_radians() / 2.0).tan();
    let pixel_scale =
        half_angle_tangent(viewmodel_vertical_fov_degrees) / half_angle_tangent(camera.fovy);
    FrameUniform {
        view_proj,
        inv_view_proj: view_proj.inverse(),
        viewmodel: Vec4::new(1.0 - pixel_scale, pose.eye.x, pose.eye.y, pose.eye.z),
        ..*world
    }
}

#[cfg(test)]
mod tests {
    use glam::{Mat3, Quat, Vec2, Vec3, Vec4Swizzles};

    use super::*;
    use crate::rendering::first_person::body::{BodyView, FollowedView, followed_view};
    use crate::rendering::first_person::test_eyes::{
        FAR_SPAWN, LARGE_COORDINATES, NEAR_ORIGIN, ONE_E5_BETHESDA_UNITS,
    };

    const VIEWPORT: Vec2 = Vec2::new(1920.0, 1080.0);

    fn camera() -> Camera {
        Camera {
            eye: Vec3::new(1.0, 2.0, 3.0),
            target: Vec3::new(1.5, 1.8, 2.0),
            up: Vec3::Y,
            aspect: VIEWPORT.x / VIEWPORT.y,
            fovy: 43.0,
            znear: 0.5,
            zfar: 1000.0,
        }
    }

    fn pose_of(camera: &Camera) -> CameraPose {
        viewmodel_pose(camera, None)
    }

    fn pixel(view_proj: Mat4, point: Vec3) -> Vec2 {
        let clip = view_proj * point.extend(1.0);
        let ndc = clip.truncate().truncate() / clip.w;
        Vec2::new(ndc.x + 1.0, 1.0 - ndc.y) * 0.5 * VIEWPORT
    }

    /// What the light cluster lookup does with a viewmodel pixel (`lighting.wgsl`).
    fn cluster_pixel(uniform: &FrameUniform, viewmodel_pixel: Vec2) -> Vec2 {
        let centre = 0.5 * VIEWPORT;
        centre + (viewmodel_pixel - centre) * (1.0 - uniform.viewmodel.x)
    }

    #[test]
    fn a_viewmodel_pixel_finds_the_world_cameras_pixel_of_the_same_point_for_its_light_cluster() {
        let camera = camera();
        let world = FrameUniform {
            view_proj: camera.build_view_projection_matrix(),
            ..bytemuck::Zeroable::zeroed()
        };
        let point = Vec3::new(1.3, 1.85, 2.4);
        let pose = pose_of(&camera);
        for viewmodel_fovy in [13.6, 43.0, 50.5] {
            let viewmodel = viewmodel_frame_uniform(&world, &camera, &pose, viewmodel_fovy);
            let found = cluster_pixel(&viewmodel, pixel(viewmodel.view_proj, point - pose.eye));
            let expected = pixel(world.view_proj, point);
            assert!(
                (found - expected).abs().max_element() < 0.05,
                "{viewmodel_fovy}: {found} vs {expected}"
            );
        }
    }

    #[test]
    fn the_viewmodel_keeps_every_other_term_of_the_world_frame() {
        let camera = camera();
        let world = FrameUniform {
            camera_pos: Vec4::new(1.0, 2.0, 3.0, 1.0),
            to_sun: Vec4::new(0.0, 1.0, 0.0, 0.99),
            ..bytemuck::Zeroable::zeroed()
        };
        let viewmodel = viewmodel_frame_uniform(&world, &camera, &pose_of(&camera), 13.6);
        assert_eq!(viewmodel.camera_pos, world.camera_pos);
        assert_eq!(viewmodel.to_sun, world.to_sun);
        assert!(
            (viewmodel.view_proj * viewmodel.inv_view_proj).abs_diff_eq(Mat4::IDENTITY, 1e-4),
            "the inverse belongs to the viewmodel's projection"
        );
    }

    #[test]
    fn the_viewmodel_frame_hands_the_eye_to_the_shaders_as_the_origin_of_its_positions() {
        let camera = camera();
        let pose = CameraPose {
            eye: FAR_SPAWN,
            ..pose_of(&camera)
        };
        let viewmodel =
            viewmodel_frame_uniform(&bytemuck::Zeroable::zeroed(), &camera, &pose, 13.6);
        assert_eq!(viewmodel.viewmodel.yzw(), FAR_SPAWN);
    }

    #[test]
    fn without_a_followed_pose_the_viewmodel_looks_from_the_world_camera() {
        let camera = camera();
        let pose = viewmodel_pose(&camera, None);
        assert_eq!((pose.eye, pose.up), (camera.eye, camera.up));
        assert!(pose.forward.abs_diff_eq(camera.forward(), 1e-6));
        let followed = CameraPose {
            eye: Vec3::new(9.0, 8.0, 7.0),
            forward: Vec3::X,
            up: Vec3::Y,
        };
        assert_eq!(viewmodel_pose(&camera, Some(&followed)), followed);
    }

    /// A point of the rig's model, about where the raised Pip-Boy's screen is from the camera bone.
    const RIG_POINT: Vec3 = Vec3::new(0.5, 11.9, -7.3);

    /// How far an animating rig point moves per frame: a fifth of the spacing of f32 values at the
    /// far spawn, so each step is a small fraction of a pixel.
    const ANIMATION_STEP: f32 = 2e-4;

    const FRAMES: usize = 40;

    /// The first-person body for a player standing at `eye`, as `followed_view` places it with
    /// the camera bone held still: its transform and the viewmodel pass's view-projection.
    fn rig_placed_at(eye: Vec3) -> (Mat4, Mat4, FollowedView) {
        let view = BodyView {
            eye,
            yaw: 0.8,
            pitch: 0.3,
            eye_drop: 0.0,
        };
        let rest = Mat4::from_translation(Vec3::new(0.0, 12.0, 0.0));
        let animated =
            Mat4::from_rotation_translation(Quat::from_rotation_y(0.1), Vec3::new(0.2, 12.4, -0.3));
        let (transform, followed) = followed_view(&view, rest, animated, 0.0);
        let view_proj = view_projection(&camera(), &followed.pose, 13.6);
        (transform, view_proj, followed)
    }

    /// Where the viewmodel pass draws `point` of the rig with the player's eye at `eye`, in
    /// viewport pixels.
    fn drawn_pixel(eye: Vec3, point: Vec3) -> Vec2 {
        let (transform, view_proj, _) = rig_placed_at(eye);
        pixel(view_proj, transform.transform_point3(point))
    }

    fn animated_point(frame: usize) -> Vec3 {
        RIG_POINT + Vec3::X * (frame as f32 * ANIMATION_STEP)
    }

    #[test]
    fn a_rig_point_is_drawn_at_the_same_pixel_wherever_in_the_world_the_player_stands() {
        let near_origin = drawn_pixel(NEAR_ORIGIN, RIG_POINT);
        for eye in LARGE_COORDINATES {
            let far = drawn_pixel(eye, RIG_POINT);
            assert!(
                (far - near_origin).abs().max_element() < 1e-3,
                "{eye}: {far} vs {near_origin}"
            );
        }
    }

    #[test]
    fn an_animating_rig_point_moves_as_smoothly_at_large_coordinates_as_near_the_origin() {
        let trajectory = |eye: Vec3| -> Vec<Vec2> {
            (0..FRAMES)
                .map(|frame| drawn_pixel(eye, animated_point(frame)))
                .collect()
        };
        let near_origin = trajectory(NEAR_ORIGIN);
        let step_of = |pixels: &[Vec2], frame: usize| pixels[frame + 1] - pixels[frame];
        assert!(
            near_origin
                .windows(2)
                .all(|pair| (pair[1] - pair[0]).length() > 0.05),
            "the animation moves the point by a visible fraction of a pixel per frame"
        );
        for eye in LARGE_COORDINATES {
            let far = trajectory(eye);
            for frame in 0..FRAMES - 1 {
                let jitter = (step_of(&far, frame) - step_of(&near_origin, frame))
                    .abs()
                    .max_element();
                assert!(
                    jitter < 1e-3,
                    "{eye}, frame {frame}: the step differs by {jitter} px from the near-origin one"
                );
            }
        }
    }

    #[test]
    fn a_rig_point_does_not_move_on_screen_while_the_eye_it_hangs_from_creeps_along() {
        let eye_creeping = |step: usize| FAR_SPAWN + Vec3::splat(step as f32 * 0.000_977);
        let at_rest = drawn_pixel(FAR_SPAWN, RIG_POINT);
        for step in 1..=8 {
            let creeping = drawn_pixel(eye_creeping(step), RIG_POINT);
            assert!(
                (creeping - at_rest).abs().max_element() < 1e-3,
                "step {step}: {creeping} vs {at_rest}"
            );
        }
    }

    /// The position of rig point `point` the viewmodel's fragment shaders light and shadow: the
    /// vertex relative to the eye plus the eye, as `object.wgsl` rebuilds it.
    fn rebuilt_world_position(eye: Vec3, point: Vec3) -> Vec3 {
        let (transform, _, followed) = rig_placed_at(eye);
        let frame = viewmodel_frame_uniform(
            &bytemuck::Zeroable::zeroed(),
            &camera(),
            &followed.pose,
            13.6,
        );
        transform.transform_point3(point) + frame.viewmodel.yzw()
    }

    /// The same position as the absolute placement gave it before the rig was placed relative
    /// to the eye: the body at the eye in the world, in f32.
    fn absolutely_placed_world_position(eye: Vec3, point: Vec3) -> Vec3 {
        let (relative, _, _) = rig_placed_at(eye);
        let rest_camera = Vec3::new(0.0, 12.0, 0.0);
        let turned = Mat4::from_mat3(Mat3::from_mat4(relative));
        let absolute = Mat4::from_translation(eye) * turned * Mat4::from_translation(-rest_camera);
        absolute.transform_point3(point)
    }

    #[test]
    fn the_world_position_the_shaders_light_a_rig_point_by_is_the_one_the_absolute_placement_gave()
    {
        for eye in [NEAR_ORIGIN, FAR_SPAWN, ONE_E5_BETHESDA_UNITS] {
            let rebuilt = rebuilt_world_position(eye, RIG_POINT);
            let absolute = absolutely_placed_world_position(eye, RIG_POINT);
            let spacing = f32::EPSILON * absolute.abs().max_element();
            assert!(
                (rebuilt - absolute).abs().max_element() <= 4.0 * spacing,
                "{eye}: {rebuilt} vs {absolute}"
            );
        }
    }
}
