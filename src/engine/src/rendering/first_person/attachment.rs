//! Models attached to the first-person body, either carried rigidly on one joint (the Pip-Boy on
//! the wrist, a weapon in the hand) or skinned to its pose: each is a first-person character of its own.

use std::sync::Arc;
use std::time::Instant;

use glam::Mat4;

use crate::anim::skeleton::JointIndex;

use crate::rendering::broken_asset::BrokenAsset;
use crate::rendering::first_person::held_textures::HeldTextures;
use crate::rendering::gpu_driven::TextureHandle;
use crate::rendering::skinning::CharacterSystem;
use crate::rendering::skinning::character::CharacterId;
use crate::rendering::skinning::gpu_mesh::GpuSkinnedMesh;
use crate::rendering::skinning::materials::CharacterGpuContext;
use crate::rendering::skinning::rig::{
    CreatureLoadError, CreatureRig, ParsedAttachment, RigidAttachmentDef,
};
use crate::rendering::texture_streaming::residency::TextureResidency;
use crate::rendering::texture_streaming::view_binding::ViewBinding;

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

#[derive(Debug, thiserror::Error)]
pub enum SkinnedAttachmentError {
    #[error("attachment '{name}' expected {expected} pose joints, got {actual}")]
    PoseLength {
        name: String,
        expected: usize,
        actual: usize,
    },
    #[error("attachment '{0}' is not in the character system")]
    NotSpawned(String),
}

/// A skinned model on a carrier's pose, added to a `CharacterSystem` while shown.
pub struct SkinnedAttachment {
    rig: Arc<CreatureRig>,
    id: Option<CharacterId>,
    textures: HeldTextures,
}

impl SkinnedAttachment {
    pub fn load(
        carrier: &CreatureRig,
        path: &str,
        gpu: &mut CharacterGpuContext,
    ) -> Result<Self, CreatureLoadError> {
        Ok(Self {
            rig: Arc::new(CreatureRig::skinned_attachment(carrier, path, gpu)?),
            id: None,
            textures: HeldTextures::default(),
        })
    }

