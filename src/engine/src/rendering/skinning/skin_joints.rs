//! Joints a body mesh skins that its skeleton lacks, taken over from the mesh's own node hierarchy.
//!
//! The first-person skeleton ends at the wrist; the hands mesh skins finger joints that only
//! exist in the mesh file's nodes.

use std::collections::{HashMap, HashSet};

use crate::anim::character_assets::{AnimationFileError, load_animation_file};
use crate::anim::{JointIndex, Skeleton, SkeletonError, Trs};

#[derive(Debug, thiserror::Error)]
pub enum JointMergeError {
    #[error("body {0}")]
    Body(#[from] AnimationFileError),
    #[error(
        "body '{body}': skin joint '{joint}' is missing from the skeleton and its parent '{parent}' is neither a skeleton joint nor a skin joint of the body"
    )]
    UnresolvedParent {
        body: String,
        joint: String,
        parent: String,
    },
    #[error(
        "body '{body}': skin joint '{joint}' is missing from the skeleton and has no parent in the body's hierarchy"
    )]
    NoParent { body: String, joint: String },
    #[error(transparent)]
    Skeleton(#[from] SkeletonError),
}

/// `skeleton` extended by every skin joint of the bodies it lacks, appended after the existing
/// joints in hierarchy order. A new joint hangs below its parent in the body's hierarchy, found by
/// name, and keeps the rest transform its node has there. Existing joints keep their indices.
/// A missing joint whose parent cannot be found is an error.
pub fn merge_missing_skin_joints(
    skeleton: &Skeleton,
    body_paths: &[impl AsRef<str>],
) -> Result<Skeleton, JointMergeError> {
    let mut merged = Merged::new(skeleton);
    for path in body_paths {
        let path = path.as_ref();
        let body = load_animation_file(path)?;
        merged.add_missing(path, &body.skeleton, &skin_joint_names(&body.skins))?;
    }
    merged.finish()
}

fn skin_joint_names(skins: &[crate::anim::SkinData]) -> HashSet<&str> {
    skins
        .iter()
        .flat_map(|skin| skin.joint_names.iter().map(String::as_str))
        .collect()
}

struct Merged<'a> {
    base: &'a Skeleton,
    names: Vec<String>,
    parents: Vec<Option<JointIndex>>,
    rest: Vec<Trs>,
    /// Joints appended so far, by lowercase name like the skeleton's own fallback lookup.
    appended: HashMap<String, JointIndex>,
}

impl<'a> Merged<'a> {
    fn new(base: &'a Skeleton) -> Self {
        Self {
            base,
            names: base.names().to_vec(),
            parents: base.parents().to_vec(),
            rest: base.rest_pose().to_vec(),
            appended: HashMap::new(),
        }
    }

    fn find(&self, name: &str) -> Option<JointIndex> {
        self.base
            .index_of(name)
            .or_else(|| self.appended.get(&name.to_lowercase()).copied())
    }

    /// `body` lists parents before children, so a missing parent is appended before its child.
    fn add_missing(
        &mut self,
        path: &str,
        body: &Skeleton,
        skin_joints: &HashSet<&str>,
    ) -> Result<(), JointMergeError> {
        for (index, name) in body.names().iter().enumerate() {
            if !skin_joints.contains(name.as_str()) || self.find(name).is_some() {
                continue;
            }
            let parent_name =
                body.parents()[index].map(|parent| body.names()[parent as usize].as_str());
            let parent_name = parent_name.ok_or_else(|| JointMergeError::NoParent {
                body: path.to_owned(),
                joint: name.clone(),
            })?;
            let parent =
                self.find(parent_name)
                    .ok_or_else(|| JointMergeError::UnresolvedParent {
                        body: path.to_owned(),
                        joint: name.clone(),
                        parent: parent_name.to_owned(),
                    })?;
            let joint = self.names.len() as JointIndex;
            self.appended.insert(name.to_lowercase(), joint);
            self.names.push(name.clone());
            self.parents.push(Some(parent));
            self.rest.push(body.rest_pose()[index]);
        }
        Ok(())
    }

