//! The first-person body: the player skeleton wearing body meshes, posed from outside and drawn
//! where the first-person camera looks from.

use std::f32::consts::FRAC_PI_2;
use std::sync::Arc;

use glam::{Mat4, Quat, Vec3};

use crate::anim::first_person_eye::{CAMERA_BONE, CAMERA_CONTROL_BONE};
use crate::anim::pose::{PoseError, local_to_model};
use crate::anim::skeleton::{JointIndex, Skeleton, Trs};
use crate::bethesda_space::rotation_to_engine;
use crate::rendering::first_person::attachment::CarrierPose;
use crate::rendering::skinning::CharacterSystem;
use crate::rendering::skinning::character::CharacterId;
use crate::rendering::skinning::materials::CharacterGpuContext;
use crate::rendering::skinning::rig::{CreatureLoadError, CreatureRig};

const RIG_NAME: &str = "first-person body";

/// The third-person skeleton, relative to the asset root. It places the body's helper joints that
/// hang below no bone, which the first-person skeleton lacks.
pub const THIRD_PERSON_SKELETON: &str = "meshes/Actors/Character/CharacterAssets/skeleton.glb";

#[derive(Debug, thiserror::Error)]
pub enum BodyError {
    #[error("first-person body: {0}; re-run the installer")]
    Load(#[from] CreatureLoadError),
    #[error("first-person outfit: {0:#}; re-run the installer")]
    Outfit(anyhow::Error),
    #[error("first-person attachment: {0}; re-run the installer")]
    Attachment(CreatureLoadError),
    #[error("the Pip-Boy model has no '{0}' node to show the interface on; re-run the installer")]
    NoPipboyScreen(&'static str),
    #[error("first-person skeleton has no '{CAMERA_BONE}' bone to anchor the body at the eye")]
    NoCameraBone,
    #[error(
        "first-person skeleton has no '{CAMERA_CONTROL_BONE}' bone to key the first-person field of view"
    )]
    NoCameraControlBone,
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

/// Where the view is while it follows the animated `Camera` bone, in engine space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraPose {
    pub eye: Vec3,
    pub forward: Vec3,
    pub up: Vec3,
}

/// The view while it follows the arm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FollowedView {
    pub pose: CameraPose,
    /// The local y translation of the `Camera Control` joint, the channel the clips key the
    /// first-person field of view with (see `pipboy_frame::viewmodel_vertical_fov_degrees`).
    pub camera_control: f32,
}

/// The model-space camera bone a body is anchored by while it leads the view: the animated bone
/// of the frame the leading began, so the view does not jump when it starts.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ViewAnchor(Option<Mat4>);

impl ViewAnchor {
    fn continue_from(&mut self, previous: &Self) {
        *self = *previous;
    }

    /// The bone the body is placed by this frame, given the `animated` one.
    pub(super) fn resolve(&mut self, animated: Mat4, leads_view: bool) -> Mat4 {
        if leads_view {
            *self.0.get_or_insert(animated)
        } else {
            self.0 = None;
            animated
        }
    }
}

/// The body as shown this frame.
#[derive(Clone, Copy, Debug)]
pub struct ShownBody<'a> {
    /// The pose and place attachments follow.
    pub carrier: CarrierPose<'a>,
    /// The view on the animated camera bone, while the body was asked to lead the view.
    pub camera: Option<FollowedView>,
}

/// The first-person body, loaded once and added to a `CharacterSystem` while shown.
pub struct FirstPersonBody {
    rig: Arc<CreatureRig>,
    id: Option<CharacterId>,
    camera: JointIndex,
    camera_control: JointIndex,
    anchor: ViewAnchor,
    local: Vec<Trs>,
    model: Vec<Mat4>,
}

