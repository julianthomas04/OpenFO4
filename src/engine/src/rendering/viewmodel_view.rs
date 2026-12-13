//! The viewmodel pass's view: the world camera's eye and orientation through the first-person
//! meshes' own field of view.

use glam::Vec4;

use super::camera::Camera;
use super::lighting::frame_uniform::FrameUniform;

/// The frame uniform of the viewmodel pass: `world`'s, projected with a vertical field of view of
/// `viewmodel_vertical_fov_degrees` through `camera`, the world camera.
pub(super) fn viewmodel_frame_uniform(
    world: &FrameUniform,
    camera: &Camera,
    viewmodel_vertical_fov_degrees: f32,
) -> FrameUniform {
    let view_proj = camera.view_projection_with_fovy(viewmodel_vertical_fov_degrees);
    let half_angle_tangent = |fovy_degrees: f32| (fovy_degrees.to_radians() / 2.0).tan();
    let pixel_scale =
        half_angle_tangent(viewmodel_vertical_fov_degrees) / half_angle_tangent(camera.fovy);
    FrameUniform {
        view_proj,
        inv_view_proj: view_proj.inverse(),
        viewmodel: Vec4::new(1.0 - pixel_scale, 0.0, 0.0, 0.0),
        ..*world
    }
}

#[cfg(test)]
mod tests {
    use glam::{Mat4, Vec2, Vec3};

    use super::*;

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
        for viewmodel_fovy in [13.6, 43.0, 50.5] {
            let viewmodel = viewmodel_frame_uniform(&world, &camera, viewmodel_fovy);
            let found = cluster_pixel(&viewmodel, pixel(viewmodel.view_proj, point));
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
        let viewmodel = viewmodel_frame_uniform(&world, &camera, 13.6);
        assert_eq!(viewmodel.camera_pos, world.camera_pos);
        assert_eq!(viewmodel.to_sun, world.to_sun);
        assert!(
            (viewmodel.view_proj * viewmodel.inv_view_proj).abs_diff_eq(Mat4::IDENTITY, 1e-4),
            "the inverse belongs to the viewmodel's projection"
        );
    }
}
