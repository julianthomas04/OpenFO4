//! The walking capsule of an NPC, read from the `skeleton.col.json` that the installer writes
//! next to each skeleton (`meshes/Actors/<Name>/CharacterAssets/skeleton.col.json`).
//!
//! What the file says is not yet settled, so the two open questions are named in
//! [`CapsulePolicy`] and not buried in the reader: which of its capsules is the one that walks,
//! and what its `height` measures. Until the ledger decides them the policy is
//! [`CapsulePolicy::UNDECIDED`], and a skeleton without a usable capsule walks with the shape of
//! the player ([`PLAYER_SHAPE_FALLBACK`]), logged once per skeleton.

use std::path::Path;

use super::character_motion::CharacterShape;
use super::collision::RawShape;
use super::player::PLAYER_SHAPE;

/// The `node` of a skeleton capsule that can be the walking one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalkingNode {
    /// The character controller proper. Molerat and Deathclaw have one; Human has none.
    CharacterController,
    /// The bumper. Every skeleton checked has one.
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

/// What the `height` of a capsule in the file measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeightMeaning {
    /// Soles to crown, rounded ends included, as the player's capsule and every other capsule in
    /// the collision sidecars (the Godot `CapsuleShape3D` convention).
    Total,
    /// Only the straight part between the two rounded ends (the Havok capsule's two points).
    CylinderLength,
}

/// The two decisions about the skeleton capsules that the data does not settle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapsulePolicy {
    pub node: WalkingNode,
    pub height: HeightMeaning,
}

impl CapsulePolicy {
    /// Undecided, see ledger. The bumper is the only capsule all three skeletons checked share;
    /// the total height keeps the convention of the other sidecars.
    pub const UNDECIDED: Self = Self {
        node: WalkingNode::CharacterBumper,
        height: HeightMeaning::Total,
    };
}

/// The shape a skeleton without a usable capsule walks with: the player's. Not a decision that
/// this is right for any actor, only what keeps a body standing until the data is read.
pub const PLAYER_SHAPE_FALLBACK: CharacterShape = PLAYER_SHAPE;

