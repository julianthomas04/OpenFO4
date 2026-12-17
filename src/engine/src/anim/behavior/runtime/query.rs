//! Read-only questions about the running tree, answered across swapped-in graphs.

use std::sync::Arc;

use super::{NodeData, NodeState, blender, state_machine};
use crate::anim::behavior::format::PlaybackMode;
use crate::anim::behavior::graph::{
    CompiledBehavior, NodeId, NodeKind, StateMachineNode, StateNode, StateTag,
};
use crate::anim::behavior::names::EventId;
use crate::anim::pose_ops::AdditiveMode;

/// The node states of one compiled behavior, read-only.
#[derive(Clone, Copy)]
pub(in crate::anim::behavior) struct View<'v> {
    pub behavior: &'v CompiledBehavior,
    pub states: &'v [NodeState],
}

impl<'v> View<'v> {
    pub fn kind(&self, id: NodeId) -> &'v NodeKind {
        &self.behavior.node(id).kind
    }

    pub fn state(&self, id: NodeId) -> &'v NodeState {
        &self.states[id.index()]
    }

    /// The graph a swap node currently runs, with its root.
    fn swapped(&self, id: NodeId) -> Option<(View<'v>, NodeId)> {
        match &self.state(id).data {
            NodeData::Swap(swap) => swap.current.as_ref().map(|sub| {
                let view = View {
                    behavior: &sub.behavior,
                    states: &sub.states,
                };
                (view, sub.behavior.root)
            }),
            _ => None,
        }
    }

    /// The generator a single-child generator passes through.
    pub(super) fn inner(&self, id: NodeId) -> Option<(View<'v>, NodeId)> {
        let inner =
            match self.kind(id) {
                NodeKind::GraphSwap => return self.swapped(id),
                NodeKind::ModifierGenerator { generator, .. }
                | NodeKind::Wrapper { generator, .. } => *generator,
                NodeKind::OffsetAnimation { default, .. }
                | NodeKind::BoneSwitch { default, .. } => *default,
                NodeKind::CyclicBlendTransition { blender, .. } => *blender,
                _ => None,
            };
        inner.map(|inner| (*self, inner))
    }

    /// The child a state machine or selector is showing or fading to.
    fn current_child(&self, id: NodeId) -> Option<NodeId> {
        match (self.kind(id), &self.state(id).data) {
            (NodeKind::StateMachine(machine), NodeData::StateMachine(data)) => {
                state_machine::state_generator(self.behavior, machine, data.fades.current()?)
            }
            (NodeKind::Selector(selector), NodeData::Selector(data)) => {
                Some(selector.generators[data.fades.current()?])
            }
            _ => None,
        }
    }
}

/// Seconds per cycle of a synchronizable generator.
pub(super) fn sync_duration(view: View<'_>, id: NodeId) -> Option<f32> {
    let state = view.state(id);
    match (view.kind(id), &state.data) {
        (kind @ (NodeKind::Clip(_) | NodeKind::Sequence(_)), NodeData::Clip(clip)) => {
            clip.sync_duration(clip.playback(kind)?, &state.params)
        }
        (NodeKind::StateMachine(_), _) => sync_duration(view, view.current_child(id)?),
        (NodeKind::Blender(node), NodeData::Blender(data)) => {
            blender::sync_duration(view, node, data)
        }
        _ => {
            let (inner_view, inner) = view.inner(id)?;
            sync_duration(inner_view, inner)
        }
    }
}

/// Whether a generator loops: a cyclic self transition continues instead of restarting.
pub(super) fn is_cyclic(view: View<'_>, id: NodeId) -> bool {
    match view.kind(id) {
        kind @ (NodeKind::Clip(_) | NodeKind::Sequence(_)) => match &view.state(id).data {
            NodeData::Clip(clip) => clip.playback(kind).is_some_and(|playback| {
                matches!(
                    playback.mode,
                    PlaybackMode::Looping | PlaybackMode::PingPong
                )
            }),
            _ => false,
        },
        NodeKind::StateMachine(_) | NodeKind::Selector(_) => view
            .current_child(id)
            .is_some_and(|child| is_cyclic(view, child)),
        NodeKind::Blender(node) => node
            .children
            .iter()
            .filter_map(|&child| blender::child_generator(view.behavior, child))
            .any(|generator| is_cyclic(view, generator)),
        _ => view
            .inner(id)
            .is_some_and(|(inner_view, inner)| is_cyclic(inner_view, inner)),
    }
}

/// Whether a generator outputs deltas. A blender does when all its children do (see
/// [`blender::delta_mode`]).
pub(super) fn output_is_additive(view: View<'_>, id: NodeId) -> bool {
    output_additive_mode(view, id).is_some()
}

/// The order a generator's deltas apply in; `None` for a full pose.
pub(super) fn output_additive_mode(view: View<'_>, id: NodeId) -> Option<AdditiveMode> {
    match (view.kind(id), &view.state(id).data) {
        (NodeKind::Clip(_) | NodeKind::Sequence(_), NodeData::Clip(clip)) => {
            clip.bound.as_ref()?.additive
        }
        (NodeKind::StateMachine(_) | NodeKind::Selector(_), _) => {
            output_additive_mode(view, view.current_child(id)?)
        }
        (NodeKind::Blender(node), _) => blender::delta_mode(view, node),
        (
            NodeKind::ModifierGenerator { .. } | NodeKind::Wrapper { .. } | NodeKind::GraphSwap,
            _,
        ) => {
            let (inner_view, inner) = view.inner(id)?;
            output_additive_mode(inner_view, inner)
        }
        _ => None,
    }
}