    fn finish(self) -> Result<Skeleton, JointMergeError> {
        Ok(Skeleton::new(self.names, self.parents, self.rest)?)
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use super::*;
    use crate::rendering::skinning::test_fixtures::{skeleton_glb, skinned_glb, write};

    fn player_skeleton(dir: &tempfile::TempDir) -> Skeleton {
        let path = write(
            dir,
            "skeleton.glb",
            &skeleton_glb(
                r#"{"name":"Root","children":[1]},{"name":"LArm_Hand","translation":[1,0,0]}"#,
            ),
        );
        crate::anim::character_assets::load_skeleton(&path).unwrap()
    }

    fn hands(dir: &tempfile::TempDir, name: &str, nodes: &str, skin: &[usize]) -> String {
        write(dir, name, &skinned_glb(nodes, skin))
    }

    const HAND_CHAIN: &str = r#"{"name":"Root","children":[1]},
        {"name":"LArm_Hand","children":[2]},
        {"name":"LArm_Finger11","translation":[0,0.5,0],"children":[3]},
        {"name":"LArm_Finger12","translation":[0,0.25,0]}"#;

    #[test]
    fn missing_skin_joints_are_appended_below_their_parent_with_the_rest_pose_of_the_mesh() {
        let dir = tempfile::tempdir().unwrap();
        let skeleton = player_skeleton(&dir);
        let body = hands(&dir, "hands.glb", HAND_CHAIN, &[0, 1, 2, 3]);

        let merged = merge_missing_skin_joints(&skeleton, &[body]).unwrap();

        assert_eq!(
            merged.names(),
            ["Root", "LArm_Hand", "LArm_Finger11", "LArm_Finger12"]
        );
        assert_eq!(merged.parents(), [None, Some(0), Some(1), Some(2)]);
        assert_eq!(merged.rest_pose()[2].translation, Vec3::new(0.0, 0.5, 0.0));
        assert_eq!(merged.rest_pose()[3].translation, Vec3::new(0.0, 0.25, 0.0));
        assert_eq!(
            merged.rest_pose()[1].translation,
            Vec3::new(1.0, 0.0, 0.0),
            "existing joints keep the skeleton's own rest pose, not the mesh's"
        );
    }

    #[test]
    fn a_body_whose_joints_all_exist_leaves_the_skeleton_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let skeleton = player_skeleton(&dir);
        let body = hands(
            &dir,
            "body.glb",
            r#"{"name":"Root","children":[1]},{"name":"LArm_Hand"}"#,
            &[0, 1],
        );

        let merged = merge_missing_skin_joints(&skeleton, &[body]).unwrap();

        assert_eq!(merged.names(), skeleton.names());
        assert_eq!(merged.parents(), skeleton.parents());
    }

    #[test]
    fn a_joint_shared_by_two_bodies_is_appended_once() {
        let dir = tempfile::tempdir().unwrap();
        let skeleton = player_skeleton(&dir);
        let first = hands(&dir, "a.glb", HAND_CHAIN, &[0, 1, 2]);
        let second = hands(&dir, "b.glb", HAND_CHAIN, &[0, 1, 2, 3]);

        let merged = merge_missing_skin_joints(&skeleton, &[first, second]).unwrap();

        assert_eq!(merged.len(), 4);
    }

    #[test]
    fn a_missing_joint_below_a_node_that_is_neither_skinned_nor_in_the_skeleton_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let skeleton = player_skeleton(&dir);
        let body = hands(
            &dir,
            "hands.glb",
            r#"{"name":"Root","children":[1]},
                {"name":"LArm_Hand","children":[2]},
                {"name":"Knuckle","children":[3]},
                {"name":"LArm_Finger11"}"#,
            &[0, 1, 3],
        );

        let error = merge_missing_skin_joints(&skeleton, &[body]).unwrap_err();

        assert!(
            matches!(
                &error,
                JointMergeError::UnresolvedParent { joint, parent, .. }
                    if joint == "LArm_Finger11" && parent == "Knuckle"
            ),
            "{error}"
        );
    }

    #[test]
    fn a_missing_joint_without_a_parent_in_the_body_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let skeleton = player_skeleton(&dir);
        let body = hands(
            &dir,
            "hands.glb",
            r#"{"name":"Root"},{"name":"Detached"}"#,
            &[0, 1],
        );

        let error = merge_missing_skin_joints(&skeleton, &[body]).unwrap_err();

        assert!(
            matches!(&error, JointMergeError::NoParent { joint, .. } if joint == "Detached"),
            "{error}"
        );
    }

    #[test]
    fn a_missing_body_file_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let skeleton = player_skeleton(&dir);
        let missing = dir.path().join("none.glb").to_string_lossy().into_owned();

        let error = merge_missing_skin_joints(&skeleton, &[missing]).unwrap_err();

        assert!(matches!(
            error,
            JointMergeError::Body(AnimationFileError::Missing { .. })
        ));
    }
}
