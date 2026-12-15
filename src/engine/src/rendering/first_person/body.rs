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
    /// How far the player's stance puts the eye below the standing height, engine units. The
    /// animated camera bone sits that much lower in the stance's clips, which the eye already is.
    pub eye_drop: f32,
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

/// The body as shown this frame.
#[derive(Clone, Copy, Debug)]
pub struct ShownBody<'a> {
    /// The pose and place attachments follow.
    pub carrier: CarrierPose<'a>,
    /// The view on the animated camera bone.
    pub camera: FollowedView,
}

/// The first-person body, loaded once and added to a `CharacterSystem` while shown.
pub struct FirstPersonBody {
    rig: Arc<CreatureRig>,
    id: Option<CharacterId>,
    camera: JointIndex,
    camera_control: JointIndex,
    /// The camera bone's model-space pose in the skeleton's rest pose.
    rest_camera: Mat4,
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
            rest_camera: rig.rest_model_pose()[usize::from(camera)],
            rig,
            id: None,
            camera,
            camera_control,
        })
    }

    /// The rig attachments are loaded onto.
    pub fn rig(&self) -> &CreatureRig {
        &self.rig
    }

    /// Shows the body in `local_pose` (the first joints of the rig, the rest at rest), facing and
    /// pitched like the view. The `Camera` bone at rest sits at the eye and the animated bone
    /// gives the view, as the original's camera follows the arm in every clip (the Pip-Boy's raise,
    /// the draw and the holster, the gaits).
    pub fn show(
        &mut self,
        system: &mut CharacterSystem,
        local_pose: &[Trs],
        view: &BodyView,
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
        let camera_control = self.local[usize::from(self.camera_control)].translation.y;
        let (transform, camera) = followed_view(
            view,
            self.rest_camera,
            self.model[usize::from(self.camera)],
            camera_control,
        );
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
            camera,
        })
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
        if let Some(id) = self.id.take() {
            system.queue_despawn(id);
        }
    }
}

/// Where the stance puts the model-space `rest` camera bone: lowered by `eye_drop`, as the clips'
/// stance offsets lower the animated bone. The view is measured from it.
pub(super) fn stance_camera(rest: Mat4, eye_drop: f32) -> Mat4 {
    Mat4::from_translation(Vec3::NEG_Y * eye_drop) * rest
}

/// The body's transform and the view for `view`, with the `Camera` bone at rest in the player's
/// stance at the eye and the view on the model-space `animated` camera bone.
///
/// The transform is relative to the view's eye (`FollowedView::pose.eye`, which the viewmodel pass
/// takes as its origin), not to the world's: at world coordinates in the thousands of engine units
/// an f32 spaces its values by about 0.001, a pixel or more on a model this close, so the body is
/// placed from the model's own small coordinates and only the eye itself is a world position.
pub(crate) fn followed_view(
    view: &BodyView,
    rest_camera: Mat4,
    animated: Mat4,
    camera_control: f32,
) -> (Mat4, FollowedView) {
    let reference = stance_camera(rest_camera, view.eye_drop);
    let orientation = view_orientation(view);
    let (_, animated_rotation, animated_position) = animated.to_scale_rotation_translation();
    let (_, reference_rotation, reference_position) = reference.to_scale_rotation_translation();
    let turn = orientation * (animated_rotation * reference_rotation.inverse());
    let followed = FollowedView {
        pose: CameraPose {
            eye: view.eye + orientation * (animated_position - reference_position),
            forward: (turn * Vec3::NEG_Z).normalize(),
            up: (turn * Vec3::Y).normalize(),
        },
        camera_control,
    };
    let transform = Mat4::from_quat(orientation) * Mat4::from_translation(-animated_position);
    (transform, followed)
}

/// How the model is turned to face the view: it faces its -Z axis (the converted forward), turned
/// to the view's yaw and pitched about its own right axis.
fn view_orientation(view: &BodyView) -> Quat {
    rotation_to_engine(0.0, 0.0, view.yaw + FRAC_PI_2) * Quat::from_rotation_x(view.pitch)
}

