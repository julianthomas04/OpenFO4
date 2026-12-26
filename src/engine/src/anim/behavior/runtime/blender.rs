//! Blender generators: child weights (direct or parametric), the reference pose below the weight
//! threshold, per-child bone weights, synchronized cycles, and additive children applied on top.

use super::query::{
    View, output_additive_mode, output_is_additive, sync_duration as child_sync_duration,
};
use std::ops::Range;

use super::{
    Annotation, Ctx, NodeData, PoseBuf, ensure_active, generate, generate_absolute, handle_event,
    set_phase as set_child_phase, visit,
};
use crate::anim::behavior::graph::{
    BlenderChildNode, BlenderNode, CompiledBehavior, NodeId, NodeKind, blender_child_params,
    blender_params,
};
use crate::anim::behavior::names::EventId;
use crate::anim::pose_ops::{AdditiveMode, sync_normalized_time_advance};
use crate::utils::warn_once;

#[derive(Clone, Debug, Default)]
pub(in crate::anim::behavior) struct BlenderState {
    /// Normalized weight per full-pose child, from the last advance; 0 for additive children.
    weights: Vec<f32>,
    /// Weight per additive child (its own weight, not normalized); 0 for full-pose children.
    additive_weights: Vec<f32>,
    /// Weight of the reference pose when the children's total is below the threshold.
    reference_weight: f32,
    /// Set when every child outputs deltas of one order (see [`delta_mode`]): the blend then
    /// layers the deltas and outputs deltas.
    delta_mode: Option<AdditiveMode>,
    /// Shared normalized cycle position of synchronized children.
    phase: f32,
    /// The child whose annotations a synchronized blend keeps for the current cycle.
    annotator: Option<usize>,
    scratch: AdvanceScratch,
}

