//! What the entry rule reads of a state machine and of a transition effect, from the compiled
//! graph: the graph file's own data, as the compiler decoded it, for machines of every graph an
//! entered path passes.

use super::graph::{CompiledBehavior, NodeId, NodeKind, StateNode, Transition, effect_params};

/// A transition of a state machine, as the file spells it.
#[derive(Clone, Debug, PartialEq)]
pub struct TransitionFacts {
    /// The event id the file wrote, `-1` for none.
    pub raw_event_id: i32,
    /// The event's name; `None` for an id outside the graph's events.
    pub event: Option<String>,
    pub to_state_id: i32,
    /// No condition, or the `disableCondition` flag.
    pub needs_no_condition: bool,
    pub global_wildcard: bool,
    pub local_wildcard: bool,
    pub allows_self_from_wildcard: bool,
    pub effect: Option<NodeId>,
    /// The state it aims at exists and is enabled.
    pub aims_at_an_enabled_state: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StateFacts {
    pub state_id: i32,
    pub enabled: bool,
    pub transitions: Vec<TransitionFacts>,
}

/// A state machine's states and wildcard transitions, with the index of the state it starts in.
/// A disabled transition is not there: the compiler drops it.
#[derive(Clone, Debug, PartialEq)]
pub struct MachineFacts {
    pub states: Vec<StateFacts>,
    pub start: usize,
    pub wildcards: Vec<TransitionFacts>,
}

/// What a transition effect is, as the compiler read it.
#[derive(Clone, Debug, PartialEq)]
pub enum EffectFacts {
    Blending {
        seconds: f32,
    },
    NotBlending {
        class: String,
    },
    /// A blending transition effect whose fields the compiler could not read.
    Unreadable,
}

const BLENDING_EFFECT: &str = "hkbBlendingTransitionEffect";

impl CompiledBehavior {
    /// The facts of the state machine `machine`, which starts in its state `start`; `None` for a
    /// node that is no state machine or a start outside its states.
    pub fn machine_facts(&self, machine: NodeId, start: usize) -> Option<MachineFacts> {
        let NodeKind::StateMachine(node) = &self.node(machine).kind else {
            return None;
        };
        let states: Vec<&StateNode> = node
            .states
            .iter()
            .filter_map(|&state| match &self.node(state).kind {
                NodeKind::State(info) => Some(info),
                _ => None,
            })
            .collect();
        if states.len() != node.states.len() || start >= states.len() {
            return None;
        }
        let aims_at_an_enabled_state = |transition: &Transition| {
            states
                .iter()
                .any(|state| state.state_id == transition.to_state_id && state.enabled)
        };
        let facts_of = |transition: &Transition| TransitionFacts {
            raw_event_id: transition.raw_event_id,
            event: transition
                .event
                .map(|event| self.names().event_name(event).to_owned()),
            to_state_id: transition.to_state_id,
            needs_no_condition: transition.ignore_condition || transition.condition.is_none(),
            global_wildcard: transition.global_wildcard,
            local_wildcard: transition.local_wildcard,
            allows_self_from_wildcard: transition.allow_self_from_wildcard,
            effect: transition.effect,
            aims_at_an_enabled_state: aims_at_an_enabled_state(transition),
        };
        Some(MachineFacts {
            states: states
                .iter()
                .map(|state| StateFacts {
                    state_id: state.state_id,
                    enabled: state.enabled,
                    transitions: state.transitions.iter().map(&facts_of).collect(),
                })
                .collect(),
            start,
            wildcards: node.wildcards.iter().map(&facts_of).collect(),
        })
    }

    /// What the transition effect node `effect` is.
    pub fn effect_facts(&self, effect: NodeId) -> EffectFacts {
        match &self.node(effect).kind {
            NodeKind::BlendingEffect(_) => EffectFacts::Blending {
                seconds: self.initial_param(effect, effect_params::DURATION),
            },
            NodeKind::Unsupported if self.class_of(effect) == BLENDING_EFFECT => {
                EffectFacts::Unreadable
            }
            _ => EffectFacts::NotBlending {
                class: self.class_of(effect).to_owned(),
            },
        }
    }

    /// What the compiler reported about the node `node` when it could not read it.
    pub fn issue_with(&self, node: NodeId) -> Option<String> {
        let label = &self.node(node).label;
        let file = self.file_of(node);
        self.report()
            .entries()
            .iter()
            .find(|entry| {
                entry.file == file
                    && entry
                        .node
                        .as_ref()
                        .is_some_and(|reported| reported.id == label.id)
            })
            .map(|entry| entry.issue.to_string())
    }
}
