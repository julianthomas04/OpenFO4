//! The first-person body: the player skeleton wearing body meshes, posed from outside.

use std::sync::Arc;

use glam::Mat4;

use crate::rendering::skinning::CharacterSystem;
use crate::rendering::skinning::character::CharacterId;
use crate::rendering::skinning::materials::CharacterGpuContext;
use crate::rendering::skinning::rig::{CreatureLoadError, CreatureRig};

const RIG_NAME: &str = "first-person body";

#[derive(Debug, thiserror::Error)]
pub enum BodyError {
    #[error("the first-person body is not in the character system")]
    NotSpawned,
    #[error("pose has {got} joints, the first-person rig has {expected}")]
    PoseLength { expected: usize, got: usize },
}

/// Handle to the first-person body character living in a `CharacterSystem`.
#[derive(Debug)]
pub struct FirstPersonBody {
    id: CharacterId,
}

impl FirstPersonBody {
    /// Loads the skeleton and body meshes (full file paths) and adds the body to `system` at
    /// `transform`. Finger joints the skeleton lacks are merged in, so poses given to `set_pose`
    /// need one matrix per joint of the spawned rig's skeleton (`CreatureRig::skeleton`).
    pub fn spawn(
        system: &mut CharacterSystem,
        gpu: &mut CharacterGpuContext,
        skeleton_path: &str,
        body_paths: &[impl AsRef<str>],
        transform: Mat4,
    ) -> Result<Self, CreatureLoadError> {
        let rig = Arc::new(CreatureRig::from_paths(
            RIG_NAME,
            skeleton_path,
            body_paths,
            gpu,
        )?);
        Ok(Self {
            id: system.spawn_first_person(rig, transform),
        })
    }

    pub fn id(&self) -> CharacterId {
        self.id
    }

    /// Model-space pose, one matrix per joint of the rig's skeleton.
    pub fn set_pose(
        &self,
        system: &mut CharacterSystem,
        model_pose: &[Mat4],
    ) -> Result<(), BodyError> {
        let character = system.character_mut(self.id).ok_or(BodyError::NotSpawned)?;
        let expected = character.model_pose().len();
        if model_pose.len() != expected {
            return Err(BodyError::PoseLength {
                expected,
                got: model_pose.len(),
            });
        }
        character.set_model_pose(model_pose);
        Ok(())
    }

    pub fn set_transform(
        &self,
        system: &mut CharacterSystem,
        world: Mat4,
    ) -> Result<(), BodyError> {
        system
            .character_mut(self.id)
            .ok_or(BodyError::NotSpawned)?
            .set_transform(world);
        Ok(())
    }

    pub fn despawn(self, system: &mut CharacterSystem) {
        system.queue_despawn(self.id);
    }
}
