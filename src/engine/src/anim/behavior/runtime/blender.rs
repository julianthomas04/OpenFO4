//! Blender generators: child weights (direct or parametric), the reference pose below the weight
//! threshold, per-child bone weights, synchronized cycles, and additive children applied on top.

use super::query::{View, output_is_additive, sync_duration as child_sync_duration};
use super::{
    Ctx, NodeData, PoseBuf, ensure_active, generate, generate_absolute, handle_event,
    set_phase as set_child_phase, visit,
};
use crate::anim::behavior::graph::{
    BlenderChildNode, BlenderNode, CompiledBehavior, NodeId, NodeKind, blender_child_params,
    blender_params,
};
use crate::anim::behavior::names::EventId;
use crate::anim::pose_ops::sync_normalized_time_advance;
use crate::utils::warn_once;

#[derive(Clone, Debug, Default)]
pub(in crate::anim::behavior) struct BlenderState {
    /// Normalized weight per full-pose child, from the last advance; 0 for additive children.
    weights: Vec<f32>,
    /// Weight per additive child (its own weight, not normalized); 0 for full-pose children.
    additive_weights: Vec<f32>,
    /// Weight of the reference pose when the children's total is below the threshold.
    reference_weight: f32,
    /// Shared normalized cycle position of synchronized children.
    phase: f32,
}

fn state<'s>(ctx: &'s mut Ctx<'_>, id: NodeId) -> &'s mut BlenderState {
    match &mut ctx.states[id.index()].data {
        NodeData::Blender(state) => state,
        other => unreachable!("node {id:?} is not a blender: {other:?}"),
    }
}

fn child_info(behavior: &CompiledBehavior, child: NodeId) -> Option<&BlenderChildNode> {
    match &behavior.node(child).kind {
        NodeKind::BlenderChild(child) => Some(child),
        _ => None,
    }
}

pub(super) fn child_generator(behavior: &CompiledBehavior, child: NodeId) -> Option<NodeId> {
    child_info(behavior, child)?.generator
}

pub(super) fn activate(ctx: &mut Ctx<'_>, id: NodeId) {
    let state = state(ctx, id);
    state.weights.clear();
    state.reference_weight = 0.0;
    state.phase = 0.0;
}

/// Weights of children placed at `positions` for `parameter`: the two neighbours of the parameter
/// share the weight linearly. `cyclic` gives the parameter range that wraps around.
pub(super) fn parametric_weights(
    positions: &[f32],
    parameter: f32,
    cyclic: Option<(f32, f32)>,
) -> Vec<f32> {
    let mut weights = vec![0.0; positions.len()];
    let mut order: Vec<usize> = (0..positions.len()).collect();
    order.sort_by(|&a, &b| positions[a].total_cmp(&positions[b]));
    let (Some(&first), Some(&last)) = (order.first(), order.last()) else {
        return weights;
    };
    let cyclic = cyclic.filter(|(min, max)| max > min);
    let parameter = match cyclic {
        Some((min, max)) => min + (parameter - min).rem_euclid(max - min),
        None => parameter,
    };
    if parameter > positions[first] && parameter < positions[last] {
        let upper = order.partition_point(|&child| positions[child] <= parameter);
        let (low, high) = (order[upper - 1], order[upper]);
        let fraction = (parameter - positions[low]) / (positions[high] - positions[low]);
        weights[low] = 1.0 - fraction;
        weights[high] = fraction;
        return weights;
    }
    let Some((min, max)) = cyclic.filter(|_| first != last) else {
        let nearest = if parameter <= positions[first] {
            first
        } else {
            last
        };
        weights[nearest] = 1.0;
        return weights;
    };
    let gap = (max - positions[last]) + (positions[first] - min);
    if gap <= 0.0 {
        weights[last] = 1.0;
        return weights;
    }
    let past_last = if parameter >= positions[last] {
        parameter - positions[last]
    } else {
        (max - positions[last]) + (parameter - min)
    };
    let fraction = (past_last / gap).clamp(0.0, 1.0);
    weights[last] = 1.0 - fraction;
    weights[first] += fraction;
    weights
}

