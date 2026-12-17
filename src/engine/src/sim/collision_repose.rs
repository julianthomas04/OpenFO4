//! Collision shapes carried with the model node that owns them when a node's subtree is posed
//! elsewhere (`assets::types::model_repose`).

use std::collections::HashMap;
use std::hash::BuildHasher;

use glam::{Mat4, Quat};

use super::collision::{ColShape, PartShape};

/// `shapes` with every shape whose owning node has a delta in `deltas` moved by it; all other
/// shapes are cloned untouched. The deltas are rigid.
pub fn repose_shapes<S: BuildHasher>(
    shapes: &[PartShape],
    deltas: &HashMap<String, Mat4, S>,
) -> Vec<PartShape> {
    shapes
        .iter()
        .map(|part| {
            let delta = part.node.as_ref().and_then(|node| deltas.get(node));
            PartShape {
                shape: delta.map_or_else(|| part.shape.clone(), |delta| moved(&part.shape, *delta)),
                ..part.clone()
            }
        })
        .collect()
}

fn moved(shape: &ColShape, delta: Mat4) -> ColShape {
    let (_, turn, _) = delta.to_scale_rotation_translation();
    let carry_center = |center: glam::Vec3| delta.transform_point3(center);
    let carry_rotation = |rotation: Quat| turn * rotation;
    match shape {
        ColShape::Box {
            center,
            rotation,
            half_extents,
        } => ColShape::Box {
            center: carry_center(*center),
            rotation: carry_rotation(*rotation),
            half_extents: *half_extents,
        },
        ColShape::Sphere { center, radius } => ColShape::Sphere {
            center: carry_center(*center),
            radius: *radius,
        },
        ColShape::Capsule {
            center,
            rotation,
            radius,
            height,
        } => ColShape::Capsule {
            center: carry_center(*center),
            rotation: carry_rotation(*rotation),
            radius: *radius,
            height: *height,
        },
        ColShape::Convex {
            center,
            rotation,
            vertices,
            radius,
        } => ColShape::Convex {
            center: carry_center(*center),
            rotation: carry_rotation(*rotation),
            vertices: vertices.clone(),
            radius: *radius,
        },
        ColShape::Trimesh { vertices, indices } => ColShape::Trimesh {
            vertices: vertices
                .iter()
                .map(|vertex| delta.transform_point3(*vertex))
                .collect(),
            indices: indices.clone(),
        },
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use super::*;

    fn sphere_at(center: Vec3, node: Option<&str>) -> PartShape {
        PartShape {
            shape: ColShape::Sphere {
                center,
                radius: 1.0,
            },
            node: node.map(str::to_owned),
            joint: None,
            material: 7,
        }
    }

    fn center(part: &PartShape) -> Vec3 {
        match part.shape {
            ColShape::Sphere { center, .. } => center,
            _ => unreachable!("the test shapes are spheres"),
        }
    }

    #[test]
    fn only_shapes_of_a_named_node_move_and_the_rest_stay_bit_for_bit() {
        let shapes = [
            sphere_at(Vec3::new(0.1, 0.2, 0.3), Some("Body")),
            sphere_at(Vec3::new(0.0, 0.0, -4.9), Some("FrontSight")),
            sphere_at(Vec3::new(0.4, 0.5, 0.6), None),
        ];
        let deltas = HashMap::from([(
            "FrontSight".to_owned(),
            Mat4::from_translation(Vec3::new(0.0, 0.0, 2.0)),
        )]);

        let reposed = repose_shapes(&shapes, &deltas);

        assert_eq!(center(&reposed[0]), center(&shapes[0]));
        assert_eq!(center(&reposed[1]), Vec3::new(0.0, 0.0, -2.9));
        assert_eq!(center(&reposed[2]), center(&shapes[2]));
        assert_eq!(reposed[1].material, 7);
        assert_eq!(reposed[1].node.as_deref(), Some("FrontSight"));
    }

    #[test]
    fn a_convex_shape_keeps_its_vertices_and_turns_its_pose() {
        let hull = PartShape {
            shape: ColShape::Convex {
                center: Vec3::X,
                rotation: Quat::IDENTITY,
                vertices: vec![Vec3::ZERO, Vec3::Y],
                radius: 0.5,
            },
            node: Some("N".to_owned()),
            joint: None,
            material: 0,
        };
        let turn = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let deltas = HashMap::from([("N".to_owned(), Mat4::from_quat(turn))]);

        let reposed = repose_shapes(&[hull], &deltas);

        let ColShape::Convex {
            center,
            rotation,
            vertices,
            radius,
        } = &reposed[0].shape
        else {
            unreachable!("a convex shape stays convex")
        };
        assert!(center.distance(Vec3::Y) < 1e-6);
        assert!(rotation.dot(turn).abs() > 1.0 - 1e-6);
        assert_eq!(vertices, &[Vec3::ZERO, Vec3::Y]);
        assert_eq!(*radius, 0.5);
    }
}