/// Names of the dominant active states from the root down.
pub(in crate::anim::behavior) fn active_state_path(
    view: View<'_>,
    id: NodeId,
    path: &mut Vec<Arc<str>>,
) {
    let state = view.state(id);
    if !state.active {
        return;
    }
    if let (NodeKind::StateMachine(machine), NodeData::StateMachine(data)) =
        (view.kind(id), &state.data)
        && let Some(current) = data.fades.current()
        && let NodeKind::State(info) = view.kind(machine.states[current])
    {
        path.push(Arc::clone(&info.path_name));
    }
    let next = match (view.kind(id), &state.data) {
        (NodeKind::StateMachine(_) | NodeKind::Selector(_), _) => {
            view.current_child(id).map(|child| (view, child))
        }
        (NodeKind::Blender(node), NodeData::Blender(data)) => {
            blender::dominant_child(view, node, data).map(|child| (view, child))
        }
        _ => view.inner(id),
    };
    if let Some((next_view, next)) = next {
        active_state_path(next_view, next, path);
    }
}

/// Whether the machine's wildcard transition on `event` would leave state `current`: it needs a
/// target state that is enabled, and a target other than `current` unless it allows that.
fn wildcard_leaves(
    view: View<'_>,
    machine: &StateMachineNode,
    current: &StateNode,
    event: EventId,
) -> bool {
    machine.wildcards.iter().any(|wildcard| {
        wildcard.event == Some(event)
            && (wildcard.to_state_id != current.state_id || wildcard.allow_self_from_wildcard)
            && machine.states.iter().any(|&state| {
                matches!(
                    view.kind(state),
                    NodeKind::State(target)
                        if target.state_id == wildcard.to_state_id && target.enabled
                )
            })
    })
}

/// Whether an active state machine of `view`, or of a graph swapped into it, is in a state with a
/// transition on `event`, its own or a wildcard of the machine. Transition conditions are not
/// considered.
pub(in crate::anim::behavior) fn in_state_left_on(view: View<'_>, event: EventId) -> bool {
    view.behavior
        .nodes
        .iter()
        .zip(view.states)
        .enumerate()
        .any(|(index, (node, state))| {
            if !state.active {
                return false;
            }
            match (&node.kind, &state.data) {
                (NodeKind::StateMachine(machine), NodeData::StateMachine(data)) => {
                    data.fades.current().is_some_and(|current| {
                        matches!(
                            view.kind(machine.states[current]),
                            NodeKind::State(info)
                                if info.transitions.iter().any(|t| t.event == Some(event))
                                    || wildcard_leaves(view, machine, info, event)
                        )
                    })
                }
                (NodeKind::GraphSwap, _) => view
                    .swapped(NodeId(index as u32))
                    .is_some_and(|(swapped, _)| in_state_left_on(swapped, event)),
                _ => false,
            }
        })
}

/// An active clip generator.
#[derive(Clone, Debug, PartialEq)]
pub struct ActiveClip {
    pub name: Option<String>,
    /// Local clip time in seconds.
    pub time: f32,
    /// Seconds a single-play clip still plays before it holds its end; `None` for other modes.
    pub single_play_left: Option<f32>,
}

/// The active clip generators of `view` and of every graph swapped into it, in node order.
pub(in crate::anim::behavior) fn active_clips(view: View<'_>, out: &mut Vec<ActiveClip>) {
    for (index, (node, state)) in view.behavior.nodes.iter().zip(view.states).enumerate() {
        if !state.active {
            continue;
        }
        match (&node.kind, &state.data) {
            (NodeKind::Clip(_) | NodeKind::Sequence(_), NodeData::Clip(clip)) => {
                out.push(ActiveClip {
                    name: node.label.name.clone(),
                    time: clip.time,
                    single_play_left: clip
                        .playback(&node.kind)
                        .and_then(|playback| clip.single_play_left(playback, &state.params)),
                });
            }
            (NodeKind::GraphSwap, _) => {
                if let Some((swapped, _)) = view.swapped(NodeId(index as u32)) {
                    active_clips(swapped, out);
                }
            }
            _ => {}
        }
    }
}

/// The tag of the highest priority among the active state tagging nodes of `view` and of every
/// graph swapped into it; of equal priorities the first in node order. Which of two equal tags
/// vanilla takes is undetermined: `MeleeBehavior` tags 14 and 3 at priority 6 in sibling states
/// of `Melee_IdleLoc_SM`, both active while a transition between them runs, and nothing in the
/// data orders them.
pub(in crate::anim::behavior) fn active_state_tag(view: View<'_>) -> Option<StateTag> {
    let mut best: Option<StateTag> = None;
    for (index, (node, state)) in view.behavior.nodes.iter().zip(view.states).enumerate() {
        if !state.active {
            continue;
        }
        let candidate = match &node.kind {
            NodeKind::Wrapper { tag, .. } => *tag,
            NodeKind::GraphSwap => view
                .swapped(NodeId(index as u32))
                .and_then(|(swapped, _)| active_state_tag(swapped)),
            _ => None,
        };
        if let Some(candidate) = candidate
            && best.is_none_or(|best| candidate.priority > best.priority)
        {
            best = Some(candidate);
        }
    }
    best
}
