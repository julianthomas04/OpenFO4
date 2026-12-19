//! Pose buffers with per-joint coverage: how much of each joint the generator actually animates.
//! A clip that lacks a joint's track covers it with 0, so blends fill it from the other inputs.

use crate::anim::pose_ops::{AdditiveMode, BoneWeights, PoseOpError, add_additive_in, blend};
use crate::anim::skeleton::Trs;

#[derive(Clone, Debug)]
pub(in crate::anim::behavior) struct PoseBuf {
    pub local: Vec<Trs>,
    pub coverage: Vec<f32>,
    /// `Some` when `local` holds deltas to apply on top of another pose, in that order.
    pub additive: Option<AdditiveMode>,
}

impl PoseBuf {
    fn new(rest: &[Trs]) -> Self {
        Self {
            local: rest.to_vec(),
            coverage: vec![0.0; rest.len()],
            additive: None,
        }
    }

    /// The reference pose, covering nothing.
    pub fn reset(&mut self, rest: &[Trs]) {
        self.local.copy_from_slice(rest);
        self.coverage.fill(0.0);
        self.additive = None;
    }

    /// The reference pose as a generator's full output.
    pub fn reference(&mut self, rest: &[Trs]) {
        self.reset(rest);
        self.coverage.fill(1.0);
    }

    /// An empty delta: identity transforms, covering nothing.
    pub fn identity_delta(&mut self, mode: AdditiveMode) {
        self.local.fill(Trs::IDENTITY);
        self.coverage.fill(0.0);
        self.additive = Some(mode);
    }

    /// Applies the deltas of `delta` on top of this pose, per joint scaled by `weight`, the delta's
    /// coverage and `mask`, in the delta's order.
    pub fn apply_additive(
        &mut self,
        delta: &PoseBuf,
        weight: f32,
        mask: Option<&BoneWeights>,
    ) -> Result<(), PoseOpError> {
        let mode = delta.additive.unwrap_or_default();
        for (joint, (local, change)) in self.local.iter_mut().zip(&delta.local).enumerate() {
            let joint_weight = weight * delta.coverage[joint] * mask_weight(mask, joint);
            if joint_weight > 0.0 {
                add_additive_in(
                    std::slice::from_mut(local),
                    std::slice::from_ref(change),
                    joint_weight,
                    mode,
                )?;
            }
        }
        Ok(())
    }

    /// Layers `delta` onto this delta like [`Self::apply_additive`] and marks the joints it moved
    /// as covered, so the result applies in full where any layer reached.
    pub fn layer_additive(
        &mut self,
        delta: &PoseBuf,
        weight: f32,
        mask: Option<&BoneWeights>,
    ) -> Result<(), PoseOpError> {
        self.apply_additive(delta, weight, mask)?;
        for (joint, coverage) in self.coverage.iter_mut().enumerate() {
            if weight * delta.coverage[joint] * mask_weight(mask, joint) > 0.0 {
                *coverage = 1.0;
            }
        }
        Ok(())
    }

    /// Turns a delta into a pose by applying it to the reference pose; a pose stays as it is.
    pub fn resolve_additive(&mut self, rest: &[Trs]) -> Result<(), PoseOpError> {
        let Some(mode) = self.additive.take() else {
            return Ok(());
        };
        for ((local, base), &covered) in self.local.iter_mut().zip(rest).zip(&self.coverage) {
            let delta = std::mem::replace(local, *base);
            if covered > 0.0 {
                add_additive_in(std::slice::from_mut(local), &[delta], covered, mode)?;
            }
        }
        Ok(())
    }

    /// Adds `src` with `weight` (scaled per joint by `mask` and by `src`'s coverage) to a weighted
    /// average: `self.coverage` accumulates the weight each joint received so far.
    pub fn accumulate(
        &mut self,
        src: &PoseBuf,
        weight: f32,
        mask: Option<&BoneWeights>,
    ) -> Result<(), PoseOpError> {
        self.require_same_shape(src)?;
        for joint in 0..self.local.len() {
            let added = weight * src.coverage[joint] * mask_weight(mask, joint);
            if added <= 0.0 {
                continue;
            }
            self.coverage[joint] += added;
            blend_joint(
                &mut self.local[joint],
                &src.local[joint],
                added / self.coverage[joint],
            )?;
        }
        Ok(())
    }

