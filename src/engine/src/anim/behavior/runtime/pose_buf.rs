//! Pose buffers with per-joint coverage: how much of each joint the generator actually animates.
//! A clip that lacks a joint's track covers it with 0, so blends fill it from the other inputs.

use crate::anim::pose_ops::{BoneWeights, PoseOpError, add_additive, blend_masked};
use crate::anim::skeleton::Trs;

#[derive(Clone, Debug)]
pub(in crate::anim::behavior) struct PoseBuf {
    pub local: Vec<Trs>,
    pub coverage: Vec<f32>,
    /// `local` holds deltas from an additive clip, to apply on top of another pose.
    pub additive: bool,
}

impl PoseBuf {
    fn new(rest: &[Trs]) -> Self {
        Self {
            local: rest.to_vec(),
            coverage: vec![0.0; rest.len()],
            additive: false,
        }
    }

    /// The reference pose, covering nothing.
    pub fn reset(&mut self, rest: &[Trs]) {
        self.local.copy_from_slice(rest);
        self.coverage.fill(0.0);
        self.additive = false;
    }

    /// The reference pose as a generator's full output.
    pub fn reference(&mut self, rest: &[Trs]) {
        self.reset(rest);
        self.coverage.fill(1.0);
    }

    /// An empty delta: identity transforms, covering nothing.
    pub fn identity_delta(&mut self) {
        self.local.fill(Trs::IDENTITY);
        self.coverage.fill(0.0);
        self.additive = true;
    }

    /// Applies the deltas of `delta` on top of this pose, per joint scaled by `weight`, the delta's
    /// coverage and `mask`.
    pub fn apply_additive(
        &mut self,
        delta: &PoseBuf,
        weight: f32,
        mask: Option<&BoneWeights>,
    ) -> Result<(), PoseOpError> {
        for (joint, (local, change)) in self.local.iter_mut().zip(&delta.local).enumerate() {
            let mask = mask.map_or(1.0, |mask| {
                mask.weights().get(joint).copied().unwrap_or(0.0)
            });
            let joint_weight = weight * delta.coverage[joint] * mask;
            if joint_weight > 0.0 {
                add_additive(
                    std::slice::from_mut(local),
                    std::slice::from_ref(change),
                    joint_weight,
                )?;
            }
        }
        Ok(())
    }

    /// Turns a delta into a pose by applying it to the reference pose; a pose stays as it is.
    pub fn resolve_additive(&mut self, rest: &[Trs]) -> Result<(), PoseOpError> {
        if !self.additive {
            return Ok(());
        }
        let delta = PoseBuf {
            local: std::mem::replace(&mut self.local, rest.to_vec()),
            coverage: self.coverage.clone(),
            additive: true,
        };
        self.additive = false;
        self.apply_additive(&delta, 1.0, None)
    }

    /// Adds `src` with `weight` (scaled per joint by `mask` and by `src`'s coverage) to a weighted
    /// average: `self.coverage` accumulates the weight each joint received so far.
    pub fn accumulate(
        &mut self,
        src: &PoseBuf,
        weight: f32,
        mask: Option<&BoneWeights>,
    ) -> Result<(), PoseOpError> {
        let fractions = self
            .coverage
            .iter_mut()
            .zip(&src.coverage)
            .enumerate()
            .map(|(joint, (total, covered))| {
                let mask = mask.map_or(1.0, |mask| {
                    mask.weights().get(joint).copied().unwrap_or(0.0)
                });
                let added = weight * covered * mask;
                if added <= 0.0 {
                    return 0.0;
                }
                *total += added;
                added / *total
            })
            .collect();
        blend_masked(
            &mut self.local,
            &src.local,
            1.0,
            &BoneWeights::new(fractions),
        )
    }

    /// Replaces the joints `mask` selects with `src`, keeping the rest.
    pub fn overlay(&mut self, src: &PoseBuf, mask: &BoneWeights) -> Result<(), PoseOpError> {
        let fractions = self
            .coverage
            .iter_mut()
            .zip(&src.coverage)
            .enumerate()
            .map(|(joint, (total, covered))| {
                let fraction =
                    (covered * mask.weights().get(joint).copied().unwrap_or(0.0)).clamp(0.0, 1.0);
                *total += (1.0 - *total) * fraction;
                fraction
            })
            .collect();
        blend_masked(
            &mut self.local,
            &src.local,
            1.0,
            &BoneWeights::new(fractions),
        )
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
            additive: false,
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
        delta.additive = true;
        delta.resolve_additive(&[at(1.0), at(1.0)]).unwrap();
        assert_eq!(xs(&delta), [3.0, 1.0]);
        assert!(!delta.additive);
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
