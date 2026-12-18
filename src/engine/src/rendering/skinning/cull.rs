//! Which characters a camera sees: each layer through its own view, in the frame its characters'
//! transforms are in (the viewmodel's is relative to the view's eye).

use glam::{Mat4, Vec4};

use super::character::RenderLayer;
use crate::rendering::frustum::{self, Aabb};

/// The view-projections characters are culled by.
#[derive(Clone, Copy)]
pub struct CullViews<'a> {
    pub world: &'a Mat4,
    pub viewmodel: &'a Mat4,
}

pub(super) struct CullPlanes {
    world: [Vec4; 6],
    viewmodel: [Vec4; 6],
}

impl CullPlanes {
    pub(super) fn new(views: CullViews<'_>) -> Self {
        Self {
            world: frustum::clip_planes(views.world),
            viewmodel: frustum::clip_planes(views.viewmodel),
        }
    }

    /// Whether a character of `layer` with these bounds, in the frame of its layer, may be seen.
    pub(super) fn sees(&self, layer: RenderLayer, bounds: &Aabb) -> bool {
        let planes = match layer {
            RenderLayer::World => &self.world,
            RenderLayer::Viewmodel => &self.viewmodel,
        };
        !bounds.is_outside(planes)
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use super::*;
    use crate::rendering::first_person::test_eyes::{FAR_SPAWN, NEAR_ORIGIN};

    fn looking_down_minus_z(eye: Vec3, vertical_fov_degrees: f32) -> Mat4 {
        Mat4::perspective_infinite_reverse_rh(vertical_fov_degrees.to_radians(), 16.0 / 9.0, 0.5)
            * Mat4::look_to_rh(eye, Vec3::NEG_Z, Vec3::Y)
    }

    fn around(centre: Vec3) -> Aabb {
        Aabb {
            min: centre - Vec3::splat(0.5),
            max: centre + Vec3::splat(0.5),
        }
    }

    fn planes_at(eye: Vec3) -> CullPlanes {
        CullPlanes::new(CullViews {
            world: &looking_down_minus_z(eye, 60.0),
            viewmodel: &looking_down_minus_z(Vec3::ZERO, 13.6),
        })
    }

    #[test]
    fn a_viewmodel_ahead_of_its_eye_is_seen_wherever_the_eye_is_in_the_world() {
        let in_front_of_the_eye = around(Vec3::new(0.0, 0.0, -2.0));
        for eye in [NEAR_ORIGIN, FAR_SPAWN] {
            assert!(
                planes_at(eye).sees(RenderLayer::Viewmodel, &in_front_of_the_eye),
                "{eye}"
            );
        }
    }

    #[test]
    fn a_viewmodel_beside_its_narrow_view_is_culled() {
        let planes = planes_at(FAR_SPAWN);
        assert!(!planes.sees(RenderLayer::Viewmodel, &around(Vec3::new(2.0, 0.0, -2.0))));
        assert!(!planes.sees(RenderLayer::Viewmodel, &around(Vec3::new(0.0, 0.0, 2.0))));
    }

    #[test]
    fn a_world_character_is_culled_by_the_world_view_in_world_coordinates() {
        let planes = planes_at(FAR_SPAWN);
        assert!(planes.sees(
            RenderLayer::World,
            &around(FAR_SPAWN + Vec3::new(0.0, 0.0, -5.0))
        ));
        assert!(!planes.sees(
            RenderLayer::World,
            &around(FAR_SPAWN + Vec3::new(0.0, 0.0, 5.0))
        ));
    }

    #[test]
    fn the_layers_are_culled_by_their_own_view() {
        let planes = planes_at(FAR_SPAWN);
        let relative_to_the_eye = around(Vec3::new(0.0, 0.0, -2.0));
        assert!(planes.sees(RenderLayer::Viewmodel, &relative_to_the_eye));
        assert!(
            !planes.sees(RenderLayer::World, &relative_to_the_eye),
            "relative bounds are nowhere near the world view's frustum"
        );
    }
}