    /// Completes a transition's cross-fade of full poses accumulated with [`Self::accumulate`]: a
    /// joint that only some sides animate takes the reference pose for the share of the sides
    /// that do not, so it fades in and out with the sides that animate it instead of following
    /// them at full weight. Joints no side animates stay uncovered. A delta is left as it is:
    /// its coverage already scales it, so an unanimated side counts as no change.
    pub fn fill_unanimated_share(
        &mut self,
        animating: &AnimatingWeights,
        rest: &[Trs],
    ) -> Result<(), PoseOpError> {
        if self.additive.is_some() {
            return Ok(());
        }
        for (joint, share) in animating.shares().enumerate() {
            if share <= 0.0 || share >= 1.0 {
                continue;
            }
            let animated = self.local[joint];
            self.local[joint] = rest[joint];
            blend_joint(&mut self.local[joint], &animated, share)?;
            self.coverage[joint] += (1.0 - share) * animating.total;
        }
        Ok(())
    }

    /// Replaces the joints `mask` selects with `src`, keeping the rest.
    pub fn overlay(&mut self, src: &PoseBuf, mask: &BoneWeights) -> Result<(), PoseOpError> {
        self.require_same_shape(src)?;
        for joint in 0..self.local.len() {
            let fraction = (src.coverage[joint] * mask_weight(Some(mask), joint)).clamp(0.0, 1.0);
            if fraction <= 0.0 {
                continue;
            }
            self.coverage[joint] += (1.0 - self.coverage[joint]) * fraction;
            blend_joint(&mut self.local[joint], &src.local[joint], fraction)?;
        }
        Ok(())
    }
}

impl PoseBuf {
    /// Both buffers hold the same number of joints, with a coverage entry for each.
    fn require_same_shape(&self, src: &PoseBuf) -> Result<(), PoseOpError> {
        for (left, right) in [
            (self.local.len(), src.local.len()),
            (self.local.len(), self.coverage.len()),
            (self.local.len(), src.coverage.len()),
        ] {
            if left != right {
                return Err(PoseOpError::LengthMismatch { left, right });
            }
        }
        Ok(())
    }
}

fn mask_weight(mask: Option<&BoneWeights>, joint: usize) -> f32 {
    mask.map_or(1.0, |mask| {
        mask.weights().get(joint).copied().unwrap_or(0.0)
    })
}

/// Moves `joint` the `fraction` of the way to `target`.
fn blend_joint(joint: &mut Trs, target: &Trs, fraction: f32) -> Result<(), PoseOpError> {
    let current = *joint;
    blend(
        std::slice::from_mut(joint),
        &[current],
        std::slice::from_ref(target),
        fraction,
    )
}

/// Per joint, the share of a cross-fade's weight held by the sides that animate it at all. A side
/// animates a joint at any coverage above 0: coverage below 1 comes from blender children and
/// their masks, which choose the joints a child animates, so the side still owns those joints.
#[derive(Debug)]
pub(in crate::anim::behavior) struct AnimatingWeights {
    per_joint: Vec<f32>,
    total: f32,
}

impl AnimatingWeights {
    pub fn new(joints: usize) -> Self {
        Self {
            per_joint: vec![0.0; joints],
            total: 0.0,
        }
    }

    pub fn add(&mut self, side: &PoseBuf, weight: f32) {
        self.total += weight;
        for (animating, &coverage) in self.per_joint.iter_mut().zip(&side.coverage) {
            if coverage > 0.0 {
                *animating += weight;
            }
        }
    }

    /// The share of the sides added so far that animate each joint.
    fn shares(&self) -> impl Iterator<Item = f32> + '_ {
        self.per_joint.iter().map(|&animating| {
            if self.total > 0.0 {
                animating / self.total
            } else {
                0.0
            }
        })
    }
}

/// Reuses pose buffers across the recursive pose build.
#[derive(Debug, Default)]
pub(in crate::anim::behavior) struct PosePool {
    free: Vec<PoseBuf>,
}

impl PosePool {
    pub fn take(&mut self, rest: &[Trs]) -> PoseBuf {
        match self.free.pop() {
            Some(mut buf) => {
                buf.reset(rest);
                buf
            }
            None => PoseBuf::new(rest),
        }
    }

