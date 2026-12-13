//! The first-person body: the player skeleton wearing body meshes, posed from outside and drawn
//! where the first-person camera looks from.

use std::f32::consts::FRAC_PI_2;
use std::sync::Arc;

use glam::{Mat4, Quat, Vec3};

use crate::anim::first_person_eye::CAMERA_BONE;
use crate::anim::pose::{PoseError, local_to_model};
use crate::anim::skeleton::{JointIndex, Trs};
use crate::bethesda_space::rotation_to_engine;
use crate::rendering::first_person::attachment::CarrierPose;
use crate::rendering::skinning::CharacterSystem;
use crate::rendering::skinning::character::CharacterId;
use crate::rendering::skinning::materials::CharacterGpuContext;
use crate::rendering::skinning::rig::{CreatureLoadError, CreatureRig};

const RIG_NAME: &str = "first-person body";

/// The meshes the body wears until the worn outfit is resolved, relative to the asset root.
pub const DEFAULT_OUTFIT: [&str; 2] = [
    "meshes/Actors/Character/CharacterAssets/1stPersonMaleBody.glb",
    "meshes/Actors/Character/CharacterAssets/1stPersonMaleHands.glb",
];

#[derive(Debug, thiserror::Error)]
pub enum BodyError {
    #[error("first-person body: {0}; re-run the installer")]
    Load(#[from] CreatureLoadError),
    #[error("first-person attachment: {0}; re-run the installer")]
    Attachment(CreatureLoadError),
    #[error("the Pip-Boy model has no '{0}' node to show the interface on; re-run the installer")]
    NoPipboyScreen(&'static str),
    #[error("first-person skeleton has no '{CAMERA_BONE}' bone to anchor the body at the eye")]
    NoCameraBone,
    #[error("the first-person body is not in the character system")]
    NotSpawned,
    #[error("pose has {got} joints, more than the {joints} of the first-person rig")]
    PoseLength { joints: usize, got: usize },
    #[error("first-person body pose: {0}")]
    Pose(#[from] PoseError),
}

/// Where the first-person view is, in engine space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BodyView {
    pub eye: Vec3,
    /// Radians, `forward = (cos yaw, 0, sin yaw)`.
    pub yaw: f32,
    /// Radians, positive looks up.
    pub pitch: f32,
}

/// The first-person body, loaded once and added to a `CharacterSystem` while shown.
pub struct FirstPersonBody {
    rig: Arc<CreatureRig>,
    id: Option<CharacterId>,
    camera: JointIndex,
    local: Vec<Trs>,
    model: Vec<Mat4>,
}

impl FirstPersonBody {
    /// Loads the skeleton and body meshes (full file paths). Finger joints the skeleton lacks are
    /// merged in after its own joints, so a pose of the skeleton's joints poses the rig's first
    /// joints and the merged ones keep their rest pose.
    pub fn load(
        gpu: &mut CharacterGpuContext,
        skeleton_path: &str,
        body_paths: &[impl AsRef<str>],
    ) -> Result<Self, BodyError> {
        let rig = Arc::new(CreatureRig::from_paths(
            RIG_NAME,
            skeleton_path,
            body_paths,
            gpu,
        )?);
        let camera = rig
            .skeleton
            .index_of(CAMERA_BONE)
            .ok_or(BodyError::NoCameraBone)?;
        Ok(Self {
            local: rig.skeleton.rest_pose().to_vec(),
            model: rig.rest_model_pose().to_vec(),
            rig,
            id: None,
            camera,
        })
    }

    /// The rig attachments are loaded onto.
    pub fn rig(&self) -> &CreatureRig {
        &self.rig
    }

    /// Shows the body in `local_pose` (the first joints of the rig, the rest at rest) with its
    /// `Camera` bone at the eye, facing and pitched like the view; returns the pose and place the
    /// attachments follow.
    pub fn show(
        &mut self,
        system: &mut CharacterSystem,
        local_pose: &[Trs],
        view: &BodyView,
    ) -> Result<CarrierPose<'_>, BodyError> {
        let joints = self.local.len();
        if local_pose.len() > joints {
            return Err(BodyError::PoseLength {
                joints,
                got: local_pose.len(),
            });
        }
        self.local[..local_pose.len()].copy_from_slice(local_pose);
        local_to_model(&self.rig.skeleton, &self.local, &mut self.model)?;
        let transform = view_transform(view, self.model[usize::from(self.camera)]);
        let id = match self.id {
            Some(id) => id,
            None => *self
                .id
                .insert(system.spawn_first_person(Arc::clone(&self.rig), transform)),
        };
        let character = system.character_mut(id).ok_or(BodyError::NotSpawned)?;
        character.set_model_pose(&self.model);
        character.set_transform(transform);
        Ok(CarrierPose {
            model_pose: &self.model,
            transform,
        })
    }

    /// Takes the body out of the character system until it is shown again.
    pub fn hide(&mut self, system: &mut CharacterSystem) {
        if let Some(id) = self.id.take() {
            system.queue_despawn(id);
        }
    }
}

/// World transform that puts the model-space `camera` joint at the eye: the model faces its -Z
/// axis (the converted forward), turned to the view's yaw and pitched about its own right axis.
fn view_transform(view: &BodyView, camera: Mat4) -> Mat4 {
    let facing = rotation_to_engine(0.0, 0.0, view.yaw + FRAC_PI_2);
    Mat4::from_translation(view.eye)
        * Mat4::from_quat(facing * Quat::from_rotation_x(view.pitch))
        * Mat4::from_translation(-camera.w_axis.truncate())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::look_direction;

    #[test]
    fn the_camera_joint_lands_on_the_eye_and_the_model_forward_on_the_view() {
        let camera = Mat4::from_translation(Vec3::new(0.3, 12.0, -0.5));
        for (yaw, pitch) in [(0.0, 0.0), (1.2, 0.4), (-2.5, -0.9)] {
            let view = BodyView {
                eye: Vec3::new(100.0, 5.0, -40.0),
                yaw,
                pitch,
            };
            let transform = view_transform(&view, camera);
            let eye = transform.transform_point3(camera.w_axis.truncate());
            assert!(eye.abs_diff_eq(view.eye, 1e-4), "{eye} vs {}", view.eye);
            let forward = transform.transform_vector3(Vec3::NEG_Z);
            assert!(
                forward.abs_diff_eq(look_direction(yaw, pitch), 1e-5),
                "{forward} vs {}",
                look_direction(yaw, pitch)
            );
        }
    }
}
