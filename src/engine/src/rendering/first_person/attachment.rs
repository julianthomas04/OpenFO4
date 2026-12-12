//! Models carried rigidly on a joint of the first-person body, such as the Pip-Boy on the wrist or
//! a weapon in the hand: each is a first-person character of its own that takes the body's pose.

use std::sync::Arc;

use glam::Mat4;

use crate::rendering::skinning::CharacterSystem;
use crate::rendering::skinning::character::CharacterId;
use crate::rendering::skinning::materials::CharacterGpuContext;
use crate::rendering::skinning::rig::{CreatureLoadError, CreatureRig, RigidAttachmentDef};

#[derive(Debug, thiserror::Error)]
pub enum AttachmentError {
    #[error("rigid attachment '{0}' is not in the character system")]
    NotSpawned(String),
}

/// How the carrier is drawn this frame.
#[derive(Clone, Copy, Debug)]
pub struct CarrierPose<'a> {
    /// The carrier rig's model-space pose, one matrix per joint.
    pub model_pose: &'a [Mat4],
    /// The carrier's world transform.
    pub transform: Mat4,
}

/// A rigid model on a carrier joint, added to a `CharacterSystem` while shown.
pub struct RigidAttachment {
    rig: Arc<CreatureRig>,
    id: Option<CharacterId>,
    hidden: bool,
}

impl RigidAttachment {
    /// Loads `def` onto a joint of the `carrier` rig; it starts visible.
    pub fn load(
        carrier: &CreatureRig,
        def: &RigidAttachmentDef<'_>,
        gpu: &mut CharacterGpuContext,
    ) -> Result<Self, CreatureLoadError> {
        Ok(Self {
            rig: Arc::new(CreatureRig::rigid_attachment(carrier, def, gpu)?),
            id: None,
            hidden: false,
        })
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
        Ok(())
    }

    /// Takes the model out of the character system until it is shown again.
    pub fn withdraw(&mut self, system: &mut CharacterSystem) {
        if let Some(id) = self.id.take() {
            system.queue_despawn(id);
        }
    }
}
