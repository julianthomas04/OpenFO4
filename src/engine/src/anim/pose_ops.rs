use glam::Quat;

use super::skeleton::Trs;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PoseOpError {
    #[error("pose operands disagree in joint count: {left} vs {right}")]
    LengthMismatch { left: usize, right: usize },
}

fn require_same_len(left: usize, right: usize) -> Result<(), PoseOpError> {
    if left == right {
        Ok(())
    } else {
        Err(PoseOpError::LengthMismatch { left, right })
    }
}

/// Per-joint blend weight in skeleton joint order.
#[derive(Clone, Debug, PartialEq)]
pub struct BoneWeights(Vec<f32>);

impl BoneWeights {
    pub fn new(weights: Vec<f32>) -> Self {
        Self(weights)
    }

    pub fn uniform(joint_count: usize, weight: f32) -> Self {
        Self(vec![weight; joint_count])
    }

    pub fn weights(&self) -> &[f32] {
        &self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

fn blend_joint(a: &Trs, b: &Trs, weight: f32) -> Trs {
    Trs {
        translation: a.translation.lerp(b.translation, weight),
        rotation: slerp_shortest(a.rotation, b.rotation, weight),
        scale: a.scale.lerp(b.scale, weight),
    }
}

fn slerp_shortest(a: Quat, b: Quat, weight: f32) -> Quat {
    let b = if a.dot(b) < 0.0 { -b } else { b };
    a.slerp(b, weight).normalize()
}

/// `dst = lerp(a, b, weight)` per joint; weight is clamped to `[0, 1]`.
pub fn blend(dst: &mut [Trs], a: &[Trs], b: &[Trs], weight: f32) -> Result<(), PoseOpError> {
    require_same_len(dst.len(), a.len())?;
    require_same_len(dst.len(), b.len())?;
    let weight = weight.clamp(0.0, 1.0);
    for ((dst, a), b) in dst.iter_mut().zip(a).zip(b) {
        *dst = blend_joint(a, b, weight);
    }
    Ok(())
}

/// Blends `src` into `dst` per joint with `weight * mask[joint]`.
pub fn blend_masked(
    dst: &mut [Trs],
    src: &[Trs],
    weight: f32,
    mask: &BoneWeights,
) -> Result<(), PoseOpError> {
    require_same_len(dst.len(), src.len())?;
    require_same_len(dst.len(), mask.len())?;
    for ((dst, src), joint_weight) in dst.iter_mut().zip(src).zip(mask.weights()) {
        let joint_weight = (weight * joint_weight).clamp(0.0, 1.0);
        *dst = blend_joint(dst, src, joint_weight);
    }
    Ok(())
}

/// How a delta composes with the pose it is added to; scales multiply component-wise in both.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AdditiveMode {
    /// Havok `ADDITIVE`: the delta applies in the joint's own frame as the transform product
    /// `base * delta`: it turns the joint by `base.rotation * delta.rotation`, and its translation
    /// turns with the base rotation before it adds.
    Local,
    /// Havok `ADDITIVE_DEPRECATED`: the delta applies in the parent's frame as the transform
    /// product `delta * base`: it turns the joint by `delta.rotation * base.rotation`, and it
    /// turns the joint's offset from its parent too before its own translation adds. Also used
    /// for clips whose blend hint is unknown.
    #[default]
    Parent,
}

fn apply_additive_joint(base: &Trs, delta: &Trs, weight: f32, mode: AdditiveMode) -> Trs {
    let turn = Quat::IDENTITY.slerp(delta.rotation, weight);
    let shift = delta.translation * weight;
    // `Local` turns the shift with the base: the first-person turn and pitch clips move the
    // 10mm and the hunting rifle in vanilla's directions only then, while adding it unturned
    // reproduces OpenFO4's own trace (`self-animation_turn-reading-2.md`, 3.2). Whether the base
    // scale also scales the shift is not measured. `Parent` turns the base's offset: in the
    // install's deprecated clips the shift of every joint of fixed length that the clip turns
    // equals `(1 - turn) * offset`, so the clips store `anim * reference⁻¹`, and adding the shift
    // unturned would stretch those bones (the hunting rifle's jump moves its Camera joint by 1.05).
    let (rotation, translation) = match mode {
        AdditiveMode::Local => (
            base.rotation * turn,
            base.translation + base.rotation * shift,
        ),
        AdditiveMode::Parent => (turn * base.rotation, shift + turn * base.translation),
    };
    Trs {
        translation,
        rotation: rotation.normalize(),
        scale: base.scale * Trs::IDENTITY.scale.lerp(delta.scale, weight),
    }
}

/// Applies `delta` on top of `dst`, scaled by `weight`, in [`AdditiveMode::Parent`] order.
pub fn add_additive(dst: &mut [Trs], delta: &[Trs], weight: f32) -> Result<(), PoseOpError> {
    add_additive_in(dst, delta, weight, AdditiveMode::Parent)
}

/// Applies `delta` on top of `dst`, scaled by `weight`, in `mode` order.
pub fn add_additive_in(
    dst: &mut [Trs],
    delta: &[Trs],
    weight: f32,
    mode: AdditiveMode,
) -> Result<(), PoseOpError> {
    require_same_len(dst.len(), delta.len())?;
    for (dst, delta) in dst.iter_mut().zip(delta) {
        *dst = apply_additive_joint(dst, delta, weight, mode);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crossfade {
    elapsed: f32,
    duration: f32,
}

impl Crossfade {
    pub fn new(duration: f32) -> Self {
        Self {
            elapsed: 0.0,
            duration: duration.max(0.0),
        }
    }

    pub fn advance(&mut self, dt: f32) {
        self.elapsed = (self.elapsed + dt.max(0.0)).min(self.duration);
    }

    /// Linear ramp from 0 to 1; a zero duration is already complete.
    pub fn weight(&self) -> f32 {
        if self.duration <= 0.0 {
            1.0
        } else {
            (self.elapsed / self.duration).clamp(0.0, 1.0)
        }
    }

    pub fn is_complete(&self) -> bool {
        self.weight() >= 1.0
    }
}

/// One shared normalized-phase advance for clips of different length: the
/// blend-weighted mean duration drives the phase, and each clip then plays at
/// `phase * its_duration`. `None` when no clip with positive weight and
/// duration contributes.
pub fn sync_normalized_time_advance(dt: f32, clips: &[(f32, f32)]) -> Option<f32> {
    let (weight_sum, weighted_duration) = clips
        .iter()
        .filter(|(duration, weight)| *duration > 0.0 && *weight > 0.0)
        .fold(
            (0.0_f32, 0.0_f32),
            |(weights, durations), (duration, weight)| {
                (weights + weight, durations + weight * duration)
            },
        );
    if weight_sum <= 0.0 {
        return None;
    }
    Some(dt * weight_sum / weighted_duration)
}

#[cfg(test)]
mod tests {
    use glam::{Mat4, Vec3};

    use super::*;

    const EPS: f32 = 1e-5;

    fn trs(x: f32, angle: f32, scale: f32) -> Trs {
        Trs {
            translation: Vec3::new(x, 0.0, 0.0),
            rotation: Quat::from_rotation_z(angle),
            scale: Vec3::splat(scale),
        }
    }

    fn assert_trs_close(actual: &Trs, expected: &Trs) {
        assert!(
            actual.translation.abs_diff_eq(expected.translation, EPS),
            "translation {actual:?} vs {expected:?}"
        );
        assert!(
            actual.rotation.dot(expected.rotation).abs() > 1.0 - EPS,
            "rotation {actual:?} vs {expected:?}"
        );
        assert!(
            actual.scale.abs_diff_eq(expected.scale, EPS),
            "scale {actual:?} vs {expected:?}"
        );
    }

    fn blended(a: Trs, b: Trs, weight: f32) -> Trs {
        let mut dst = [Trs::IDENTITY];
        blend(&mut dst, &[a], &[b], weight).unwrap();
        dst[0]
    }

    #[test]
    fn blend_endpoints_return_each_input() {
        let a = trs(1.0, 0.2, 1.0);
        let b = trs(5.0, 1.0, 3.0);
        assert_trs_close(&blended(a, b, 0.0), &a);
        assert_trs_close(&blended(a, b, 1.0), &b);
    }

    #[test]
    fn blend_half_is_the_midpoint() {
        let result = blended(trs(0.0, 0.0, 1.0), trs(4.0, 1.0, 3.0), 0.5);
        assert_trs_close(&result, &trs(2.0, 0.5, 2.0));
    }

    #[test]
    fn blend_clamps_out_of_range_weight() {
        let a = trs(1.0, 0.0, 1.0);
        let b = trs(5.0, 0.0, 1.0);
        assert_trs_close(&blended(a, b, 2.0), &b);
        assert_trs_close(&blended(a, b, -1.0), &a);
    }

    #[test]
    fn blend_takes_the_short_way_when_quaternions_are_in_opposite_hemispheres() {
        let a = trs(0.0, 0.2, 1.0);
        let mut b = trs(0.0, 0.4, 1.0);
        b.rotation = -b.rotation;
        let result = blended(a, b, 0.5);
        assert_trs_close(&result, &trs(0.0, 0.3, 1.0));
        assert!((result.rotation.length() - 1.0).abs() < EPS);
    }

    #[test]
    fn blend_rejects_mismatched_lengths() {
        let mut dst = [Trs::IDENTITY; 2];
        let err = blend(&mut dst, &[Trs::IDENTITY; 2], &[Trs::IDENTITY; 3], 0.5).unwrap_err();
        assert_eq!(err, PoseOpError::LengthMismatch { left: 2, right: 3 });
    }

    #[test]
    fn blend_masked_applies_each_joint_weight() {
        let mut dst = [trs(0.0, 0.0, 1.0); 3];
        let src = [trs(10.0, 0.0, 1.0); 3];
        let mask = BoneWeights::new(vec![0.0, 1.0, 0.5]);
        blend_masked(&mut dst, &src, 1.0, &mask).unwrap();
        assert_trs_close(&dst[0], &trs(0.0, 0.0, 1.0));
        assert_trs_close(&dst[1], &trs(10.0, 0.0, 1.0));
        assert_trs_close(&dst[2], &trs(5.0, 0.0, 1.0));
    }

    #[test]
    fn blend_masked_scales_the_mask_by_the_overall_weight() {
        let mut dst = [trs(0.0, 0.0, 1.0)];
        blend_masked(
            &mut dst,
            &[trs(10.0, 0.0, 1.0)],
            0.5,
            &BoneWeights::uniform(1, 1.0),
        )
        .unwrap();
        assert_trs_close(&dst[0], &trs(5.0, 0.0, 1.0));
    }

    #[test]
    fn blend_masked_rejects_a_mask_of_the_wrong_length() {
        let mut dst = [Trs::IDENTITY; 2];
        let err = blend_masked(
            &mut dst,
            &[Trs::IDENTITY; 2],
            1.0,
            &BoneWeights::uniform(1, 1.0),
        )
        .unwrap_err();
        assert_eq!(err, PoseOpError::LengthMismatch { left: 2, right: 1 });
    }

    #[test]
    fn additive_identity_delta_leaves_the_base_unchanged() {
        let base = trs(3.0, 0.7, 2.0);
        let mut dst = [base];
        add_additive(&mut dst, &[Trs::IDENTITY], 1.0).unwrap();
        assert_trs_close(&dst[0], &base);
    }

    #[test]
    fn additive_zero_weight_leaves_the_base_unchanged() {
        let base = trs(3.0, 0.7, 2.0);
        let mut dst = [base];
        add_additive(&mut dst, &[trs(9.0, 1.5, 4.0)], 0.0).unwrap();
        assert_trs_close(&dst[0], &base);
    }

    #[test]
    fn additive_full_weight_composes_delta_onto_base() {
        let mut dst = [trs(1.0, 0.5, 2.0)];
        add_additive(&mut dst, &[trs(2.0, 0.25, 3.0)], 1.0).unwrap();
        assert_trs_close(
            &dst[0],
            &Trs {
                translation: Vec3::new(2.0 + 0.25_f32.cos(), 0.25_f32.sin(), 0.0),
                ..trs(0.0, 0.75, 6.0)
            },
        );
    }

    #[test]
    fn additive_half_weight_applies_half_the_delta() {
        let mut dst = [trs(1.0, 0.0, 1.0)];
        add_additive(&mut dst, &[trs(2.0, 0.5, 3.0)], 0.5).unwrap();
        assert_trs_close(
            &dst[0],
            &Trs {
                translation: Vec3::new(1.0 + 0.25_f32.cos(), 0.25_f32.sin(), 0.0),
                ..trs(0.0, 0.25, 2.0)
            },
        );
    }

    /// Rotations about different axes, so the composition order shows.
    fn turned(axis: Vec3, angle: f32) -> Trs {
        Trs {
            rotation: Quat::from_axis_angle(axis, angle),
            ..Trs::IDENTITY
        }
    }

    #[test]
    fn local_additive_turns_the_joint_in_its_own_frame() {
        let base = turned(Vec3::X, std::f32::consts::FRAC_PI_2);
        let delta = turned(Vec3::Z, std::f32::consts::FRAC_PI_2);
        let mut dst = [base];
        add_additive_in(&mut dst, &[delta], 1.0, AdditiveMode::Local).unwrap();
        let expected = Trs {
            rotation: base.rotation * delta.rotation,
            ..Trs::IDENTITY
        };
        assert_trs_close(&dst[0], &expected);
        assert!(dst[0].rotation.dot(delta.rotation * base.rotation).abs() < 1.0 - EPS);
    }

    #[test]
    fn parent_additive_turns_the_joint_in_its_parents_frame() {
        let base = turned(Vec3::X, std::f32::consts::FRAC_PI_2);
        let delta = turned(Vec3::Z, std::f32::consts::FRAC_PI_2);
        let mut dst = [base];
        add_additive(&mut dst, &[delta], 1.0).unwrap();
        let expected = Trs {
            rotation: delta.rotation * base.rotation,
            ..Trs::IDENTITY
        };
        assert_trs_close(&dst[0], &expected);
        assert!(dst[0].rotation.dot(base.rotation * delta.rotation).abs() < 1.0 - EPS);
    }

    #[test]
    fn half_weight_turns_half_way_in_either_mode() {
        let base = turned(Vec3::X, std::f32::consts::FRAC_PI_2);
        let delta = turned(Vec3::Z, std::f32::consts::FRAC_PI_2);
        let half = Quat::from_axis_angle(Vec3::Z, std::f32::consts::FRAC_PI_4);
        let mut local = [base];
        add_additive_in(&mut local, &[delta], 0.5, AdditiveMode::Local).unwrap();
        assert_trs_close(
            &local[0],
            &Trs {
                rotation: base.rotation * half,
                ..Trs::IDENTITY
            },
        );
        let mut parent = [base];
        add_additive_in(&mut parent, &[delta], 0.5, AdditiveMode::Parent).unwrap();
        assert_trs_close(
            &parent[0],
            &Trs {
                rotation: half * base.rotation,
                ..Trs::IDENTITY
            },
        );
    }

    /// A joint turned 90 degrees about z, away from the origin, so a delta's shift shows whether
    /// it turns with the joint.
    fn turned_base() -> Trs {
        Trs {
            translation: Vec3::new(2.0, 3.0, 0.0),
            ..turned(Vec3::Z, std::f32::consts::FRAC_PI_2)
        }
    }

    fn shifted_by_x(x: f32) -> Trs {
        Trs {
            translation: Vec3::new(x, 0.0, 0.0),
            ..Trs::IDENTITY
        }
    }

    #[test]
    fn a_local_delta_shift_turns_with_the_joint() {
        let base = turned_base();
        let mut dst = [base];
        add_additive_in(&mut dst, &[shifted_by_x(1.0)], 0.5, AdditiveMode::Local).unwrap();
        assert_trs_close(
            &dst[0],
            &Trs {
                translation: base.translation + Vec3::new(0.0, 0.5, 0.0),
                ..base
            },
        );
    }

    #[test]
    fn a_parent_delta_shift_adds_unturned() {
        let base = turned_base();
        let mut dst = [base];
        add_additive_in(&mut dst, &[shifted_by_x(1.0)], 0.5, AdditiveMode::Parent).unwrap();
        assert_trs_close(
            &dst[0],
            &Trs {
                translation: base.translation + Vec3::new(0.5, 0.0, 0.0),
                ..base
            },
        );
    }

    #[test]
    fn a_local_delta_is_the_transform_product_of_base_and_delta() {
        let base = turned_base();
        let delta = Trs {
            translation: Vec3::new(1.0, -2.0, 0.5),
            rotation: Quat::from_axis_angle(Vec3::X, 0.4),
            scale: Vec3::ONE,
        };
        let mut dst = [base];
        add_additive_in(&mut dst, &[delta], 1.0, AdditiveMode::Local).unwrap();
        let (scale, rotation, translation) =
            (matrix(&base) * matrix(&delta)).to_scale_rotation_translation();
        assert_trs_close(
            &dst[0],
            &Trs {
                translation,
                rotation,
                scale,
            },
        );
    }

    fn matrix(trs: &Trs) -> Mat4 {
        Mat4::from_scale_rotation_translation(trs.scale, trs.rotation, trs.translation)
    }

    /// An `ADDITIVE_DEPRECATED` clip stores `anim * reference⁻¹`; added onto the reference at full
    /// weight it gives the animated joint back, its offset from the parent turned with it.
    #[test]
    fn a_parent_delta_added_onto_its_reference_restores_the_animated_joint() {
        let reference = turned_base();
        let animated = Trs {
            translation: Vec3::new(1.5, 3.5, 0.25),
            rotation: Quat::from_axis_angle(Vec3::X, 0.4) * reference.rotation,
            scale: Vec3::ONE,
        };
        let (scale, rotation, translation) =
            (matrix(&animated) * matrix(&reference).inverse()).to_scale_rotation_translation();
        let delta = Trs {
            translation,
            rotation,
            scale,
        };
        let mut dst = [reference];
        add_additive_in(&mut dst, &[delta], 1.0, AdditiveMode::Parent).unwrap();
        assert_trs_close(&dst[0], &animated);
    }

    #[test]
    fn crossfade_weight_ramps_linearly_and_stays_in_bounds() {
        let mut fade = Crossfade::new(2.0);
        assert_eq!(fade.weight(), 0.0);
        fade.advance(0.5);
        assert!((fade.weight() - 0.25).abs() < EPS);
        fade.advance(100.0);
        assert_eq!(fade.weight(), 1.0);
        assert!(fade.is_complete());
    }

    #[test]
    fn crossfade_ignores_negative_dt() {
        let mut fade = Crossfade::new(1.0);
        fade.advance(0.5);
        fade.advance(-10.0);
        assert!((fade.weight() - 0.5).abs() < EPS);
    }

    #[test]
    fn crossfade_zero_duration_is_complete_immediately() {
        let fade = Crossfade::new(0.0);
        assert_eq!(fade.weight(), 1.0);
        assert!(fade.is_complete());
    }

    #[test]
    fn sync_keeps_cycles_of_different_length_in_phase() {
        let clips = [(1.0, 0.25), (3.0, 0.75)];
        let mut phase = 0.0;
        for _ in 0..40 {
            phase += sync_normalized_time_advance(0.1, &clips).unwrap();
        }
        let times = clips.map(|(duration, _)| phase * duration);
        assert!((times[0] / clips[0].0 - times[1] / clips[1].0).abs() < EPS);
        let expected_phase = 4.0 / (0.25 * 1.0 + 0.75 * 3.0);
        assert!((phase - expected_phase).abs() < 1e-3);
    }

    #[test]
    fn sync_with_a_single_full_weight_clip_matches_its_own_rate() {
        let advance = sync_normalized_time_advance(0.5, &[(2.0, 1.0)]).unwrap();
        assert!((advance - 0.25).abs() < EPS);
    }

    #[test]
    fn sync_ignores_zero_weight_clips() {
        let advance = sync_normalized_time_advance(0.5, &[(2.0, 1.0), (100.0, 0.0)]).unwrap();
        assert!((advance - 0.25).abs() < EPS);
    }

    #[test]
    fn sync_without_contributing_clips_is_none() {
        assert_eq!(sync_normalized_time_advance(0.5, &[]), None);
        assert_eq!(sync_normalized_time_advance(0.5, &[(2.0, 0.0)]), None);
        assert_eq!(sync_normalized_time_advance(0.5, &[(0.0, 1.0)]), None);
    }
}