    fn texture_refs(&self) -> impl Iterator<Item = TextureHandle> + '_ {
        self.rig
            .meshes
            .iter()
            .flat_map(GpuSkinnedMesh::texture_refs)
    }

    pub fn note_texture_demand(&self, residency: &mut TextureResidency) {
        residency.note_full_detail(self.texture_refs());
    }

    /// Draws the model in the carrier's pose once its textures are ready. The owner calls
    /// `note_texture_demand` every frame, also while the model is not shown.
    pub fn show(
        &mut self,
        system: &mut CharacterSystem,
        carrier: &CarrierPose<'_>,
        residency: &mut TextureResidency,
        binding: &ViewBinding,
        now: Instant,
    ) -> Result<(), SkinnedAttachmentError> {
        let expected = self.rig.skeleton.names().len();
        if carrier.model_pose.len() != expected {
            self.withdraw(system);
            return Err(SkinnedAttachmentError::PoseLength {
                name: self.rig.name.clone(),
                expected,
                actual: carrier.model_pose.len(),
            });
        }
        let handles: Vec<_> = self.texture_refs().collect();
        if !self
            .textures
            .may_draw(&handles, residency, binding, now, |waited, waiting| {
                BrokenAsset::AttachmentTexturesOverdue {
                    model: self.rig.name.clone(),
                    waited,
                    waiting,
                }
            })
        {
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
            .ok_or_else(|| SkinnedAttachmentError::NotSpawned(self.rig.name.clone()))?;
        character.set_model_pose(carrier.model_pose);
        character.set_transform(carrier.transform);
        Ok(())
    }

    pub fn withdraw(&mut self, system: &mut CharacterSystem) {
        if let Some(id) = self.id.take() {
            system.queue_despawn(id);
        }
    }

    pub fn retire(mut self, system: &mut CharacterSystem, gpu: &mut CharacterGpuContext) {
        self.withdraw(system);
        if Arc::strong_count(&self.rig) == 1 {
            self.rig.release_textures(gpu);
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::character_assets::load_skeleton;
    use crate::rendering::cube_array::CubeArray;
    use crate::rendering::gpu_driven::{MAX_TEXTURES, MaterialRegistry, TextureArray};
    use crate::rendering::skinning::character::CharacterKind;
    use crate::rendering::skinning::test_fixtures::{
        skeleton_glb, skinned_glb, skinned_glb_with_binds, two_skin_glb, write,
    };
    use crate::rendering::texture_streaming::policy::ResidencyPolicy;

    fn with_fixture(
        test: &str,
        run: impl FnOnce(&mut CharacterSystem, &mut CharacterGpuContext<'_>, &CreatureRig, &str),
    ) {
        let Some((device, queue)) = crate::rendering::gpu_test::test_device(test) else {
            return;
        };
        let root = tempfile::tempdir().unwrap();
        let root_path = root.path().to_str().unwrap();
        let nodes = r#"{"name":"Root","children":[1]},{"name":"JointB"}"#;
        let skeleton_path = write(&root, "skeleton.glb", &skeleton_glb(nodes));
        let binds = [
            Mat4::from_translation(glam::Vec3::X),
            Mat4::from_translation(glam::Vec3::Y),
        ];
        let body_path = write(
            &root,
            "body.glb",
            &skinned_glb_with_binds(nodes, &[0, 1], &binds),
        );
        let skeleton = load_skeleton(&skeleton_path).unwrap();
        let mut system = CharacterSystem::new(&device, root_path);
        let mut array = TextureArray::new(&device, &queue);
        let mut residency = TextureResidency::new(
            ResidencyPolicy {
                global_skip: 0,
                max_anisotropy: 16,
            },
            root_path,
        );
        let mut materials = MaterialRegistry::new(&device);
        let mut cubes = CubeArray::new(&device, &queue, root.path());
        let mut gpu = CharacterGpuContext {
            device: &device,
            queue: &queue,
            texture_array: &mut array,
            residency: &mut residency,
            material_registry: &mut materials,
            cube_array: &mut cubes,
        };
        let carrier = CreatureRig::from_paths(
            "carrier",
            &skeleton,
            &skeleton_path,
            &[&body_path],
            &mut gpu,
        )
        .unwrap();
        run(&mut system, &mut gpu, &carrier, &body_path);
        carrier.release_textures(&mut gpu);
    }

    fn texture_backed(
        carrier: &CreatureRig,
        path: &str,
        gpu: &mut CharacterGpuContext<'_>,
    ) -> (SkinnedAttachment, TextureHandle) {
        let mut attachment = SkinnedAttachment::load(carrier, path, gpu).unwrap();
        let path = "textures/synthetic.dds";
        let (handle, _) = gpu
            .residency
            .admit(
                gpu.texture_array,
                gpu.device,
                gpu.queue,
                path,
                true,
                None,
                false,
                crate::rendering::gpu_driven::WHITE_SLOT,
            )
            .unwrap()
            .unwrap();
        assert_eq!(gpu.texture_array.try_add_ref(path), Some(handle));
        gpu.residency.track_missing_for_test(handle);
        let rig = Arc::get_mut(&mut attachment.rig).unwrap();
        assert_eq!(rig.meshes.len(), 1);
        assert_eq!(rig.meshes[0].parts.len(), 1);
        rig.meshes[0].parts[0].material.texture_refs.push(handle);
        (attachment, handle)
    }

    fn release_observer(gpu: &mut CharacterGpuContext<'_>, handle: TextureHandle) {
        assert!(
            gpu.texture_array.is_current(handle),
            "observer reference must survive"
        );
        assert!(
            gpu.texture_array.release(handle),
            "observer must be the last reference"
        );
        gpu.residency.forget(handle);
    }

    fn show(
        attachment: &mut SkinnedAttachment,
        system: &mut CharacterSystem,
        gpu: &mut CharacterGpuContext<'_>,
        pose: &[Mat4],
        transform: Mat4,
    ) {
        attachment
            .show(
                system,
                &CarrierPose {
                    model_pose: pose,
                    transform,
                },
                gpu.residency,
                &ViewBinding::new(MAX_TEXTURES as usize),
                Instant::now(),
            )
            .unwrap();
    }

    #[test]
    fn attachment_gpu_load_rejects_missing_model_and_joint() {
        with_fixture("missing model", |system, gpu, carrier, _| {
            let root = tempfile::tempdir().unwrap();
            let missing = root.path().join("missing.glb");
            assert!(SkinnedAttachment::load(carrier, missing.to_str().unwrap(), gpu).is_err());
            let nodes = r#"{"name":"Root","children":[1]},{"name":"Absent"}"#;
            let path = write(&root, "unknown.glb", &skinned_glb(nodes, &[0, 1]));
            assert!(matches!(
                SkinnedAttachment::load(carrier, &path, gpu),
                Err(CreatureLoadError::Body {
                    path: failed_path,
                    source: crate::assets::types::skinned_mesh::SkinnedMeshError::UnknownJoint { joint, .. }
                }) if failed_path == path && joint == "Absent"
            ));
            assert!(system.characters().is_empty());
        });
    }

    #[test]
    fn b_gpu_live_pose_updates_and_invalid_pose_withdraws() {
        use crate::rendering::skinning::character::RenderLayer;
        with_fixture("live pose", |system, gpu, carrier, path| {
            let mut attachment = SkinnedAttachment::load(carrier, path, gpu).unwrap();
            assert!(system.characters().is_empty());
            let pose1 = [Mat4::from_translation(glam::Vec3::X), Mat4::IDENTITY];
            let pose2 = [Mat4::IDENTITY, Mat4::from_translation(glam::Vec3::Y)];
            for (pose, transform) in [
                (&pose1[..], Mat4::from_translation(glam::Vec3::Z)),
                (&pose2[..], Mat4::from_translation(glam::Vec3::X * 4.0)),
            ] {
                show(&mut attachment, system, gpu, pose, transform);
                assert_eq!(system.characters().len(), 1);
                let instance = &system.characters()[0];
                assert_eq!(instance.rig().meshes.len(), 1);
                assert_eq!(instance.rig().meshes[0].parts.len(), 1);
                assert_eq!(instance.rig().meshes[0].inverse_binds.len(), 1);
                assert_eq!(instance.rig().meshes[0].inverse_binds[0].len(), 2);
                assert_eq!(
                    instance.rig().meshes[0].inverse_binds[0][0],
                    Mat4::from_translation(glam::Vec3::X)
                );
                assert_eq!(
                    instance.rig().meshes[0].inverse_binds[0][1],
                    Mat4::from_translation(glam::Vec3::Y)
                );
                assert_eq!(instance.kind(), CharacterKind::FirstPerson);
                assert_eq!(instance.kind().layer(), RenderLayer::Viewmodel);
                assert!(!instance.kind().casts_shadow());
                assert_eq!(instance.model_pose(), pose);
                assert_eq!(*instance.transform(), transform);
            }
            let binding = ViewBinding::new(MAX_TEXTURES as usize);
            let result = attachment.show(
                system,
                &CarrierPose {
                    model_pose: &pose1[..1],
                    transform: Mat4::IDENTITY,
                },
                gpu.residency,
                &binding,
                Instant::now(),
            );
            assert!(matches!(
                result,
                Err(SkinnedAttachmentError::PoseLength {
                    expected: 2,
                    actual: 1,
                    ..
                })
            ));
            system.apply_pending(gpu);
            assert!(system.characters().is_empty());
            attachment.retire(system, gpu);
        });
    }

    #[test]
    fn b_gpu_two_skins_upload_their_own_joints_and_binds() {
        with_fixture("two skins", |_system, gpu, carrier, _| {
            let root = tempfile::tempdir().unwrap();
            let path = write(&root, "two.glb", &two_skin_glb());
            let parsed =
                crate::rendering::skinning::rig::read_skinned_attachment(&path, &carrier.skeleton)
                    .unwrap();
            for (part, expected) in parsed.parts.iter().zip([[0_u16, 1, 0], [1, 0, 1]]) {
                assert_eq!(
                    part.skin_vertices
                        .iter()
                        .map(|vertex| vertex.joints[0])
                        .collect::<Vec<_>>(),
                    expected
                );
            }
            let rig = CreatureRig::skinned_attachment(carrier, &path, gpu).unwrap();
            assert_eq!(rig.meshes.len(), 1);
            let mesh = &rig.meshes[0];
            assert_eq!(mesh.parts.len(), 2);
            assert_eq!(mesh.inverse_binds.len(), 2);
            assert_eq!(
                mesh.inverse_binds[0],
                vec![
                    Mat4::from_translation(glam::Vec3::X),
                    Mat4::from_translation(glam::Vec3::Y),
                ]
            );
            assert_eq!(
                mesh.inverse_binds[1],
                vec![
                    Mat4::from_translation(glam::Vec3::X * 3.0),
                    Mat4::from_translation(glam::Vec3::Z * 2.0),
                ]
            );
            assert_eq!(
                mesh.parts.iter().map(|part| part.skin).collect::<Vec<_>>(),
                vec![0, 1]
            );
            assert_eq!(rig.palette_start(0, 0), 0);
            assert_eq!(rig.palette_start(0, 1), 2);
            rig.release_textures(gpu);
        });
    }

    #[test]
    fn b_gpu_show_reports_character_despawned_externally() {
        with_fixture("external despawn", |system, gpu, carrier, path| {
            let mut attachment = SkinnedAttachment::load(carrier, path, gpu).unwrap();
            let pose = [Mat4::IDENTITY; 2];
            show(&mut attachment, system, gpu, &pose, Mat4::IDENTITY);
            system.queue_despawn(attachment.id.unwrap());
            system.apply_pending(gpu);
            let result = attachment.show(
                system,
                &CarrierPose {
                    model_pose: &pose,
                    transform: Mat4::IDENTITY,
                },
                gpu.residency,
                &ViewBinding::new(MAX_TEXTURES as usize),
                Instant::now(),
            );
            assert!(
                matches!(result, Err(SkinnedAttachmentError::NotSpawned(ref name)) if name == path)
            );
            attachment.id = None;
            attachment.retire(system, gpu);
        });
    }

    #[test]
    fn b_gpu_waits_for_texture_and_binding() {
        with_fixture("texture readiness", |system, gpu, carrier, path| {
            let (mut attachment, handle) = texture_backed(carrier, path, gpu);
            gpu.residency.track_pending_for_test(handle);
            let pose = [Mat4::IDENTITY; 2];
            let carrier_pose = CarrierPose {
                model_pose: &pose,
                transform: Mat4::IDENTITY,
            };
            let mut binding = ViewBinding::new(MAX_TEXTURES as usize);
            attachment
                .show(
                    system,
                    &carrier_pose,
                    gpu.residency,
                    &binding,
                    Instant::now(),
                )
                .unwrap();
            assert!(system.characters().is_empty());
            gpu.residency.track_missing_for_test(handle);
            binding.note_change(handle.slot);
            attachment
                .show(
                    system,
                    &carrier_pose,
                    gpu.residency,
                    &binding,
                    Instant::now(),
                )
                .unwrap();
            assert!(system.characters().is_empty());
            binding.mark_bound();
            attachment
                .show(
                    system,
                    &carrier_pose,
                    gpu.residency,
                    &binding,
                    Instant::now(),
                )
                .unwrap();
            assert_eq!(system.characters().len(), 1);
            gpu.residency.track_pending_for_test(handle);
            let next_pose = [Mat4::from_translation(glam::Vec3::X), Mat4::IDENTITY];
            attachment
                .show(
                    system,
                    &CarrierPose {
                        model_pose: &next_pose,
                        transform: Mat4::IDENTITY,
                    },
                    gpu.residency,
                    &binding,
                    Instant::now(),
                )
                .unwrap();
            assert_eq!(system.characters()[0].model_pose(), &next_pose[..]);
            attachment.retire(system, gpu);
            system.apply_pending(gpu);
            release_observer(gpu, handle);
        });
    }

    #[test]
    fn b_gpu_reports_overdue_texture_once() {
        use crate::rendering::texture_streaming::readiness::{
            MAX_WAIT_STEP, TEXTURE_READY_DEADLINE,
        };
        with_fixture("overdue texture", |system, gpu, carrier, path| {
            let (mut attachment, handle) = texture_backed(carrier, path, gpu);
            gpu.residency.track_pending_for_test(handle);
            attachment.note_texture_demand(gpu.residency);
            assert_eq!(
                gpu.residency.sweep_demand(handle.slot),
                crate::rendering::texture_streaming::demand::FULL_DETAIL,
            );
            let pose = [Mat4::IDENTITY; 2];
            let carrier_pose = CarrierPose {
                model_pose: &pose,
                transform: Mat4::IDENTITY,
            };
            let binding = ViewBinding::new(MAX_TEXTURES as usize);
            let mut now = Instant::now();
            let steps = TEXTURE_READY_DEADLINE.as_millis() / MAX_WAIT_STEP.as_millis() + 2;
            for _ in 0..steps {
                attachment
                    .show(system, &carrier_pose, gpu.residency, &binding, now)
                    .unwrap();
                now += MAX_WAIT_STEP;
            }
            assert!(system.characters().is_empty());
            let broken = gpu.residency.take_broken();
            assert_eq!(broken.len(), 1);
            assert!(
                matches!(&broken[0], BrokenAsset::AttachmentTexturesOverdue { model, .. }
            if model == path)
            );
            attachment.retire(system, gpu);
            release_observer(gpu, handle);
        });
    }

    #[test]
    fn b_gpu_retirement_releases_exactly_once_in_each_order() {
        for order in 0..6 {
            with_fixture("retirement orders", |system, gpu, carrier, path| {
                let (mut attachment, handle) = texture_backed(carrier, path, gpu);
                let pose = [Mat4::IDENTITY; 2];
                if order != 0 {
                    show(&mut attachment, system, gpu, &pose, Mat4::IDENTITY);
                    assert_eq!(system.characters().len(), 1);
                }
                if (1..=3).contains(&order) || order == 5 {
                    attachment.withdraw(system);
                    if order == 2 {
                        system.apply_pending(gpu);
                    }
                    if order == 3 || order == 5 {
                        show(&mut attachment, system, gpu, &pose, Mat4::IDENTITY);
                        if order == 3 {
                            system.apply_pending(gpu);
                            assert_eq!(system.characters().len(), 1);
                        }
                    }
                }
                attachment.retire(system, gpu);
                system.apply_pending(gpu);
                assert!(system.characters().is_empty(), "order {order}");
                release_observer(gpu, handle);
            });
        }
    }
}
