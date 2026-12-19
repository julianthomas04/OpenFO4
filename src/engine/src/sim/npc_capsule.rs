//! The walking capsule of an NPC, read from the `skeleton.col.json` that the installer writes
//! next to each skeleton (`meshes/Actors/<Name>/CharacterAssets/skeleton.col.json`).
//!
//! A capsule in the file has a centre, a rotation that takes its axis (local Y) onto the Havok
//! segment, a radius and a `height` that is the whole length, rounded ends included (the
//! installer writes the segment length plus two radii). Quadrupeds carry capsules lying along (or
//! near) the actor's z axis, so the reader keeps the placement and gives the oriented shape.
//!
//! The capsule that walks is the one of the first of [`WALKING_NODES`] a skeleton has. A skeleton
//! without a usable one has no capsule body: nothing here makes up a shape for it.

use std::path::Path;

use glam::{Quat, Vec3};

use super::character_motion::CharacterShape;
use super::collision::RawShape;

/// The `node` of a skeleton capsule that can be the walking one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalkingNode {
    CharacterController,
    CharacterBumper,
}

impl WalkingNode {
    fn name(self) -> &'static str {
        match self {
            Self::CharacterController => "CharacterController",
            Self::CharacterBumper => "CharacterBumper",
        }
    }
}

/// The nodes whose capsule walks, in the order they are tried: the `CharacterController`, else the
/// `CharacterBumper`. Inferred from the node names in the game's files; the data has no role
/// field.
///
/// A node is matched by its exact name, so `CharacterController01` of the feral ghoul is no
/// candidate next to its `CharacterController`. The first node with any shape is the one: if it
/// has no capsule (the eyebot's controller is a sphere) or a broken one, that is an error, and the
/// next node is not tried. When a name repeats (the vertibird) the first capsule in the file wins.
pub const WALKING_NODES: [WalkingNode; 2] = [
    WalkingNode::CharacterController,
    WalkingNode::CharacterBumper,
];