/// Per-child working buffers of one advance, kept to avoid allocating every tick.
#[derive(Clone, Debug, Default)]
struct AdvanceScratch {
    generators: Vec<Option<NodeId>>,
    additive: Vec<bool>,
    raw: Vec<f32>,
    effective: Vec<f32>,
    durations: Vec<Option<f32>>,
    order: Vec<usize>,
    sync_entries: Vec<(f32, f32)>,
    annotation_ranges: Vec<(usize, Range<usize>)>,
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

/// The order the deltas of a blender apply in when every child it blends outputs deltas of that
/// one order. Such a blender layers its children's deltas, each at its own weight, and outputs
/// deltas itself, so a blender above it applies them on top of its full pose instead of
/// averaging them in as a pose near the reference. `None` for a blender with a full-pose child,
/// with deltas of different orders, or without children.
///
/// Assumed, not read from Havok: that a blend of additive animations is additive and layers (the
/// weights are not normalized). The data supports it: the weapon graphs blend only additive jiggle
/// and turn clips under such a blender, and without it the arms come out about half way to the
/// reference pose.
pub(super) fn delta_mode(view: View<'_>, node: &BlenderNode) -> Option<AdditiveMode> {
    let mut modes = node
        .children
        .iter()
        .filter_map(|&child| child_generator(view.behavior, child))
        .map(|generator| output_additive_mode(view, generator));
    let first = modes.next()??;
    modes.all(|mode| mode == Some(first)).then_some(first)
}

pub(super) fn activate(ctx: &mut Ctx<'_>, id: NodeId) {
    let state = state(ctx, id);
    state.weights.clear();
    state.additive_weights.clear();
    state.reference_weight = 0.0;
    state.delta_mode = None;
    state.phase = 0.0;
    state.annotator = None;
}

/// Replaces the child positions in `weights` with the children's weights for `parameter`: the two
/// neighbours of the parameter share the weight linearly. `cyclic` gives the parameter range that
/// wraps around. `order` is scratch space.
pub(super) fn parametric_weights(
    weights: &mut [f32],
    parameter: f32,
    cyclic: Option<(f32, f32)>,
    order: &mut Vec<usize>,
) {
    order.clear();
    order.extend(0..weights.len());
    order.sort_by(|&a, &b| weights[a].total_cmp(&weights[b]));
    let (Some(&first), Some(&last)) = (order.first(), order.last()) else {
        return;
    };
    let (first_position, last_position) = (weights[first], weights[last]);
    let cyclic = cyclic.filter(|(min, max)| max > min);
    let parameter = match cyclic {
        Some((min, max)) => min + (parameter - min).rem_euclid(max - min),
        None => parameter,
    };
    if parameter > first_position && parameter < last_position {
        let upper = order.partition_point(|&child| weights[child] <= parameter);
        let (low, high) = (order[upper - 1], order[upper]);
        let fraction = (parameter - weights[low]) / (weights[high] - weights[low]);
        weights.fill(0.0);
        weights[low] = 1.0 - fraction;
        weights[high] = fraction;
        return;
    }
    weights.fill(0.0);
    let Some((min, max)) = cyclic.filter(|_| first != last) else {
        let nearest = if parameter <= first_position {
            first
        } else {
            last
        };
        weights[nearest] = 1.0;
        return;
    };
    let gap = (max - last_position) + (first_position - min);
    if gap <= 0.0 {
        weights[last] = 1.0;
        return;
    }
    let past_last = if parameter >= last_position {
        parameter - last_position
    } else {
        (max - last_position) + (parameter - min)
    };
    let fraction = (past_last / gap).clamp(0.0, 1.0);
    weights[last] = 1.0 - fraction;
    weights[first] += fraction;
}

/// Writes `raw` normalized to sum 1 into `weights` and returns the reference pose's weight: below
/// `threshold` the reference pose takes the rest.
pub(super) fn normalize(raw: &[f32], threshold: f32, weights: &mut Vec<f32>) -> f32 {
    weights.clear();
    let total: f32 = raw.iter().sum();
    if total <= 0.0 {
        weights.resize(raw.len(), 0.0);
        return 1.0;
    }
    let denominator = total.max(threshold);
    weights.extend(raw.iter().map(|weight| weight / denominator));
    1.0 - total / denominator
}

/// Each child's weight before normalization, into `raw`.
fn raw_weights(ctx: &Ctx<'_>, id: NodeId, node: &BlenderNode, scratch: &mut AdvanceScratch) {
    scratch.raw.clear();
    scratch.raw.extend(
        node.children
            .iter()
            .map(|&child| ctx.param(child, blender_child_params::WEIGHT)),
    );
    if !node.parametric {
        for weight in &mut scratch.raw {
            *weight = weight.max(0.0);
        }
        return;
    }
    let cyclic = node.cyclic.then(|| {
        (
            ctx.param(id, blender_params::MIN_CYCLIC),
            ctx.param(id, blender_params::MAX_CYCLIC),
        )
    });
    parametric_weights(
        &mut scratch.raw,
        ctx.param(id, blender_params::BLEND_PARAMETER),
        cyclic,
        &mut scratch.order,
    );
}

/// What drives the shared cycle: the sync master if it has weight, else every weighted child.
fn sync_entries(ctx: &Ctx<'_>, id: NodeId, weights: &[f32], scratch: &mut AdvanceScratch) {
    scratch.sync_entries.clear();
    let master = ctx.param(id, blender_params::SYNC_MASTER) as i32;
    if let Ok(master) = usize::try_from(master)
        && let Some(Some(duration)) = scratch.durations.get(master)
        && weights.get(master).is_some_and(|&weight| weight > 0.0)
    {
        scratch.sync_entries.push((*duration, 1.0));
        return;
    }
    scratch.sync_entries.extend(
        scratch
            .durations
            .iter()
            .zip(weights)
            .filter_map(|(duration, &weight)| duration.map(|duration| (duration, weight))),
    );
}

/// The heaviest full-pose child that follows the shared cycle: only such a child can annotate a
/// synchronized blend. `weights` are the full-pose weights (0 for additive children).
fn pick_annotator(weights: &[f32], durations: &[Option<f32>]) -> Option<usize> {
    weights
        .iter()
        .zip(durations)
        .enumerate()
        .filter(|(_, (weight, duration))| **weight > 0.0 && duration.is_some())
        .max_by(|a, b| a.1.0.total_cmp(b.1.0))
        .map(|(index, _)| index)
}

pub(super) fn advance(ctx: &mut Ctx<'_>, id: NodeId, node: &BlenderNode, dt: f32) {
    // Children never reach this node's state, so it can be worked on outside the context.
    let mut blender = std::mem::take(state(ctx, id));
    for &child in &node.children {
        visit(ctx, child, 0.0);
    }
    blender.delta_mode = delta_mode(ctx.view(), node);
    let scratch = &mut blender.scratch;
    scratch.generators.clear();
    scratch.generators.extend(
        node.children
            .iter()
            .map(|&child| child_generator(ctx.behavior, child)),
    );
    scratch.additive.clear();
    for generator in &scratch.generators {
        let additive = generator.is_some_and(|generator| output_is_additive(ctx.view(), generator));
        scratch.additive.push(additive);
    }
    raw_weights(ctx, id, node, scratch);
    // Additive children take their own weight; the full-pose children share a normalized 1.
    blender.additive_weights.clear();
    for (weight, &additive) in scratch.raw.iter_mut().zip(&scratch.additive) {
        blender.additive_weights.push(if additive {
            weight.clamp(0.0, 1.0)
        } else {
            0.0
        });
        if additive {
            *weight = 0.0;
        }
    }
    blender.reference_weight = normalize(
        &scratch.raw,
        ctx.param(id, blender_params::REFERENCE_THRESHOLD),
        &mut blender.weights,
    );
    scratch.effective.clear();
    scratch.effective.extend(
        blender
            .weights
            .iter()
            .zip(&blender.additive_weights)
            .map(|(base, added)| base + added),
    );
    scratch.durations.clear();
    for generator in &scratch.generators {
        let duration = generator
            .filter(|_| node.sync)
            .and_then(|generator| child_sync_duration(ctx.view(), generator));
        scratch.durations.push(duration);
    }
    let phase_advance = if node.sync {
        sync_entries(ctx, id, &blender.weights, scratch);
        sync_normalized_time_advance(dt, &scratch.sync_entries)
    } else {
        None
    };
    // The latched child annotates until the cycle wraps, even if its weight drops to 0 meanwhile:
    // it keeps following the cycle silently, so its markers fire exactly once in this cycle.
    let latched = blender.annotator.filter(|&child| {
        scratch.durations.get(child).is_some_and(Option::is_some) && !scratch.additive[child]
    });
    blender.annotator = latched.or_else(|| pick_annotator(&blender.weights, &scratch.durations));
    let annotator = blender.annotator.filter(|_| node.sync);

    let annotations_start = ctx.scratch.annotations.len();
    scratch.annotation_ranges.clear();
    for (index, generator) in scratch.generators.iter().enumerate() {
        let Some(generator) = *generator else {
            continue;
        };
        let silent_annotator = Some(index) == annotator;
        if scratch.effective[index] <= 0.0
            && !node.keep_zero_weight_children_active
            && !silent_annotator
        {
            continue;
        }
        let start = ctx.scratch.annotations.len();
        match (phase_advance, scratch.durations[index]) {
            (Some(advance), Some(duration)) => {
                if !ctx.states[generator.index()].active {
                    ensure_active(ctx, generator);
                    set_child_phase(ctx, generator, blender.phase);
                }
                visit(ctx, generator, advance * duration);
            }
            _ => visit(ctx, generator, dt),
        }
        scratch
            .annotation_ranges
            .push((index, start..ctx.scratch.annotations.len()));
    }
    keep_annotations(
        &mut ctx.scratch.annotations,
        annotations_start,
        &scratch.annotation_ranges,
        |index| {
            if node.sync {
                Some(index) == annotator
            } else {
                scratch.effective[index] > 0.0
            }
        },
    );

    if let Some(advance) = phase_advance {
        let phase = blender.phase + advance;
        if phase >= 1.0 {
            blender.annotator = pick_annotator(&blender.weights, &scratch.durations);
        }
        blender.phase = phase.fract();
    }
    *state(ctx, id) = blender;
}

/// Keeps, in order, the annotations of the children `keep` accepts; `ranges` are the ascending
/// ranges of `annotations` (from `start` on) each child produced. In an unsynchronized blend the
/// weighted children annotate. A synchronized blend keeps one full-pose child per cycle, latched
/// when the cycle starts: its markers then fire exactly once per cycle, however the weights shift
/// within it, while annotating from several in-phase children would repeat footsteps.
fn keep_annotations(
    annotations: &mut Vec<Annotation>,
    start: usize,
    ranges: &[(usize, Range<usize>)],
    keep: impl Fn(usize) -> bool,
) {
    let mut write = start;
    for (index, range) in ranges {
        if !keep(*index) {
            continue;
        }
        for read in range.clone() {
            annotations.swap(write, read);
            write += 1;
        }
    }
    annotations.truncate(write);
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
    let base = ctx.base();
    let blender = std::mem::take(state(ctx, id));
    if let Some(mode) = blender.delta_mode {
        out.identity_delta(mode);
        apply_additive_children(ctx, node, &blender.additive_weights, out, true);
        *state(ctx, id) = blender;
        return;
    }
    for (&child, &weight) in node.children.iter().zip(&blender.weights) {
        let Some(info) = child_info(behavior, child).filter(|_| weight > 0.0) else {
            continue;
        };
        let Some(generator) = info.generator else {
            continue;
        };
        let mut pose = ctx.scratch.pool.take(base);
        generate_absolute(ctx, generator, &mut pose);
        let mask = ctx.mask(info.mask, info.mask_binding);
        if let Err(error) = out.accumulate(&pose, weight, mask) {
            warn_once("behavior-blender-blend", || {
                format!("behavior: blender child failed to blend: {error}")
            });
        }
        ctx.scratch.pool.give(pose);
    }
    if blender.reference_weight > 0.0 {
        let mut reference = ctx.scratch.pool.take(rest);
        reference.reference(rest);
        if let Err(error) = out.accumulate(&reference, blender.reference_weight, None) {
            warn_once("behavior-blender-reference", || {
                format!("behavior: reference pose failed to blend: {error}")
            });
        }
        ctx.scratch.pool.give(reference);
    }
    apply_additive_children(ctx, node, &blender.additive_weights, out, false);
    *state(ctx, id) = blender;
}

/// Puts the additive children of `node`, each at its weight, on `out`: on top of the full pose
/// in it, or, with `layering`, onto the deltas `out` holds.
fn apply_additive_children(
    ctx: &mut Ctx<'_>,
    node: &BlenderNode,
    weights: &[f32],
    out: &mut PoseBuf,
    layering: bool,
) {
    let behavior = ctx.behavior;
    let rest = &behavior.rest_pose;
    for (&child, &weight) in node.children.iter().zip(weights) {
        let Some(info) = child_info(behavior, child).filter(|_| weight > 0.0) else {
            continue;
        };
        let Some(generator) = info.generator else {
            continue;
        };
        let mut delta = ctx.scratch.pool.take(rest);
        generate(ctx, generator, &mut delta);
        let mask = ctx.mask(info.mask, info.mask_binding);
        let applied = match (delta.additive.is_some(), layering) {
            (true, true) => out.layer_additive(&delta, weight, mask),
            (true, false) => out.apply_additive(&delta, weight, mask),
            (false, _) => out.accumulate(&delta, weight, mask),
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
    (weight_sum > 0.0).then_some(weighted / weight_sum)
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

    fn weights_for(positions: &[f32], parameter: f32, cyclic: Option<(f32, f32)>) -> Vec<f32> {
        let mut weights = positions.to_vec();
        parametric_weights(&mut weights, parameter, cyclic, &mut Vec::new());
        weights
    }

    fn normalized(raw: &[f32], threshold: f32) -> (Vec<f32>, f32) {
        let mut weights = Vec::new();
        let reference = normalize(raw, threshold, &mut weights);
        (weights, reference)
    }

    fn assert_weights(actual: &[f32], expected: &[f32]) {
        assert_eq!(actual.len(), expected.len());
        for (a, e) in actual.iter().zip(expected) {
            assert!((a - e).abs() < 1e-5, "{actual:?} vs {expected:?}");
        }
    }

    #[test]
    fn parametric_weights_interpolate_between_neighbours_in_any_child_order() {
        assert_weights(&weights_for(&[1.0, 0.0, 2.0], 1.5, None), &[0.5, 0.0, 0.5]);
        assert_weights(
            &weights_for(&[1.0, 0.0, 2.0], 0.25, None),
            &[0.25, 0.75, 0.0],
        );
    }

    #[test]
    fn parametric_weights_clamp_outside_the_range() {
        assert_weights(&weights_for(&[0.0, 1.0], -3.0, None), &[1.0, 0.0]);
        assert_weights(&weights_for(&[0.0, 1.0], 7.0, None), &[0.0, 1.0]);
    }

    #[test]
    fn cyclic_parametric_weights_blend_across_the_wrap() {
        let positions = [-90.0, 0.0, 90.0, 180.0];
        assert_weights(
            &weights_for(&positions, -135.0, Some((-180.0, 180.0))),
            &[0.5, 0.0, 0.0, 0.5],
        );
        assert_weights(
            &weights_for(&positions, 225.0, Some((-180.0, 180.0))),
            &[0.5, 0.0, 0.0, 0.5],
        );
    }

    #[test]
    fn normalize_fills_with_the_reference_pose_below_the_threshold() {
        let (weights, reference) = normalized(&[0.25, 0.25], 1.0);
        assert_weights(&weights, &[0.25, 0.25]);
        assert!((reference - 0.5).abs() < 1e-6);
        let (weights, reference) = normalized(&[1.0, 3.0], 0.0);
        assert_weights(&weights, &[0.25, 0.75]);
        assert_eq!(reference, 0.0);
        assert_eq!(normalized(&[0.0, 0.0], 0.0).1, 1.0);
    }

    #[test]
    fn keep_annotations_compacts_the_accepted_ranges_in_order() {
        let note = |text: &str| Annotation {
            text: text.to_owned(),
            clip: String::new(),
            event: None,
        };
        let mut annotations = vec![
            note("before"),
            note("a1"),
            note("b1"),
            note("b2"),
            note("c1"),
        ];
        keep_annotations(
            &mut annotations,
            1,
            &[(0, 1..2), (1, 2..4), (2, 4..5)],
            |child| child != 1,
        );
        let texts: Vec<_> = annotations.iter().map(|a| a.text.as_str()).collect();
        assert_eq!(texts, ["before", "a1", "c1"]);
    }
}