    pub fn give(&mut self, buf: PoseBuf) {
        self.free.push(buf);
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use super::*;

    fn at(x: f32) -> Trs {
        Trs {
            translation: Vec3::new(x, 0.0, 0.0),
            ..Trs::IDENTITY
        }
    }

    fn pose(xs: &[f32], coverage: &[f32]) -> PoseBuf {
        PoseBuf {
            local: xs.iter().map(|&x| at(x)).collect(),
            coverage: coverage.to_vec(),
            additive: None,
        }
    }

    fn xs(buf: &PoseBuf) -> Vec<f32> {
        buf.local.iter().map(|trs| trs.translation.x).collect()
    }

    #[test]
    fn accumulate_is_a_weighted_average_of_covered_joints() {
        let mut acc = pose(&[0.0, 0.0], &[0.0, 0.0]);
        acc.accumulate(&pose(&[4.0, 4.0], &[1.0, 1.0]), 0.25, None)
            .unwrap();
        acc.accumulate(&pose(&[8.0, 8.0], &[1.0, 0.0]), 0.75, None)
            .unwrap();
        let result = xs(&acc);
        assert!((result[0] - 7.0).abs() < 1e-5, "{result:?}");
        assert!(
            (result[1] - 4.0).abs() < 1e-5,
            "uncovered joint keeps the covering input"
        );
        assert_eq!(acc.coverage, [1.0, 0.25]);
    }

    /// The cross-fade the state machines and the swap build: the sides added with their weights,
    /// then the joints only some of them animate filled from the reference pose.
    fn crossfade(sides: &[(&PoseBuf, f32)], rest: &[Trs]) -> PoseBuf {
        let mut out = PoseBuf::new(rest);
        let mut animating = AnimatingWeights::new(rest.len());
        for &(side, weight) in sides {
            animating.add(side, weight);
            out.accumulate(side, weight, None).unwrap();
        }
        out.fill_unanimated_share(&animating, rest).unwrap();
        out
    }

    #[test]
    fn a_joint_only_some_sides_animate_takes_the_reference_pose_for_the_share_of_the_others() {
        let rest = [at(0.0), at(0.0)];
        let both = pose(&[8.0, 8.0], &[1.0, 1.0]);
        let one_joint = pose(&[4.0, 4.0], &[1.0, 0.0]);
        let result = crossfade(&[(&both, 0.25), (&one_joint, 0.75)], &rest);
        assert_eq!(xs(&result), [5.0, 2.0]);
        assert_eq!(
            result.coverage,
            [1.0, 1.0],
            "the reference pose covers its share"
        );
    }

    #[test]
    fn a_joint_no_side_animates_stays_uncovered() {
        let rest = [at(-5.0), at(-5.0)];
        let one_joint = pose(&[4.0, 4.0], &[1.0, 0.0]);
        let result = crossfade(&[(&one_joint, 0.4), (&one_joint, 0.6)], &rest);
        assert_eq!(xs(&result), [4.0, -5.0]);
        assert_eq!(result.coverage, [1.0, 0.0]);
    }

    #[test]
    fn a_cross_fade_of_no_sides_leaves_the_reference_pose() {
        let rest = [at(-5.0), at(-5.0)];
        let result = crossfade(&[], &rest);
        assert_eq!(xs(&result), [-5.0, -5.0]);
        assert_eq!(result.coverage, [0.0, 0.0]);
    }

    #[test]
    fn a_delta_is_left_as_it_is_by_the_fill() {
        let rest = [at(-5.0), at(-5.0)];
        let mut out = PoseBuf::new(&rest);
        out.identity_delta(AdditiveMode::Local);
        let mut animating = AnimatingWeights::new(2);
        animating.add(&pose(&[1.0, 1.0], &[1.0, 1.0]), 0.5);
        animating.add(&pose(&[1.0, 1.0], &[1.0, 0.0]), 0.5);
        out.fill_unanimated_share(&animating, &rest).unwrap();
        assert_eq!(xs(&out), [0.0, 0.0]);
        assert_eq!(out.coverage, [0.0, 0.0]);
    }

    #[test]
    fn accumulate_scales_by_the_mask() {
        let mut acc = pose(&[0.0, 0.0], &[0.0, 0.0]);
        acc.accumulate(&pose(&[2.0, 2.0], &[1.0, 1.0]), 0.5, None)
            .unwrap();
        let mask = BoneWeights::new(vec![1.0, 0.0]);
        acc.accumulate(&pose(&[6.0, 6.0], &[1.0, 1.0]), 0.5, Some(&mask))
            .unwrap();
        let result = xs(&acc);
        assert!((result[0] - 4.0).abs() < 1e-5);
        assert!((result[1] - 2.0).abs() < 1e-5);
    }

    #[test]
    fn a_delta_resolves_onto_the_reference_pose_where_it_is_covered() {
        let mut delta = pose(&[2.0, 2.0], &[1.0, 0.0]);
        delta.additive = Some(AdditiveMode::Parent);
        delta.resolve_additive(&[at(1.0), at(1.0)]).unwrap();
        assert_eq!(xs(&delta), [3.0, 1.0]);
        assert_eq!(delta.additive, None);
    }

    #[test]
    fn apply_additive_scales_the_delta_per_joint() {
        let mut base = pose(&[1.0, 1.0], &[1.0, 1.0]);
        let delta = pose(&[4.0, 4.0], &[1.0, 1.0]);
        base.apply_additive(&delta, 0.5, Some(&BoneWeights::new(vec![1.0, 0.0])))
            .unwrap();
        assert_eq!(xs(&base), [3.0, 1.0]);
    }

    #[test]
    fn layering_deltas_marks_the_joints_they_reached_as_covered() {
        let mut layers = pose(&[0.0, 0.0, 0.0], &[0.0, 0.0, 0.0]);
        layers.additive = Some(AdditiveMode::Parent);
        let delta = pose(&[2.0, 2.0, 2.0], &[1.0, 1.0, 0.0]);

        layers
            .layer_additive(&delta, 0.5, Some(&BoneWeights::new(vec![1.0, 0.0, 1.0])))
            .unwrap();

        assert_eq!(xs(&layers), [1.0, 0.0, 0.0]);
        assert_eq!(layers.coverage, [1.0, 0.0, 0.0]);
    }

    fn turned_and_shifted(axis: Vec3, angle: f32, translation: Vec3) -> Trs {
        Trs {
            translation,
            rotation: glam::Quat::from_axis_angle(axis, angle),
            ..Trs::IDENTITY
        }
    }

    fn one_joint(trs: Trs, additive: Option<AdditiveMode>) -> PoseBuf {
        PoseBuf {
            local: vec![trs],
            coverage: vec![1.0],
            additive,
        }
    }

    /// Two deltas layered into one and then resolved land where applying them one after the
    /// other does, with a turned reference and turned, shifted deltas, so the layered shifts
    /// turn exactly as the applied ones do in either order.
    #[test]
    fn layered_deltas_resolve_where_applying_them_in_turn_lands() {
        let rest = turned_and_shifted(Vec3::Z, 1.2, Vec3::new(2.0, 3.0, -1.0));
        let first = turned_and_shifted(Vec3::X, 0.7, Vec3::new(1.0, 0.0, 0.5));
        let second = turned_and_shifted(Vec3::Y, -0.4, Vec3::new(0.0, -2.0, 1.0));
        for mode in [AdditiveMode::Local, AdditiveMode::Parent] {
            let (first, second) = (one_joint(first, Some(mode)), one_joint(second, Some(mode)));
            let mut layers = one_joint(Trs::IDENTITY, None);
            layers.identity_delta(mode);
            layers.layer_additive(&first, 0.6, None).unwrap();
            layers.layer_additive(&second, 0.3, None).unwrap();
            layers.resolve_additive(&[rest]).unwrap();

            let mut in_turn = one_joint(rest, None);
            in_turn.apply_additive(&first, 0.6, None).unwrap();
            in_turn.apply_additive(&second, 0.3, None).unwrap();

            let (layered, applied) = (layers.local[0], in_turn.local[0]);
            assert!(
                layered.translation.abs_diff_eq(applied.translation, 1e-5),
                "{mode:?}: {layered:?} vs {applied:?}"
            );
            assert!(
                layered.rotation.dot(applied.rotation).abs() > 1.0 - 1e-5,
                "{mode:?}: {layered:?} vs {applied:?}"
            );
        }
    }

    #[test]
    fn blending_buffers_of_different_shapes_is_an_error_not_a_panic() {
        let mut acc = pose(&[0.0, 0.0], &[0.0, 0.0]);
        let short = pose(&[1.0], &[1.0]);
        assert_eq!(
            acc.accumulate(&short, 1.0, None),
            Err(PoseOpError::LengthMismatch { left: 2, right: 1 })
        );
        let mut torn = pose(&[1.0, 1.0], &[1.0]);
        assert!(
            acc.overlay(&torn, &BoneWeights::new(vec![1.0, 1.0]))
                .is_err()
        );
        torn.coverage.push(1.0);
        assert_eq!(
            acc.overlay(&torn, &BoneWeights::new(vec![1.0, 1.0])),
            Ok(())
        );
    }

    #[test]
    fn overlay_replaces_only_masked_joints() {
        let mut acc = pose(&[1.0, 1.0], &[1.0, 1.0]);
        acc.overlay(
            &pose(&[9.0, 9.0], &[1.0, 1.0]),
            &BoneWeights::new(vec![0.0, 1.0]),
        )
        .unwrap();
        assert_eq!(xs(&acc), [1.0, 9.0]);
    }
}