impl FirstPersonBody {
    /// Loads the body meshes (full file paths) onto `skeleton`. Joints the skeleton lacks are merged
    /// in after its own joints, so a pose of the skeleton's joints poses the rig's first joints and
    /// the merged ones keep their rest pose; `reference_skeleton_path` places those that hang below
    /// no bone.
    pub fn load(
        gpu: &mut CharacterGpuContext,
        skeleton: &Skeleton,
        reference_skeleton_path: &str,
        body_paths: &[impl AsRef<str>],
    ) -> Result<Self, BodyError> {
        let rig = Arc::new(CreatureRig::from_paths(
            RIG_NAME,
            skeleton,
            reference_skeleton_path,
            body_paths,
            gpu,
        )?);
        let camera = rig
            .skeleton
            .index_of(CAMERA_BONE)
            .ok_or(BodyError::NoCameraBone)?;
        let camera_control = rig
            .skeleton
            .index_of(CAMERA_CONTROL_BONE)
            .ok_or(BodyError::NoCameraControlBone)?;
        Ok(Self {
            local: rig.skeleton.rest_pose().to_vec(),
            model: rig.rest_model_pose().to_vec(),
            rig,
            id: None,
            camera,
            camera_control,
            anchor: ViewAnchor::default(),
        })
    }

    /// The rig attachments are loaded onto.
    pub fn rig(&self) -> &CreatureRig {
        &self.rig
    }

    /// Shows the body in `local_pose` (the first joints of the rig, the rest at rest), facing and
    /// pitched like the view. Its animated `Camera` bone sits at the eye; while it `leads_view`,
    /// the bone as it was when the leading began sits there instead and the animated bone gives
    /// the view, as the original's camera follows the arm raising the Pip-Boy.
    pub fn show(
        &mut self,
        system: &mut CharacterSystem,
        local_pose: &[Trs],
        view: &BodyView,
        leads_view: bool,
    ) -> Result<ShownBody<'_>, BodyError> {
        let joints = self.local.len();
        if local_pose.len() > joints {
            return Err(BodyError::PoseLength {
                joints,
                got: local_pose.len(),
            });
        }
        self.local[..local_pose.len()].copy_from_slice(local_pose);
        local_to_model(&self.rig.skeleton, &self.local, &mut self.model)?;
        let animated = self.model[usize::from(self.camera)];
        let anchor = self.anchor.resolve(animated, leads_view);
        let transform = view_transform(view, anchor);
        let id = match self.id {
            Some(id) => id,
            None => *self
                .id
                .insert(system.spawn_first_person(Arc::clone(&self.rig), transform)),
        };
        let character = system.character_mut(id).ok_or(BodyError::NotSpawned)?;
        character.set_model_pose(&self.model);
        character.set_transform(transform);
        Ok(ShownBody {
            carrier: CarrierPose {
                model_pose: &self.model,
                transform,
            },
            camera: leads_view.then(|| FollowedView {
                pose: followed_camera(transform, animated, anchor),
                camera_control: self.local[usize::from(self.camera_control)].translation.y,
            }),
        })
    }

    /// Continues the view of `previous` as if it were still shown: a body that replaces one while
    /// the view follows the arm must keep that arm's anchor, or the view jumps.
    pub fn continue_view_of(&mut self, previous: &Self) {
        self.anchor.continue_from(&previous.anchor);
    }

    /// Takes the body out of the character system for good and gives its textures back.
    pub fn retire(mut self, system: &mut CharacterSystem, gpu: &mut CharacterGpuContext) {
        let was_shown = self.id.is_some();
        self.hide(system);
        if !was_shown {
            self.rig.release_textures(gpu);
        }
    }

    /// Takes the body out of the character system until it is shown again.
    pub fn hide(&mut self, system: &mut CharacterSystem) {
        self.anchor = ViewAnchor::default();
        if let Some(id) = self.id.take() {
            system.queue_despawn(id);
        }
    }
}

/// World transform that puts the model-space `camera` joint at the eye: the model faces its -Z
/// axis (the converted forward), turned to the view's yaw and pitched about its own right axis.
pub(super) fn view_transform(view: &BodyView, camera: Mat4) -> Mat4 {
    let facing = rotation_to_engine(0.0, 0.0, view.yaw + FRAC_PI_2);
    Mat4::from_translation(view.eye)
        * Mat4::from_quat(facing * Quat::from_rotation_x(view.pitch))
        * Mat4::from_translation(-camera.w_axis.truncate())
}

