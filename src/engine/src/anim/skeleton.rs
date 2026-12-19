use std::collections::HashMap;

use glam::{Mat4, Quat, Vec3};

pub type JointIndex = u16;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trs {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Trs {
    pub const IDENTITY: Self = Self {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };

    pub fn to_matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }
}

impl Default for Trs {
    fn default() -> Self {
        Self::IDENTITY
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SkeletonError {
    #[error(
        "skeleton arrays disagree in length: {names} names, {parents} parents, {rest} rest transforms"
    )]
    LengthMismatch {
        names: usize,
        parents: usize,
        rest: usize,
    },
    #[error("skeleton has {0} joints, more than a joint index can address")]
    TooManyJoints(usize),
    #[error("duplicate joint name {0:?}")]
    DuplicateName(String),
    #[error("joint {joint} ({name:?}) names parent {parent}, which does not come before it")]
    ParentNotBeforeChild {
        joint: usize,
        name: String,
        parent: JointIndex,
    },
    #[error(
        "bone {name:?} of the added rig has no parent in the skeleton or among the added bones"
    )]
    UnplacedBone { name: String },
}

#[derive(Clone, Debug)]
pub struct Skeleton {
    names: Vec<String>,
    index_by_name: HashMap<String, JointIndex>,
    /// Fallback for sources that disagree on case (the Gamebryo NIF skeleton
    /// says "HEAD" where the Havok one says "Head"); the first joint wins.
    index_by_lowercase_name: HashMap<String, JointIndex>,
    parents: Vec<Option<JointIndex>>,
    rest: Vec<Trs>,
}

impl Skeleton {
    pub fn new(
        names: Vec<String>,
        parents: Vec<Option<JointIndex>>,
        rest: Vec<Trs>,
    ) -> Result<Self, SkeletonError> {
        if names.len() != parents.len() || names.len() != rest.len() {
            return Err(SkeletonError::LengthMismatch {
                names: names.len(),
                parents: parents.len(),
                rest: rest.len(),
            });
        }
        if names.len() > JointIndex::MAX as usize + 1 {
            return Err(SkeletonError::TooManyJoints(names.len()));
        }

        let mut index_by_name = HashMap::with_capacity(names.len());
        let mut index_by_lowercase_name = HashMap::with_capacity(names.len());
        for (joint, name) in names.iter().enumerate() {
            if index_by_name
                .insert(name.clone(), joint as JointIndex)
                .is_some()
            {
                return Err(SkeletonError::DuplicateName(name.clone()));
            }
            index_by_lowercase_name
                .entry(name.to_lowercase())
                .or_insert(joint as JointIndex);
        }
        for (joint, parent) in parents.iter().enumerate() {
            if let Some(parent) = *parent
                && parent as usize >= joint
            {
                return Err(SkeletonError::ParentNotBeforeChild {
                    joint,
                    name: names[joint].clone(),
                    parent,
                });
            }
        }

        Ok(Self {
            names,
            index_by_name,
            index_by_lowercase_name,
            parents,
            rest,
        })
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub fn parents(&self) -> &[Option<JointIndex>] {
        &self.parents
    }

    pub fn rest_pose(&self) -> &[Trs] {
        &self.rest
    }

    /// This skeleton plus every bone of `rig` it lacks (matched by name like [`Self::index_of`]),
    /// appended in the rig's order after the existing joints, which keep their indices. An added
    /// bone hangs below its rig parent as found by name and keeps the rig's rest transform for it.
    /// The rig lists parents before children, so a missing parent is added before its child.
    pub fn extended_with(&self, rig: &Self) -> Result<Self, SkeletonError> {
        let mut extended = self.clone();
        for (bone, name) in rig.names.iter().enumerate() {
            if extended.index_of(name).is_some() {
                continue;
            }
            let parent = rig.parents[bone]
                .and_then(|parent| extended.index_of(&rig.names[parent as usize]))
                .ok_or_else(|| SkeletonError::UnplacedBone { name: name.clone() })?;
            let joint = extended.names.len() as JointIndex;
            extended.names.push(name.clone());
            extended.index_by_name.insert(name.clone(), joint);
            extended
                .index_by_lowercase_name
                .entry(name.to_lowercase())
                .or_insert(joint);
            extended.parents.push(Some(parent));
            extended.rest.push(rig.rest[bone]);
        }
        if extended.names.len() > JointIndex::MAX as usize + 1 {
            return Err(SkeletonError::TooManyJoints(extended.names.len()));
        }
        Ok(extended)
    }

    /// An exact name match wins; otherwise the name is matched ignoring case.
    pub fn index_of(&self, name: &str) -> Option<JointIndex> {
        self.index_by_name
            .get(name)
            .or_else(|| self.index_by_lowercase_name.get(&name.to_lowercase()))
            .copied()
    }
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    reason = "fixture values are exactly representable in f32"
)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    fn skeleton(
        list: &[&str],
        parents: Vec<Option<JointIndex>>,
    ) -> Result<Skeleton, SkeletonError> {
        let rest = vec![Trs::IDENTITY; list.len()];
        Skeleton::new(names(list), parents, rest)
    }

    #[test]
    fn new_rejects_arrays_of_different_length() {
        let err =
            Skeleton::new(names(&["a", "b"]), vec![None], vec![Trs::IDENTITY; 2]).unwrap_err();
        assert!(matches!(
            err,
            SkeletonError::LengthMismatch {
                names: 2,
                parents: 1,
                rest: 2
            }
        ));
    }

