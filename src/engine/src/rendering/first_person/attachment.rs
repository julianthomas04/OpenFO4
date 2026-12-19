//! Models carried rigidly on a joint of the first-person body, such as the Pip-Boy on the wrist or
//! a weapon in the hand: each is a first-person character of its own that takes the body's pose.

use std::sync::Arc;

use glam::Mat4;

use crate::anim::skeleton::JointIndex;

use crate::rendering::gpu_driven::TextureHandle;
use crate::rendering::skinning::CharacterSystem;
use crate::rendering::skinning::character::CharacterId;
use crate::rendering::skinning::gpu_mesh::GpuSkinnedMesh;
use crate::rendering::skinning::materials::CharacterGpuContext;
use crate::rendering::skinning::rig::{
    CreatureLoadError, CreatureRig, ParsedAttachment, RigidAttachmentDef,
};

#[derive(Debug, thiserror::Error)]
pub enum AttachmentError {
    #[error("rigid attachment '{0}' is not in the character system")]
    NotSpawned(String),
    #[error("rigid attachment '{name}' rides joint {joint}, beyond the carrier pose of {joints}")]
    JointOutsidePose {
        name: String,
        joint: JointIndex,
        joints: usize,
    },
}

/// How the carrier is drawn this frame.
#[derive(Clone, Copy, Debug)]
pub struct CarrierPose<'a> {
    /// The carrier rig's model-space pose, one matrix per joint.
    pub model_pose: &'a [Mat4],
    /// The carrier's transform, relative to the view's eye (see `body::followed_view`).
    pub transform: Mat4,
}

/// A rigid model on a carrier joint, added to a `CharacterSystem` while shown.
pub struct RigidAttachment {
    rig: Arc<CreatureRig>,
    joint: JointIndex,
    id: Option<CharacterId>,
    hidden: bool,
    /// The model's space to the view's eye-relative space as last shown; `None` while not shown.
    joint_to_view: Option<Mat4>,
}

impl RigidAttachment {
    /// Loads `def` onto a joint of the `carrier` rig; it starts visible.
    pub fn load(
        carrier: &CreatureRig,
        def: &RigidAttachmentDef<'_>,
        gpu: &mut CharacterGpuContext,
    ) -> Result<Self, CreatureLoadError> {
        let parsed = CreatureRig::parse_rigid_attachment(&carrier.skeleton, def)?;
        Self::from_parsed(carrier, def, &parsed, gpu)
    }

    /// Uploads a model already read with `CreatureRig::parse_rigid_attachment`.
    pub fn from_parsed(
        carrier: &CreatureRig,
        def: &RigidAttachmentDef<'_>,
        parsed: &ParsedAttachment,
        gpu: &mut CharacterGpuContext,
    ) -> Result<Self, CreatureLoadError> {
        Ok(Self {
            rig: Arc::new(CreatureRig::rigid_attachment(carrier, def, parsed, gpu)?),
            joint: parsed.joint,
            id: None,
            hidden: false,
            joint_to_view: None,
        })
    }

    /// The textures the model's materials hold.
    pub fn texture_refs(&self) -> impl Iterator<Item = TextureHandle> + '_ {
        self.rig
            .meshes
            .iter()
            .flat_map(GpuSkinnedMesh::texture_refs)
    }

    /// The model's space to the view's eye-relative space as last shown, i.e. where its carrier
    /// joint was drawn; `None` while it is not shown.
    pub fn joint_to_view(&self) -> Option<Mat4> {
        self.joint_to_view
    }

    /// Hides or shows the model from the next [`show`](Self::show) on, e.g. a weapon while it is
    /// holstered.
    pub fn set_hidden(&mut self, hidden: bool) {
        self.hidden = hidden;
    }

    pub fn is_hidden(&self) -> bool {
        self.hidden
    }

    /// Draws the model on the carrier as posed and placed this frame; while hidden, takes it out.
    pub fn show(
        &mut self,
        system: &mut CharacterSystem,
        carrier: &CarrierPose<'_>,
    ) -> Result<(), AttachmentError> {
        if self.hidden {
            self.withdraw(system);
            return Ok(());
        }
        let joint = carrier
            .model_pose
            .get(usize::from(self.joint))
            .ok_or_else(|| AttachmentError::JointOutsidePose {
                name: self.rig.name.clone(),
                joint: self.joint,
                joints: carrier.model_pose.len(),
            })?;
        let id = match self.id {
            Some(id) => id,
            None => *self
                .id
                .insert(system.spawn_first_person(Arc::clone(&self.rig), carrier.transform)),
        };
        let character = system
            .character_mut(id)
            .ok_or_else(|| AttachmentError::NotSpawned(self.rig.name.clone()))?;
        character.set_model_pose(carrier.model_pose);
        character.set_transform(carrier.transform);
        self.joint_to_view = Some(carrier.transform * *joint);
        Ok(())
    }

    /// Takes the model out of the character system for good and gives its textures back.
    pub fn retire(mut self, system: &mut CharacterSystem, gpu: &mut CharacterGpuContext) {
        let was_shown = self.id.is_some();
        self.withdraw(system);
        if !was_shown {
            self.rig.release_textures(gpu);
        }
    }

    /// Takes the model out of the character system until it is shown again.
    pub fn withdraw(&mut self, system: &mut CharacterSystem) {
        self.joint_to_view = None;
        if let Some(id) = self.id.take() {
            system.queue_despawn(id);
        }
    }
}
