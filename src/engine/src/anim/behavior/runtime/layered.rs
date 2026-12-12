//! Generators that layer on a single child: offset animation (an additive clip scrubbed by a
//! variable) and cyclic blend transition (a blender whose blend can freeze and cross-fade).

use super::fade::shape;
use super::{
    Ctx, NodeData, PoseBuf, ensure_active, generate, generate_absolute, handle_event, set_phase,
    visit,
};
use crate::anim::behavior::format::BlendCurve;
use crate::anim::behavior::graph::{NodeId, cyclic_params, offset_params};
use crate::anim::behavior::names::EventId;
use crate::anim::pose_ops::{Crossfade, blend};
use crate::anim::skeleton::Trs;
use crate::utils::warn_once;

fn warn(ctx: &Ctx<'_>, id: NodeId, topic: &str, message: impl FnOnce() -> String) {
    let label = &ctx.behavior.node(id).label;
    let file = ctx.behavior.file_of(id);
    warn_once(&format!("behavior-{topic}:{file}:{}", label.id), || {
        format!("behavior: {file}: {label}: {}", message())
    });
}

/// Where the offset variable sits in its range, 0..1.
fn offset_fraction(ctx: &Ctx<'_>, id: NodeId) -> f32 {
    let value = ctx.param(id, offset_params::VARIABLE);
    let start = ctx.param(id, offset_params::RANGE_START);
    let end = ctx.param(id, offset_params::RANGE_END);
    let range = end - start;
    if range.abs() <= f32::EPSILON {
        return 0.0;
    }
    ((value - start) / range).clamp(0.0, 1.0)
}

pub(super) fn advance_offset(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    default: Option<NodeId>,
    offset_clip: Option<NodeId>,
    dt: f32,
) {
    if let Some(default) = default {
        visit(ctx, default, dt);
    }
    if let Some(offset_clip) = offset_clip {
        // The clip is scrubbed, never played, so its triggers do not fire.
        ensure_active(ctx, offset_clip);
        let fraction = offset_fraction(ctx, id);
        set_phase(ctx, offset_clip, fraction);
    }
}

pub(super) fn generate_offset(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    default: Option<NodeId>,
    offset_clip: Option<NodeId>,
    out: &mut PoseBuf,
) {
    if let Some(default) = default {
        generate_absolute(ctx, default, out);
    }
    let Some(offset_clip) = offset_clip else {
        return;
    };
    let behavior = ctx.behavior;
    let mut offset = ctx.scratch.pool.take(&behavior.rest_pose);
    generate(ctx, offset_clip, &mut offset);
    if offset.additive.is_some() {
        if let Err(error) = out.apply_additive(&offset, 1.0, None) {
            warn(ctx, id, "offset-apply", || {
                format!("offset failed to apply: {error}")
            });
        }
    } else {
        warn(ctx, id, "offset-not-additive", || {
            "the offset clip is not additive; the offset is skipped".to_owned()
        });
    }
    ctx.scratch.pool.give(offset);
}

#[derive(Clone, Debug, Default)]
pub(in crate::anim::behavior) struct CyclicState {
    /// The last pose this node produced (empty before the first), the start of the next
    /// cross-blend.
    last: Vec<Trs>,
    last_coverage: Vec<f32>,
    /// The pose a running cross-blend starts from.
    from: Vec<Trs>,
    from_coverage: Vec<f32>,
    fade: Option<Crossfade>,
}

fn cyclic_state<'s>(ctx: &'s mut Ctx<'_>, id: NodeId) -> &'s mut CyclicState {
    match &mut ctx.states[id.index()].data {
        NodeData::Cyclic(state) => state,
        other => unreachable!("node {id:?} is not a cyclic blend transition: {other:?}"),
    }
}

fn set_frozen(ctx: &mut Ctx<'_>, blender: Option<NodeId>, frozen: bool) {
    if let Some(blender) = blender {
        ctx.states[blender.index()].inputs_frozen = frozen;
    }
}

pub(super) fn advance_cyclic(ctx: &mut Ctx<'_>, id: NodeId, blender: Option<NodeId>, dt: f32) {
    let state = cyclic_state(ctx, id);
    if let Some(fade) = &mut state.fade {
        fade.advance(dt);
        if fade.is_complete() {
            state.fade = None;
        }
    }
    if let Some(blender) = blender {
        visit(ctx, blender, dt);
    }
}

/// The freeze event holds the blender's bound members; the cross-blend event releases them and
/// cross-fades from the last pose to the blender's new one.
pub(super) fn cyclic_event(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    blender: Option<NodeId>,
    freeze: Option<EventId>,
    cross_blend: Option<EventId>,
    event: EventId,
) {
    if Some(event) == freeze {
        set_frozen(ctx, blender, true);
    }
    if Some(event) == cross_blend {
        set_frozen(ctx, blender, false);
        let duration = ctx.param(id, cyclic_params::DURATION);
        let state = cyclic_state(ctx, id);
        if !state.last.is_empty() {
            state.from.clone_from(&state.last);
            state.from_coverage.clone_from(&state.last_coverage);
            state.fade = Some(Crossfade::new(duration));
        }
    }
    if let Some(blender) = blender {
        handle_event(ctx, blender, event);
    }
}

pub(super) fn deactivate_cyclic(ctx: &mut Ctx<'_>, id: NodeId, blender: Option<NodeId>) {
    set_frozen(ctx, blender, false);
    let state = cyclic_state(ctx, id);
    state.last.clear();
    state.last_coverage.clear();
    state.fade = None;
}

pub(super) fn generate_cyclic(
    ctx: &mut Ctx<'_>,
    id: NodeId,
    blender: Option<NodeId>,
    curve: BlendCurve,
    out: &mut PoseBuf,
) {
    if let Some(blender) = blender {
        generate_absolute(ctx, blender, out);
    }
    let state = cyclic_state(ctx, id);
    let mut failure = None;
    if let Some(fade) = &state.fade {
        let weight = shape(curve, fade.weight());
        for (joint, (target, from)) in out.local.iter_mut().zip(&state.from).enumerate() {
            let goal = *target;
            if let Err(error) = blend(
                std::slice::from_mut(target),
                std::slice::from_ref(from),
                &[goal],
                weight,
            ) {
                failure = Some(error);
            }
            out.coverage[joint] = out.coverage[joint].max(state.from_coverage[joint]);
        }
    }
    state.last.clone_from(&out.local);
    state.last_coverage.clone_from(&out.coverage);
    if let Some(error) = failure {
        warn(ctx, id, "cyclic-blend", || {
            format!("cross-blend failed: {error}")
        });
    }
}