impl CameraPose {
    /// The view of this pose with the eye at the origin, for everything placed relative to `eye`.
    pub fn eye_relative_view(&self) -> Mat4 {
        Mat4::look_to_rh(Vec3::ZERO, self.forward, self.up)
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
                eye_drop: 0.0,
            };
            let (transform, followed) = followed_view(&view, camera, camera, 0.0);
            let eye = transform.transform_point3(camera.w_axis.truncate());
            assert!(
                eye.abs_diff_eq(Vec3::ZERO, 1e-5),
                "{eye}: the joint is the origin"
            );
            assert!(
                followed.pose.eye.abs_diff_eq(view.eye, 1e-4),
                "{} vs {}",
                followed.pose.eye,
                view.eye
            );
            let forward = transform.transform_vector3(Vec3::NEG_Z);
            assert!(
                forward.abs_diff_eq(look_direction(yaw, pitch), 1e-5),
                "{forward} vs {}",
                look_direction(yaw, pitch)
            );
        }
    }

    #[test]
    fn the_body_is_placed_relative_to_the_eye_wherever_in_the_world_the_player_stands() {
        let rest = Mat4::from_translation(Vec3::new(0.3, 12.0, -0.5));
        let animated = Mat4::from_rotation_translation(
            Quat::from_rotation_y(0.2),
            Vec3::new(0.35, 12.4, -0.55),
        );
        let placed_at = |eye: Vec3| {
            let view = BodyView {
                eye,
                ..level_view()
            };
            followed_view(&view, rest, animated, 0.0)
        };
        let (near, near_view) = placed_at(Vec3::new(100.0, 5.0, -40.0));
        for eye in [
            Vec3::new(-8_235.2, 781.7, -8_760.0),
            Vec3::new(131_071.9, 8_192.1, -99_999.7),
        ] {
            let (far, far_view) = placed_at(eye);
            assert_eq!(far, near, "{eye}: the transform holds no world coordinate");
            assert_eq!(
                (far_view.pose.forward, far_view.pose.up),
                (near_view.pose.forward, near_view.pose.up)
            );
        }
    }

    #[test]
    fn the_stance_lowers_the_reference_camera_by_the_eye_drop_and_leaves_its_turn() {
        let rest = Mat4::from_rotation_translation(
            Quat::from_rotation_x(-FRAC_PI_2),
            Vec3::new(0.3, 12.0, -0.5),
        );
        let lowered = stance_camera(rest, 4.0);
        let (_, rotation, position) = lowered.to_scale_rotation_translation();
        assert!(
            position.abs_diff_eq(Vec3::new(0.3, 8.0, -0.5), 1e-5),
            "{position}"
        );
        assert!(rotation.abs_diff_eq(Quat::from_rotation_x(-FRAC_PI_2), 1e-5));
        assert_eq!(stance_camera(rest, 0.0), rest);
    }

    fn level_view() -> BodyView {
        BodyView {
            eye: Vec3::new(100.0, 5.0, -40.0),
            yaw: 0.8,
            pitch: 0.0,
            eye_drop: 0.0,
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
        let camera = followed_view(&view, reference, reference, 0.0).1.pose;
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
        let camera = followed_view(&view, reference, animated, 0.0).1.pose;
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
        let camera = followed_view(&view, reference, animated, 0.0).1.pose;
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

    #[test]
    fn a_moving_camera_bone_moves_the_view_whatever_the_arm_does() {
        let rest = Mat4::from_translation(Vec3::new(0.0, 12.0, 0.0));
        let turn = 0.02;
        let animated =
            Mat4::from_rotation_translation(Quat::from_rotation_x(turn), Vec3::new(0.0, 12.0, 0.0));
        let view = level_view();
        let (_, followed) = followed_view(&view, rest, animated, 0.0);
        assert!(
            followed
                .pose
                .forward
                .abs_diff_eq(look_direction(view.yaw, turn), 1e-5),
            "{} vs {}",
            followed.pose.forward,
            look_direction(view.yaw, turn)
        );
        let (_, resting) = followed_view(&view, rest, rest, 0.0);
        assert!(
            resting
                .pose
                .forward
                .abs_diff_eq(look_direction(view.yaw, 0.0), 1e-5)
        );
    }

    #[test]
    fn a_bone_lowered_by_the_stance_leaves_the_view_at_the_eye() {
        let rest = Mat4::from_translation(Vec3::new(0.0, 12.0, 0.0));
        let sneaking = BodyView {
            eye_drop: 4.0,
            ..level_view()
        };
        let lowered = Mat4::from_translation(Vec3::new(0.0, 8.0, 0.0));
        let (_, followed) = followed_view(&sneaking, rest, lowered, 0.0);
        assert!(
            followed.pose.eye.abs_diff_eq(sneaking.eye, 1e-4),
            "{}",
            followed.pose.eye
        );
    }

    #[test]
    fn a_bone_still_rising_to_the_standing_height_while_the_stance_is_standing_lifts_the_view() {
        let rest = Mat4::from_translation(Vec3::new(0.0, 12.0, 0.0));
        let halfway = Mat4::from_translation(Vec3::new(0.0, 10.0, 0.0));
        let view = level_view();
        let (_, followed) = followed_view(&view, rest, halfway, 0.0);
        assert!(
            followed
                .pose
                .eye
                .abs_diff_eq(view.eye - Vec3::Y * 2.0, 1e-4),
            "{}",
            followed.pose.eye
        );
    }
}