    #[test]
    fn new_rejects_duplicate_names() {
        let err = skeleton(&["a", "a"], vec![None, Some(0)]).unwrap_err();
        assert!(matches!(err, SkeletonError::DuplicateName(n) if n == "a"));
    }

    #[test]
    fn new_rejects_a_parent_that_comes_after_its_child() {
        let err = skeleton(&["child", "parent"], vec![Some(1), None]).unwrap_err();
        assert!(matches!(
            err,
            SkeletonError::ParentNotBeforeChild {
                joint: 0,
                parent: 1,
                ..
            }
        ));
    }

    #[test]
    fn new_rejects_a_joint_that_is_its_own_parent() {
        let err = skeleton(&["a"], vec![Some(0)]).unwrap_err();
        assert!(matches!(
            err,
            SkeletonError::ParentNotBeforeChild { joint: 0, .. }
        ));
    }

    #[test]
    fn new_rejects_more_joints_than_an_index_can_address() {
        let count = JointIndex::MAX as usize + 2;
        let names: Vec<String> = (0..count).map(|i| i.to_string()).collect();
        let err = Skeleton::new(names, vec![None; count], vec![Trs::IDENTITY; count]).unwrap_err();
        assert!(matches!(err, SkeletonError::TooManyJoints(n) if n == count));
    }

    #[test]
    fn index_of_finds_exact_names() {
        let s = skeleton(&["root", "Head"], vec![None, Some(0)]).unwrap();
        assert_eq!(s.index_of("Head"), Some(1));
        assert_eq!(s.index_of("missing"), None);
    }

    #[test]
    fn index_of_falls_back_to_case_insensitive_match() {
        let s = skeleton(&["root", "Head"], vec![None, Some(0)]).unwrap();
        assert_eq!(s.index_of("HEAD"), Some(1));
    }

    #[test]
    fn index_of_prefers_exact_match_over_case_insensitive_one() {
        let s = skeleton(&["HEAD", "Head"], vec![None, None]).unwrap();
        assert_eq!(s.index_of("Head"), Some(1));
        assert_eq!(s.index_of("head"), Some(0), "first joint wins the fallback");
    }

    fn translated(x: f32) -> Trs {
        Trs {
            translation: glam::Vec3::new(x, 0.0, 0.0),
            ..Trs::IDENTITY
        }
    }

    #[test]
    fn extending_appends_the_missing_bones_after_the_existing_joints_below_their_parents() {
        let body = skeleton(&["Root", "Hand"], vec![None, Some(0)]).unwrap();
        let rig = Skeleton::new(
            names(&["Root", "Hand", "WEAPON", "Mag"]),
            vec![None, Some(0), Some(1), Some(2)],
            vec![
                Trs::IDENTITY,
                Trs::IDENTITY,
                translated(2.0),
                translated(3.0),
            ],
        )
        .unwrap();
        let extended = body.extended_with(&rig).unwrap();
        assert_eq!(extended.len(), 4);
        assert_eq!(extended.index_of("Hand"), Some(1), "existing indices stay");
        assert_eq!(extended.index_of("WEAPON"), Some(2));
        assert_eq!(extended.index_of("Mag"), Some(3));
        assert_eq!(extended.parents()[2], Some(1));
        assert_eq!(extended.parents()[3], Some(2), "a child of an added bone");
        assert_eq!(
            extended.rest_pose()[2].translation.x,
            2.0,
            "the rig's rest pose"
        );
    }

    #[test]
    fn a_rig_bone_that_differs_only_in_case_is_not_added_again() {
        let body = skeleton(&["Root", "Hand"], vec![None, Some(0)]).unwrap();
        let rig = Skeleton::new(
            names(&["ROOT", "HAND", "WEAPON"]),
            vec![None, Some(0), Some(1)],
            vec![Trs::IDENTITY; 3],
        )
        .unwrap();
        let extended = body.extended_with(&rig).unwrap();
        assert_eq!(extended.len(), 3);
        assert_eq!(
            extended.parents()[2],
            Some(1),
            "found below its parent by name"
        );
    }

    #[test]
    fn a_rig_without_new_bones_leaves_the_skeleton_as_it_is() {
        let body = skeleton(&["Root", "Hand"], vec![None, Some(0)]).unwrap();
        let rig = skeleton(&["Root"], vec![None]).unwrap();
        let extended = body.extended_with(&rig).unwrap();
        assert_eq!(extended.len(), 2);
    }

    #[test]
    fn a_new_rig_root_has_no_place_in_the_skeleton() {
        let body = skeleton(&["Root"], vec![None]).unwrap();
        let rig = skeleton(&["Other"], vec![None]).unwrap();
        assert!(matches!(
            body.extended_with(&rig),
            Err(SkeletonError::UnplacedBone { name }) if name == "Other"
        ));
    }

    #[test]
    fn a_new_bone_below_a_parent_the_skeleton_lacks_has_no_place_either() {
        let body = skeleton(&["Root"], vec![None]).unwrap();
        let rig = skeleton(&["Root", "Hand", "WEAPON"], vec![None, None, Some(1)]).unwrap();
        assert!(matches!(
            body.extended_with(&rig),
            Err(SkeletonError::UnplacedBone { name }) if name == "Hand"
        ));
    }
}