#[derive(Debug, thiserror::Error)]
pub enum CapsuleError {
    #[error("cannot read the file: {0}")]
    Unreadable(#[from] std::io::Error),
    #[error("not a collision sidecar: {0}")]
    Malformed(#[from] serde_json::Error),
    #[error("no capsule on the node {0}")]
    NoCapsule(&'static str),
    #[error(
        "the capsule on the node {node} has radius {radius} and height {height}, which no walking capsule has"
    )]
    Degenerate {
        node: &'static str,
        radius: f32,
        height: f32,
    },
}

/// Where the shape of a body came from.
#[derive(Debug)]
pub enum ShapeSource {
    /// The capsule of this node in the skeleton's sidecar.
    Skeleton(WalkingNode),
    /// The fallback, because the sidecar gave none.
    PlayerFallback(CapsuleError),
}

#[derive(serde::Deserialize)]
struct Sidecar {
    shapes: Vec<RawShape>,
}

/// The walking capsule in the bytes of a skeleton sidecar. A node with several capsules gives
/// its first.
pub fn read_walking_capsule(
    sidecar: &[u8],
    policy: CapsulePolicy,
) -> Result<CharacterShape, CapsuleError> {
    let node = policy.node.name();
    let capsule = serde_json::from_slice::<Sidecar>(sidecar)?
        .shapes
        .into_iter()
        .find(|shape| shape.kind == "capsule" && shape.node.as_deref() == Some(node))
        .ok_or(CapsuleError::NoCapsule(node))?;
    let (Some(radius), Some(height)) = (capsule.radius, capsule.height) else {
        return Err(CapsuleError::NoCapsule(node));
    };
    let total = match policy.height {
        HeightMeaning::Total => height,
        HeightMeaning::CylinderLength => height + 2.0 * radius,
    };
    if !(radius > 0.0 && total > 2.0 * radius && total.is_finite()) {
        return Err(CapsuleError::Degenerate {
            node,
            radius,
            height,
        });
    }
    Ok(CharacterShape {
        height: total,
        radius,
    })
}

/// The walking shape of the skeleton whose sidecar is at `path`: its capsule, or the
/// [`PLAYER_SHAPE_FALLBACK`] with the reason. Says once per skeleton which of the two it is.
pub fn walking_shape(path: &Path, policy: CapsulePolicy) -> (CharacterShape, ShapeSource) {
    let read = std::fs::read(path)
        .map_err(CapsuleError::from)
        .and_then(|bytes| read_walking_capsule(&bytes, policy));
    let key = format!("npc-capsule:{}", path.display());
    match read {
        Ok(shape) => {
            crate::utils::info_once(&key, || {
                format!(
                    "npc capsule: {} walks with the {} capsule, radius {} height {} ({:?}; policy undecided, see ledger)",
                    path.display(),
                    policy.node.name(),
                    shape.radius,
                    shape.height,
                    policy.height,
                )
            });
            (shape, ShapeSource::Skeleton(policy.node))
        }
        Err(error) => {
            crate::utils::warn_once(&key, || {
                format!(
                    "npc capsule: {} gives no walking capsule ({error}); its bodies walk with the player's shape",
                    path.display()
                )
            });
            (PLAYER_SHAPE_FALLBACK, ShapeSource::PlayerFallback(error))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIDECAR: &str = r#"{"shapes": [
        {"type": "box", "node": "CharacterBumper", "half_extents": [1, 1, 1]},
        {"type": "capsule", "node": "CharacterController", "layer": 30, "radius": 2.0, "height": 10.0},
        {"type": "capsule", "node": "CharacterBumper", "layer": 29, "radius": 1.5, "height": 12.0}
    ]}"#;

    fn policy(node: WalkingNode, height: HeightMeaning) -> CapsulePolicy {
        CapsulePolicy { node, height }
    }

    fn read(node: WalkingNode, height: HeightMeaning) -> Result<CharacterShape, CapsuleError> {
        read_walking_capsule(SIDECAR.as_bytes(), policy(node, height))
    }

    #[test]
    fn the_policy_picks_the_node_whose_capsule_walks() {
        let controller = read(WalkingNode::CharacterController, HeightMeaning::Total).unwrap();
        assert_eq!((controller.radius, controller.height), (2.0, 10.0));
        let bumper = read(WalkingNode::CharacterBumper, HeightMeaning::Total).unwrap();
        assert_eq!((bumper.radius, bumper.height), (1.5, 12.0));
    }

    #[test]
    fn a_cylinder_length_is_grown_by_both_rounded_ends_to_the_total_height() {
        let shape = read(WalkingNode::CharacterBumper, HeightMeaning::CylinderLength).unwrap();
        assert_eq!(shape.height, 12.0 + 2.0 * 1.5);
    }

    #[test]
    fn a_node_without_a_capsule_gives_no_shape() {
        let only_a_box = br#"{"shapes": [{"type": "box", "node": "CharacterBumper", "half_extents": [1, 1, 1]}]}"#;
        assert!(matches!(
            read_walking_capsule(only_a_box, CapsulePolicy::UNDECIDED),
            Err(CapsuleError::NoCapsule("CharacterBumper"))
        ));
        let human = br#"{"shapes": [{"type": "capsule", "node": "CharacterBumper", "radius": 1.325, "height": 12.348}]}"#;
        assert!(matches!(
            read_walking_capsule(
                human,
                policy(WalkingNode::CharacterController, HeightMeaning::Total)
            ),
            Err(CapsuleError::NoCapsule("CharacterController"))
        ));
    }

    #[test]
    fn a_capsule_no_character_can_stand_in_is_refused() {
        let squashed = br#"{"shapes": [{"type": "capsule", "node": "CharacterBumper", "radius": 3.0, "height": 5.0}]}"#;
        assert!(matches!(
            read_walking_capsule(squashed, CapsulePolicy::UNDECIDED),
            Err(CapsuleError::Degenerate { .. })
        ));
    }

    #[test]
    fn a_capsule_without_a_radius_or_a_height_gives_no_shape() {
        for capsule in [
            r#"{"type": "capsule", "node": "CharacterBumper", "height": 12.0}"#,
            r#"{"type": "capsule", "node": "CharacterBumper", "radius": 1.5}"#,
        ] {
            let sidecar = format!(r#"{{"shapes": [{capsule}]}}"#);
            assert!(matches!(
                read_walking_capsule(sidecar.as_bytes(), CapsulePolicy::UNDECIDED),
                Err(CapsuleError::NoCapsule("CharacterBumper"))
            ));
        }
    }

    #[test]
    fn a_capsule_of_no_radius_is_refused_as_degenerate() {
        let flat = br#"{"shapes": [{"type": "capsule", "node": "CharacterBumper", "radius": 0.0, "height": 5.0}]}"#;
        assert!(matches!(
            read_walking_capsule(flat, CapsulePolicy::UNDECIDED),
            Err(CapsuleError::Degenerate { .. })
        ));
    }

    #[test]
    fn a_skeleton_without_a_usable_sidecar_walks_with_the_shape_of_the_player() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.col.json");
        let (shape, source) = walking_shape(&missing, CapsulePolicy::UNDECIDED);
        assert_eq!(shape.height, PLAYER_SHAPE_FALLBACK.height);
        assert_eq!(shape.radius, PLAYER_SHAPE_FALLBACK.radius);
        assert!(matches!(
            source,
            ShapeSource::PlayerFallback(CapsuleError::Unreadable(_))
        ));

        let present = dir.path().join("skeleton.col.json");
        std::fs::write(&present, SIDECAR).unwrap();
        let (shape, source) = walking_shape(&present, CapsulePolicy::UNDECIDED);
        assert_eq!(shape.radius, 1.5);
        assert!(matches!(
            source,
            ShapeSource::Skeleton(WalkingNode::CharacterBumper)
        ));
    }
}