/// Normalizes `raw` so the weights sum to 1; below `threshold` the reference pose takes the rest.
pub(super) fn normalize(raw: &[f32], threshold: f32) -> (Vec<f32>, f32) {
    let total: f32 = raw.iter().sum();
    if total <= 0.0 {
        return (vec![0.0; raw.len()], 1.0);
    }
    let denominator = total.max(threshold);
    let weights = raw.iter().map(|weight| weight / denominator).collect();
    (weights, 1.0 - total / denominator)
}

fn raw_weights(ctx: &Ctx<'_>, id: NodeId, node: &BlenderNode) -> Vec<f32> {
    let positions: Vec<f32> = node
        .children
        .iter()
        .map(|&child| ctx.param(child, blender_child_params::WEIGHT))
        .collect();
    if !node.parametric {
        return positions.iter().map(|weight| weight.max(0.0)).collect();
    }
    let cyclic = node.cyclic.then(|| {
        (
            ctx.param(id, blender_params::MIN_CYCLIC),
            ctx.param(id, blender_params::MAX_CYCLIC),
        )
    });
    parametric_weights(
        &positions,
        ctx.param(id, blender_params::BLEND_PARAMETER),
        cyclic,
    )
}

/// The child that drives the shared cycle: the sync master if it has weight, else every child.
fn sync_entries(
    ctx: &Ctx<'_>,
    id: NodeId,
    weights: &[f32],
    durations: &[Option<f32>],
) -> Vec<(f32, f32)> {
    let master = ctx.param(id, blender_params::SYNC_MASTER) as i32;
    if let Ok(master) = usize::try_from(master)
        && let Some(Some(duration)) = durations.get(master)
        && weights.get(master).is_some_and(|&weight| weight > 0.0)
    {
        return vec![(*duration, 1.0)];
    }
    durations
        .iter()
        .zip(weights)
        .filter_map(|(duration, &weight)| duration.map(|duration| (duration, weight)))
        .collect()
}

pub(super) fn advance(ctx: &mut Ctx<'_>, id: NodeId, node: &BlenderNode, dt: f32) {
    for &child in &node.children {
        visit(ctx, child, 0.0);
    }
    let generators: Vec<Option<NodeId>> = node
        .children
        .iter()
        .map(|&child| child_generator(ctx.behavior, child))
        .collect();
    let additive: Vec<bool> = generators
        .iter()
        .map(|generator| {
            generator.is_some_and(|generator| output_is_additive(ctx.view(), generator))
        })
        .collect();
    let raw = raw_weights(ctx, id, node);
    let base_raw: Vec<f32> = raw
        .iter()
        .zip(&additive)
        .map(|(&weight, &additive)| if additive { 0.0 } else { weight })
        .collect();
    let (weights, reference_weight) = normalize(
        &base_raw,
        ctx.param(id, blender_params::REFERENCE_THRESHOLD),
    );
    let additive_weights: Vec<f32> = raw
        .iter()
        .zip(&additive)
        .map(|(&weight, &additive)| {
            if additive {
                weight.clamp(0.0, 1.0)
            } else {
                0.0
            }
        })
        .collect();
    let effective: Vec<f32> = weights
        .iter()
        .zip(&additive_weights)
        .map(|(base, added)| base + added)
        .collect();
    let durations: Vec<Option<f32>> = generators
        .iter()
        .map(|generator| {
            generator.and_then(|generator| {
                node.sync
                    .then(|| child_sync_duration(ctx.view(), generator))
                    .flatten()
            })
        })
        .collect();
    let phase_advance = node
        .sync
        .then(|| sync_normalized_time_advance(dt, &sync_entries(ctx, id, &weights, &durations)))
        .flatten();
    let phase = state(ctx, id).phase;

    let annotations_start = ctx.scratch.annotations.len();
    let mut annotation_ranges = Vec::new();
    for (index, generator) in generators.iter().enumerate() {
        let Some(generator) = *generator else {
            continue;
        };
        if effective[index] <= 0.0 && !node.keep_zero_weight_children_active {
            continue;
        }
        let start = ctx.scratch.annotations.len();
        match (phase_advance, durations[index]) {
            (Some(advance), Some(duration)) => {
                if !ctx.states[generator.index()].active {
                    ensure_active(ctx, generator);
                    set_child_phase(ctx, generator, phase);
                }
                visit(ctx, generator, advance * duration);
            }
            _ => visit(ctx, generator, dt),
        }
        annotation_ranges.push((index, start..ctx.scratch.annotations.len()));
    }
    keep_annotations(ctx, node, &effective, annotations_start, &annotation_ranges);

    let state = state(ctx, id);
    if let Some(advance) = phase_advance {
        state.phase = (phase + advance).fract();
    }
    state.weights = weights;
    state.additive_weights = additive_weights;
    state.reference_weight = reference_weight;
}