#[derive(Debug, thiserror::Error)]
pub enum CapsuleError {
    #[error("cannot read the file: {0}")]
    Unreadable(#[from] std::io::Error),
    #[error("not a collision sidecar: {0}")]
    Malformed(#[from] serde_json::Error),
    #[error("no shape on a CharacterController or CharacterBumper node")]
    NoWalkingNode,
    #[error("the node {0} has shapes but no capsule")]
    NotACapsule(&'static str),
    #[error("the capsule on the node {0} has no radius or no height")]
    Incomplete(&'static str),
    #[error(
        "the capsule on the node {node} has radius {radius} and height {height}, which no walking capsule has"
    )]
    Degenerate {
        node: &'static str,
        radius: f32,
        height: f32,
    },
    #[error("the capsule on the node {0} has a centre or rotation that is not a usable placement")]
    Misplaced(&'static str),
}

/// The walking capsule of a skeleton and the node it came from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WalkingCapsule {
    pub shape: CharacterShape,
    pub node: WalkingNode,
}

#[derive(serde::Deserialize)]
struct Sidecar {
    shapes: Vec<RawShape>,
}

/// The walking capsule in the bytes of a skeleton sidecar.
pub fn read_walking_capsule(sidecar: &[u8]) -> Result<WalkingCapsule, CapsuleError> {
    let shapes = serde_json::from_slice::<Sidecar>(sidecar)?.shapes;
    let on_node = |node: WalkingNode| {
        shapes
            .iter()
            .filter(move |shape| shape.node.as_deref() == Some(node.name()))
    };
    let node = WALKING_NODES
        .into_iter()
        .find(|&node| on_node(node).next().is_some())
        .ok_or(CapsuleError::NoWalkingNode)?;
    let capsule = on_node(node)
        .find(|shape| shape.kind == "capsule")
        .ok_or(CapsuleError::NotACapsule(node.name()))?;
    Ok(WalkingCapsule {
        shape: shape_of(node.name(), capsule)?,
        node,
    })
}

/// The segment of a capsule entry: its centre moved by half the straight length along the axis
/// either way, the same as the installer's own `_capsule_segment`.
fn shape_of(node: &'static str, capsule: &RawShape) -> Result<CharacterShape, CapsuleError> {
    let (Some(radius), Some(height)) = (capsule.radius, capsule.height) else {
        return Err(CapsuleError::Incomplete(node));
    };
    if !(radius > 0.0 && height > 2.0 * radius && height.is_finite()) {
        return Err(CapsuleError::Degenerate {
            node,
            radius,
            height,
        });
    }
    let center = capsule.center.map_or(Vec3::ZERO, Vec3::from);
    let rotation = capsule
        .rotation
        .map_or(Quat::IDENTITY, |q| Quat::from_xyzw(q[0], q[1], q[2], q[3]));
    let has_direction = rotation.is_finite() && rotation.length_squared() > 0.0;
    if !(has_direction && center.is_finite()) {
        return Err(CapsuleError::Misplaced(node));
    }
    let rotation = rotation.normalize();
    let half_segment = rotation * Vec3::Y * (height / 2.0 - radius);
    Ok(CharacterShape::oriented(
        center - half_segment,
        center + half_segment,
        radius,
    ))
}

/// The walking capsule of the skeleton whose sidecar is at `path`, or why it has none. Says once
/// per skeleton which of the two it is.
pub fn walking_capsule(path: &Path) -> Result<WalkingCapsule, CapsuleError> {
    let read = std::fs::read(path)
        .map_err(CapsuleError::from)
        .and_then(|bytes| read_walking_capsule(&bytes));
    let key = format!("npc-capsule:{}", path.display());
    match &read {
        Ok(capsule) => crate::utils::info_once(&key, || {
            format!(
                "npc capsule: {} walks with the {} capsule {:?} (node chosen by an inferred rule)",
                path.display(),
                capsule.node.name(),
                capsule.shape,
            )
        }),
        Err(error) => crate::utils::warn_once(&key, || {
            format!(
                "npc capsule: {} gives no walking capsule ({error}); no capsule body is built for it",
                path.display()
            )
        }),
    }
    read
}

#[cfg(test)]
mod tests {
    use super::*;

    const UPRIGHT: &str = "[1, 0, 0, 0]";
    const ALONG_Z: &str = "[-0.70710678, 0, 0, 0.70710678]";
    const ALONG_MINUS_Z: &str = "[0.70710678, 0, 0, 0.70710678]";

    fn capsule(node: &str, center: &str, rotation: &str, radius: f32, height: f32) -> String {
        format!(
            r#"{{"type": "capsule", "node": "{node}", "layer": 30, "center": {center}, "rotation": {rotation}, "radius": {radius}, "height": {height}}}"#
        )
    }

    fn sidecar(shapes: &[String]) -> String {
        format!(r#"{{"shapes": [{}]}}"#, shapes.join(","))
    }

    fn read(shapes: &[String]) -> Result<WalkingCapsule, CapsuleError> {
        read_walking_capsule(sidecar(shapes).as_bytes())
    }

    fn assert_segment(shape: CharacterShape, ends: [Vec3; 2]) {
        let [a, b] = shape.segment();
        let in_order = a.distance(ends[0]) + b.distance(ends[1]);
        let swapped = a.distance(ends[1]) + b.distance(ends[0]);
        assert!(
            in_order.min(swapped) < 2.0e-3,
            "{:?} != {ends:?}",
            shape.segment()
        );
    }

    #[test]
    fn an_upright_capsule_keeps_its_offset_centre() {
        let human = capsule("CharacterBumper", "[0, 6.17, -2.5]", UPRIGHT, 1.33, 12.35);
        let walking = read(&[human]).unwrap();
        assert_eq!(walking.node, WalkingNode::CharacterBumper);
        let half = 12.35 / 2.0 - 1.33;
        assert_segment(
            walking.shape,
            [
                Vec3::new(0.0, 6.17 - half, -2.5),
                Vec3::new(0.0, 6.17 + half, -2.5),
            ],
        );
    }

    #[test]
    fn a_capsule_turned_onto_the_z_axis_keeps_its_offset_centre_and_lies_along_z() {
        let deathclaw = capsule("CharacterBumper", "[0, 10.8, 1.0]", ALONG_Z, 8.73, 20.61);
        let half = 20.61 / 2.0 - 8.73;
        let walking = read(&[deathclaw]).unwrap();
        assert_segment(
            walking.shape,
            [
                Vec3::new(0.0, 10.8, 1.0 - half),
                Vec3::new(0.0, 10.8, 1.0 + half),
            ],
        );

        let molerat = capsule(
            "CharacterController",
            "[0, 4, 0]",
            ALONG_MINUS_Z,
            1.87,
            9.16,
        );
        let half = 9.16 / 2.0 - 1.87;
        assert_segment(
            read(&[molerat]).unwrap().shape,
            [Vec3::new(0.0, 4.0, -half), Vec3::new(0.0, 4.0, half)],
        );
    }

    #[test]
    fn a_capsule_without_a_placement_is_upright_at_the_origin() {
        let bare =
            r#"{"type": "capsule", "node": "CharacterBumper", "radius": 1.5, "height": 12.0}"#;
        let walking = read(&[bare.to_owned()]).unwrap();
        assert_segment(
            walking.shape,
            [Vec3::new(0.0, -4.5, 0.0), Vec3::new(0.0, 4.5, 0.0)],
        );
    }

    #[test]
    fn the_antiparallel_rotation_gives_the_same_vertical_capsule() {
        let flipped = read(&[capsule("CharacterBumper", "[0, 5, 0]", UPRIGHT, 2.0, 10.0)]).unwrap();
        let identity = read(&[capsule(
            "CharacterBumper",
            "[0, 5, 0]",
            "[0, 0, 0, 1]",
            2.0,
            10.0,
        )])
        .unwrap();
        assert_segment(flipped.shape, identity.shape.segment());
    }

    #[test]
    fn the_controller_walks_before_the_bumper_whatever_their_order_in_the_file() {
        let bumper = capsule("CharacterBumper", "[0, 6, 0]", UPRIGHT, 1.5, 12.0);
        let controller = capsule("CharacterController", "[0, 5, 0]", UPRIGHT, 2.0, 10.0);
        for shapes in [
            [bumper.clone(), controller.clone()],
            [controller.clone(), bumper.clone()],
        ] {
            let walking = read(&shapes).unwrap();
            assert_eq!(walking.node, WalkingNode::CharacterController);
            assert_eq!(walking.shape.radius(), 2.0);
        }
        let walking = read(&[bumper]).unwrap();
        assert_eq!(walking.node, WalkingNode::CharacterBumper);
        assert_eq!(walking.shape.radius(), 1.5);
    }

    #[test]
    fn a_suffixed_twin_of_the_controller_is_no_candidate() {
        let twin = capsule("CharacterController01", "[0, 2, 0]", UPRIGHT, 1.8, 3.81);
        let controller = capsule("CharacterController", "[0, 6, 0]", UPRIGHT, 2.2, 11.67);
        let walking = read(&[twin.clone(), controller]).unwrap();
        assert_eq!(walking.shape.radius(), 2.2);
        assert!(matches!(read(&[twin]), Err(CapsuleError::NoWalkingNode)));
    }

    #[test]
    fn a_capsule_tilted_off_the_z_axis_keeps_the_side_its_higher_end_is_on() {
        let eyebot = capsule(
            "CharacterBumper",
            "[0.0, -0.342, -1.062]",
            "[0.6285883, 0.0, 0.0, 0.7777382]",
            3.004,
            7.077,
        );
        let half = 7.077 / 2.0 - 3.004;
        let tilt = std::f32::consts::FRAC_PI_2 - 2.0 * 0.628_588_3_f32.atan2(0.777_738_2);
        let reach = Vec3::new(0.0, tilt.sin(), tilt.cos()) * half;
        let centre = Vec3::new(0.0, -0.342, -1.062);
        assert_segment(
            read(&[eyebot]).unwrap().shape,
            [centre - reach, centre + reach],
        );
    }

    #[test]
    fn a_rotation_that_is_not_of_unit_length_gives_the_same_capsule_as_its_unit_one() {
        let unit = capsule("CharacterBumper", "[0, 10.8, 1.0]", ALONG_Z, 8.73, 20.61);
        let doubled = capsule(
            "CharacterBumper",
            "[0, 10.8, 1.0]",
            "[-1.41421356, 0, 0, 1.41421356]",
            8.73,
            20.61,
        );
        assert_segment(
            read(&[doubled]).unwrap().shape,
            read(&[unit]).unwrap().shape.segment(),
        );
    }

    #[test]
    fn a_convex_hull_on_the_controller_node_does_not_hide_its_capsule() {
        let hull = r#"{"type": "convex", "node": "CharacterController", "layer": 30, "vertices": [[0,0,0],[1,0,0],[0,1,0],[0,0,1]], "convex_radius": 0.07}"#;
        let controller = capsule("CharacterController", "[0, 8, 1.6]", UPRIGHT, 5.1, 15.7);
        for shapes in [
            [hull.to_owned(), controller.clone()],
            [controller, hull.to_owned()],
        ] {
            let walking = read(&shapes).unwrap();
            assert_eq!(walking.node, WalkingNode::CharacterController);
            assert_eq!(walking.shape.radius(), 5.1);
        }
    }

    #[test]
    fn a_name_that_repeats_gives_its_first_capsule() {
        let first = capsule("CharacterController", "[0, 30, 0]", UPRIGHT, 15.0, 90.0);
        let second = capsule("CharacterController", "[0, 40, 0]", UPRIGHT, 16.0, 80.0);
        assert_eq!(read(&[first, second]).unwrap().shape.radius(), 15.0);
    }

    #[test]
    fn a_skeleton_with_neither_node_has_no_walking_capsule() {
        let dogmeat = [
            capsule("Dogmeat_CC_Body", "[0, 4, 0]", UPRIGHT, 1.55, 9.38),
            capsule("Capsule001", "[0, 4, 0]", UPRIGHT, 3.0, 8.0),
        ];
        assert!(matches!(read(&dogmeat), Err(CapsuleError::NoWalkingNode)));
        assert!(matches!(read(&[]), Err(CapsuleError::NoWalkingNode)));
    }

    #[test]
    fn a_walking_node_without_a_capsule_is_an_error_and_the_bumper_is_not_tried() {
        let sphere = r#"{"type": "sphere", "node": "CharacterController", "radius": 2.0}"#;
        let bumper = capsule("CharacterBumper", "[0, 6, 0]", UPRIGHT, 1.5, 12.0);
        assert!(matches!(
            read(&[sphere.to_owned(), bumper]),
            Err(CapsuleError::NotACapsule("CharacterController"))
        ));
        let only_a_box = br#"{"shapes": [{"type": "box", "node": "CharacterBumper", "half_extents": [1, 1, 1]}]}"#;
        assert!(matches!(
            read_walking_capsule(only_a_box),
            Err(CapsuleError::NotACapsule("CharacterBumper"))
        ));
    }

    #[test]
    fn a_controller_with_a_hull_beside_its_capsule_walks_on_the_capsule() {
        let hull = r#"{"type": "convex", "node": "CharacterController", "vertices": []}"#;
        let controller = capsule("CharacterController", "[0, 5, 0]", UPRIGHT, 2.0, 10.0);
        let walking = read(&[hull.to_owned(), controller]).unwrap();
        assert_eq!(walking.shape.radius(), 2.0);
    }

    #[test]
    fn a_broken_controller_capsule_is_reported_and_not_replaced_by_the_bumper() {
        let squashed = capsule("CharacterController", "[0, 3, 0]", UPRIGHT, 3.0, 5.0);
        let bumper = capsule("CharacterBumper", "[0, 6, 0]", UPRIGHT, 1.5, 12.0);
        assert!(matches!(
            read(&[squashed, bumper]),
            Err(CapsuleError::Degenerate {
                node: "CharacterController",
                ..
            })
        ));
    }

    #[test]
    fn a_capsule_that_is_not_a_proper_capsule_is_refused() {
        let flat = capsule("CharacterBumper", "[0, 1, 0]", UPRIGHT, 0.0, 5.0);
        assert!(matches!(
            read(&[flat]),
            Err(CapsuleError::Degenerate { .. })
        ));
        for missing in [
            r#"{"type": "capsule", "node": "CharacterBumper", "height": 12.0}"#,
            r#"{"type": "capsule", "node": "CharacterBumper", "radius": 1.5}"#,
        ] {
            assert!(matches!(
                read(&[missing.to_owned()]),
                Err(CapsuleError::Incomplete("CharacterBumper"))
            ));
        }
    }

    #[test]
    fn a_rotation_that_is_no_rotation_is_refused() {
        let no_turn = capsule("CharacterBumper", "[0, 6, 0]", "[0, 0, 0, 0]", 1.5, 12.0);
        assert!(matches!(
            read(&[no_turn]),
            Err(CapsuleError::Misplaced("CharacterBumper"))
        ));
    }

    #[test]
    fn a_file_that_is_not_a_sidecar_is_malformed() {
        assert!(matches!(
            read_walking_capsule(b"not json"),
            Err(CapsuleError::Malformed(_))
        ));
    }

    #[test]
    fn a_skeleton_without_a_usable_sidecar_has_no_walking_capsule() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.col.json");
        assert!(matches!(
            walking_capsule(&missing),
            Err(CapsuleError::Unreadable(_))
        ));

        let present = dir.path().join("skeleton.col.json");
        std::fs::write(
            &present,
            sidecar(&[capsule("CharacterBumper", "[0, 6, 0]", UPRIGHT, 1.5, 12.0)]),
        )
        .unwrap();
        let walking = walking_capsule(&present).unwrap();
        assert_eq!(walking.node, WalkingNode::CharacterBumper);
        assert_eq!(walking.shape.radius(), 1.5);
    }

    /// Every skeleton sidecar of a converted install, read the way the engine reads it.
    mod census {
        use std::path::PathBuf;

        use super::*;
        use crate::assets::{AssetRootEnv, resolve_asset_root};

        fn skeleton_sidecars() -> Vec<(String, PathBuf)> {
            let asset_root = resolve_asset_root(
                &AssetRootEnv::from_process(),
                Path::new(env!("CARGO_MANIFEST_DIR")),
            )
            .expect("set OPENFO4_INSTALL_DIR to a converted installation");
            let actors = asset_root.join("meshes").join("Actors");
            let mut found: Vec<_> = std::fs::read_dir(&actors)
                .unwrap_or_else(|error| panic!("{} cannot be read: {error}", actors.display()))
                .map(|entry| entry.unwrap().path())
                .map(|dir| {
                    let sidecar = dir.join("CharacterAssets").join("skeleton.col.json");
                    (
                        dir.file_name().unwrap().to_string_lossy().into_owned(),
                        sidecar,
                    )
                })
                .filter(|(_, sidecar)| sidecar.is_file())
                .collect();
            found.sort();
            found
        }

        fn walking(skeleton: &str) -> Result<WalkingCapsule, CapsuleError> {
            let sidecars = skeleton_sidecars();
            let (_, path) = sidecars
                .iter()
                .find(|(name, _)| name == skeleton)
                .unwrap_or_else(|| panic!("the install has no {skeleton} sidecar"));
            read_walking_capsule(&std::fs::read(path).unwrap())
        }

        fn axis(shape: CharacterShape) -> Vec3 {
            let [a, b] = shape.segment();
            (b - a).normalize_or_zero()
        }

        #[test]
        #[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR or OPENFO4_DB)"]
        fn no_walking_capsule_of_the_install_lies_across_the_actor() {
            let mut read = 0;
            for (skeleton, path) in skeleton_sidecars() {
                let Ok(walking) = read_walking_capsule(&std::fs::read(&path).unwrap()) else {
                    continue;
                };
                read += 1;
                let axis = axis(walking.shape);
                assert!(
                    axis.x.abs() < 0.01,
                    "{skeleton}: the capsule lies along {axis}"
                );
                let [a, b] = walking.shape.segment();
                assert!(
                    a.is_finite() && b.is_finite() && walking.shape.radius() > 0.0,
                    "{skeleton}: {:?}",
                    walking.shape
                );
            }
            assert!(read > 10, "only {read} skeletons gave a walking capsule");
        }

        #[test]
        #[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR or OPENFO4_DB)"]
        fn the_named_skeletons_take_the_node_and_the_posture_the_rule_gives() {
            let human = walking("Character").unwrap();
            assert_eq!(human.node, WalkingNode::CharacterBumper);
            assert!(axis(human.shape).y.abs() > 0.999);

            let deathclaw = walking("Deathclaw").unwrap();
            assert_eq!(deathclaw.node, WalkingNode::CharacterController);
            assert!(axis(deathclaw.shape).y.abs() > 0.999);

            let molerat = walking("Molerat").unwrap();
            assert_eq!(molerat.node, WalkingNode::CharacterController);
            assert!(axis(molerat.shape).z.abs() > 0.999);

            let cat = walking("Cat").unwrap();
            assert_eq!(cat.node, WalkingNode::CharacterBumper);
            assert!(axis(cat.shape).z.abs() > 0.999);

            let ghoul = walking("FeralGhoul").unwrap();
            assert_eq!(ghoul.node, WalkingNode::CharacterController);
        }

        #[test]
        #[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR or OPENFO4_DB)"]
        fn a_skeleton_whose_walking_node_is_no_capsule_has_no_walking_capsule() {
            assert!(matches!(
                walking("Eyebot"),
                Err(CapsuleError::NotACapsule("CharacterController"))
            ));
        }

        #[test]
        #[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR or OPENFO4_DB)"]
        fn the_skeletons_without_a_character_node_have_no_walking_capsule() {
            for skeleton in ["Dogmeat", "FEVHound", "RadStag"] {
                assert!(
                    matches!(walking(skeleton), Err(CapsuleError::NoWalkingNode)),
                    "{skeleton} gave a capsule"
                );
            }
        }
    }
}
