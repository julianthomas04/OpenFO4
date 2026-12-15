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
    use glam::{Quat, Vec2, Vec3};

    use super::*;
    use crate::rendering::first_person::body::{BodyView, followed_view};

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
            eye: Vec3::new(-82_352.0, 8_760.0, 87_600.0),
            ..pose_of(&camera)
        };
        let viewmodel =
            viewmodel_frame_uniform(&bytemuck::Zeroable::zeroed(), &camera, &pose, 13.6);
        assert_eq!(viewmodel.viewmodel.y, pose.eye.x);
        assert_eq!(viewmodel.viewmodel.z, pose.eye.y);
        assert_eq!(viewmodel.viewmodel.w, pose.eye.z);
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

    /// Where the viewmodel pass draws the model point `point` of the first-person rig, in
    /// viewport pixels, with the player's eye at `eye`.
    fn drawn_pixel(eye: Vec3, point: Vec3) -> Vec2 {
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
        pixel(view_proj, transform.transform_point3(point))
    }

    #[test]
    fn a_rig_point_is_drawn_at_the_same_pixel_wherever_in_the_world_the_player_stands() {
        let point = Vec3::new(-3.0, 9.0, -14.0);
        let near_origin = drawn_pixel(Vec3::new(20.0, 3.0, -8.0), point);
        for eye in [
            Vec3::new(-82_352.0, 8_760.0, 87_600.0),
            Vec3::new(131_071.9, 8_192.1, -99_999.7),
        ] {
            let far = drawn_pixel(eye, point);
            assert!(
                (far - near_origin).abs().max_element() < 1e-3,
                "{eye}: {far} vs {near_origin}"
            );
        }
    }
}