/// Children without weight never annotate; in a synchronized blend only the heaviest child does,
/// so cycles that share a phase do not repeat each other's footsteps.
fn keep_annotations(
    ctx: &mut Ctx<'_>,
    node: &BlenderNode,
    weights: &[f32],
    start: usize,
    ranges: &[(usize, std::ops::Range<usize>)],
) {
    let heaviest = ranges
        .iter()
        .map(|(index, _)| *index)
        .max_by(|&a, &b| weights[a].total_cmp(&weights[b]));
    let produced = ctx.scratch.annotations.split_off(start);
    for (index, range) in ranges {
        let keep = weights[*index] > 0.0 && (!node.sync || Some(*index) == heaviest);
        if keep {
            ctx.scratch
                .annotations
                .extend_from_slice(&produced[range.start - start..range.end - start]);
        }
    }
}

pub(super) fn deliver_event(ctx: &mut Ctx<'_>, node: &BlenderNode, event: EventId) {
    for &child in &node.children {
        if let Some(generator) = child_generator(ctx.behavior, child) {
            handle_event(ctx, generator, event);
        }
    }
}

pub(super) fn generate_blend(ctx: &mut Ctx<'_>, id: NodeId, node: &BlenderNode, out: &mut PoseBuf) {
    let behavior = ctx.behavior;
    let rest = &behavior.rest_pose;
    let (weights, additive_weights, reference_weight) = {
        let state = state(ctx, id);
        (
            state.weights.clone(),
            state.additive_weights.clone(),
            state.reference_weight,
        )
    };
    for (&child, &weight) in node.children.iter().zip(&weights) {
        let Some(info) = child_info(behavior, child).filter(|_| weight > 0.0) else {
            continue;
        };
        let Some(generator) = info.generator else {
            continue;
        };
        let mut pose = ctx.scratch.pool.take(rest);
        generate_absolute(ctx, generator, &mut pose);
        let mask = ctx.mask(info.mask, info.mask_binding);
        if let Err(error) = out.accumulate(&pose, weight, mask) {
            warn_once("behavior-blender-blend", || {
                format!("behavior: blender child failed to blend: {error}")
            });
        }
        ctx.scratch.pool.give(pose);
    }
    if reference_weight > 0.0 {
        let mut reference = ctx.scratch.pool.take(rest);
        reference.reference(rest);
        if let Err(error) = out.accumulate(&reference, reference_weight, None) {
            warn_once("behavior-blender-reference", || {
                format!("behavior: reference pose failed to blend: {error}")
            });
        }
        ctx.scratch.pool.give(reference);
    }
    for (&child, &weight) in node.children.iter().zip(&additive_weights) {
        let Some(info) = child_info(behavior, child).filter(|_| weight > 0.0) else {
            continue;
        };
        let Some(generator) = info.generator else {
            continue;
        };
        let mut delta = ctx.scratch.pool.take(rest);
        generate(ctx, generator, &mut delta);
        let mask = ctx.mask(info.mask, info.mask_binding);
        let applied = if delta.additive {
            out.apply_additive(&delta, weight, mask)
        } else {
            out.accumulate(&delta, weight, mask)
        };
        if let Err(error) = applied {
            warn_once("behavior-blender-additive", || {
                format!("behavior: additive blender child failed to apply: {error}")
            });
        }
        ctx.scratch.pool.give(delta);
    }
}