/// The view on the model-space `animated` camera joint of a body placed by `transform`: at the
/// joint, turned by as much as the joint turned from `reference`.
pub(super) fn followed_camera(transform: Mat4, animated: Mat4, reference: Mat4) -> CameraPose {
    let (_, animated_rotation, animated_position) = animated.to_scale_rotation_translation();
    let (_, reference_rotation, _) = reference.to_scale_rotation_translation();
    let turn = animated_rotation * reference_rotation.inverse();
    CameraPose {
        eye: transform.transform_point3(animated_position),
        forward: transform.transform_vector3(turn * Vec3::NEG_Z).normalize(),
        up: transform.transform_vector3(turn * Vec3::Y).normalize(),
    }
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

    #[test]
    fn a_new_anchor_takes_the_bone_where_leading_begins_and_keeps_it() {
        let first = Mat4::from_translation(Vec3::new(0.0, 12.0, 0.0));
        let later = Mat4::from_translation(Vec3::new(0.0, 12.5, 0.0));
        let mut anchor = ViewAnchor::default();
        assert_eq!(anchor.resolve(first, true), first);
        assert_eq!(anchor.resolve(later, true), first);
        assert_eq!(anchor.resolve(later, false), later);
        assert_eq!(
            anchor.resolve(later, true),
            later,
            "leading again starts anew"
        );
    }

    #[test]
    fn an_anchor_taken_over_by_a_replacement_keeps_the_view_where_it_was() {
        let first = Mat4::from_translation(Vec3::new(0.0, 12.0, 0.0));
        let later = Mat4::from_translation(Vec3::new(0.0, 12.5, 0.0));
        let mut old = ViewAnchor::default();
        old.resolve(first, true);

        let mut replacement = ViewAnchor::default();
        replacement.continue_from(&old);

        assert_eq!(replacement.resolve(later, true), first);
    }

    fn level_view() -> BodyView {
        BodyView {
            eye: Vec3::new(100.0, 5.0, -40.0),
            yaw: 0.8,
            pitch: 0.0,
        }
    }

    #[test]
    fn a_camera_bone_still_at_its_reference_leaves_the_view_where_it_was() {
        let reference = Mat4::from_rotation_translation(
            Quat::from_rotation_x(-FRAC_PI_2),
            Vec3::new(0.3, 12.0, -0.5),
        );
        let view = BodyView {
            pitch: 0.4,
            ..level_view()
        };
        let camera = followed_camera(view_transform(&view, reference), reference, reference);
        assert!(camera.eye.abs_diff_eq(view.eye, 1e-4), "{}", camera.eye);
        assert!(
            camera
                .forward
                .abs_diff_eq(look_direction(view.yaw, view.pitch), 1e-5),
            "{}",
            camera.forward
        );
    }

    #[test]
    fn the_view_rises_and_turns_with_the_camera_bone() {
        let reference = Mat4::from_translation(Vec3::new(0.0, 12.0, 0.0));
        let turn = 0.3;
        let animated =
            Mat4::from_rotation_translation(Quat::from_rotation_y(turn), Vec3::new(0.0, 12.5, 0.0));
        let view = level_view();
        let camera = followed_camera(view_transform(&view, reference), animated, reference);
        assert!(
            camera.eye.abs_diff_eq(view.eye + Vec3::Y * 0.5, 1e-4),
            "{}",
            camera.eye
        );
        assert!(
            camera
                .forward
                .abs_diff_eq(look_direction(view.yaw - turn, 0.0), 1e-5),
            "{} vs {}",
            camera.forward,
            look_direction(view.yaw - turn, 0.0)
        );
        assert!(camera.up.abs_diff_eq(Vec3::Y, 1e-5), "{}", camera.up);
    }

    #[test]
    fn the_view_turns_by_the_bones_turn_from_a_rotated_reference_not_by_its_whole_rotation() {
        let reference = Mat4::from_rotation_translation(
            Quat::from_rotation_x(-FRAC_PI_2),
            Vec3::new(0.0, 12.0, 0.0),
        );
        let turn = 0.3;
        let animated = Mat4::from_rotation_translation(
            Quat::from_rotation_y(turn) * Quat::from_rotation_x(-FRAC_PI_2),
            Vec3::new(0.0, 12.0, 0.0),
        );
        let view = level_view();
        let camera = followed_camera(view_transform(&view, reference), animated, reference);
        assert!(camera.eye.abs_diff_eq(view.eye, 1e-4), "{}", camera.eye);
        assert!(
            camera
                .forward
                .abs_diff_eq(look_direction(view.yaw - turn, 0.0), 1e-5),
            "{} vs {}",
            camera.forward,
            look_direction(view.yaw - turn, 0.0)
        );
        assert!(camera.up.abs_diff_eq(Vec3::Y, 1e-5), "{}", camera.up);
    }
}