pub(super) fn sync_duration(
    view: View<'_>,
    node: &BlenderNode,
    state: &BlenderState,
) -> Option<f32> {
    let (weight_sum, weighted) = node
        .children
        .iter()
        .zip(&state.weights)
        .filter(|(_, weight)| **weight > 0.0)
        .filter_map(|(&child, &weight)| {
            let duration = child_sync_duration(view, child_generator(view.behavior, child)?)?;
            Some((weight, weight * duration))
        })
        .fold((0.0, 0.0), |(weights, durations), (weight, duration)| {
            (weights + weight, durations + duration)
        });
    (weight_sum > 0.0).then(|| weighted / weight_sum)
}

pub(super) fn set_phase(ctx: &mut Ctx<'_>, id: NodeId, node: &BlenderNode, phase: f32) {
    state(ctx, id).phase = phase;
    for &child in &node.children {
        if let Some(generator) = child_generator(ctx.behavior, child)
            && ctx.states[generator.index()].active
        {
            set_child_phase(ctx, generator, phase);
        }
    }
}

pub(super) fn dominant_child(
    view: View<'_>,
    node: &BlenderNode,
    state: &BlenderState,
) -> Option<NodeId> {
    let (child, _) = node
        .children
        .iter()
        .zip(&state.weights)
        .filter(|(_, weight)| **weight > 0.0)
        .max_by(|a, b| a.1.total_cmp(b.1))?;
    child_generator(view.behavior, *child)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_weights(actual: &[f32], expected: &[f32]) {
        assert_eq!(actual.len(), expected.len());
        for (a, e) in actual.iter().zip(expected) {
            assert!((a - e).abs() < 1e-5, "{actual:?} vs {expected:?}");
        }
    }

    #[test]
    fn parametric_weights_interpolate_between_neighbours_in_any_child_order() {
        assert_weights(
            &parametric_weights(&[1.0, 0.0, 2.0], 1.5, None),
            &[0.5, 0.0, 0.5],
        );
        assert_weights(
            &parametric_weights(&[1.0, 0.0, 2.0], 0.25, None),
            &[0.25, 0.75, 0.0],
        );
    }

    #[test]
    fn parametric_weights_clamp_outside_the_range() {
        assert_weights(&parametric_weights(&[0.0, 1.0], -3.0, None), &[1.0, 0.0]);
        assert_weights(&parametric_weights(&[0.0, 1.0], 7.0, None), &[0.0, 1.0]);
    }

    #[test]
    fn cyclic_parametric_weights_blend_across_the_wrap() {
        let positions = [-90.0, 0.0, 90.0, 180.0];
        assert_weights(
            &parametric_weights(&positions, -135.0, Some((-180.0, 180.0))),
            &[0.5, 0.0, 0.0, 0.5],
        );
        assert_weights(
            &parametric_weights(&positions, 225.0, Some((-180.0, 180.0))),
            &[0.5, 0.0, 0.0, 0.5],
        );
    }

    #[test]
    fn normalize_fills_with_the_reference_pose_below_the_threshold() {
        let (weights, reference) = normalize(&[0.25, 0.25], 1.0);
        assert_weights(&weights, &[0.25, 0.25]);
        assert!((reference - 0.5).abs() < 1e-6);
        let (weights, reference) = normalize(&[1.0, 3.0], 0.0);
        assert_weights(&weights, &[0.25, 0.75]);
        assert_eq!(reference, 0.0);
        assert_eq!(normalize(&[0.0, 0.0], 0.0).1, 1.0);
    }
}
