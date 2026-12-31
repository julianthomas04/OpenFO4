//! The compiled, immutable form of a behavior and every graph it references: one node arena with
//! global ids. Runtime state lives in [`super::instance::BehaviorInstance`].

use super::clips::BoundClip;
use super::expr::{Expr, Statement};
use super::format::{
    BlendCurve, EffectEventMode, EffectSelfTransitionMode, EventRangeMode, ExpressionEventMode,
    PlaybackMode,
};
use super::names::{EventId, MaskId, NameTable, Value, ValueSlot, VariableId, VariableStore};
use super::report::{GraphReport, NodeLabel};
use crate::anim::pose_ops::BoneWeights;
use std::sync::Arc;

use crate::anim::skeleton::{Skeleton, Trs};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u32);

impl NodeId {
    pub(super) fn index(self) -> usize {
        self.0 as usize
    }
}

/// Copies a variable into a bindable member (`params[param]`) before the node runs.
#[derive(Clone, Copy, Debug)]
pub(super) struct InputBinding {
    pub param: usize,
    pub source: ValueSlot,
}

impl InputBinding {
    /// What the binding copies into its parameter: the source's scalar value, when it is finite.
    pub(super) fn value_in(&self, vars: &VariableStore) -> Option<f32> {
        vars.get(self.source)
            .as_scalar()
            .filter(|value| value.is_finite())
    }
}

/// Copies a node output (index into the class's output members) into a variable.
#[derive(Clone, Copy, Debug)]
pub(super) struct OutputBinding {
    pub output: usize,
    pub target: ValueSlot,
}

#[derive(Clone, Debug)]
pub(super) struct Node {
    pub label: NodeLabel,
    /// Index into [`CompiledBehavior::graph_files`].
    pub graph: usize,
    pub kind: NodeKind,
    /// Initial values of the class's bindable scalar members, in the order of [`members`].
    pub params: Vec<f32>,
    pub inputs: Vec<InputBinding>,
    pub outputs: Vec<OutputBinding>,
}

#[derive(Clone, Debug)]
pub(super) struct Trigger {
    pub local_time: f32,
    pub event: EventId,
    pub relative_to_end: bool,
    pub acyclic: bool,
}

#[derive(Clone, Debug)]
pub(super) struct ClipNode {
    pub animation: Option<String>,
    pub mode: PlaybackMode,
    pub triggers: Vec<Trigger>,
}

/// A clip of the model's own animation set, found by sequence name. Plays like a clip generator
/// without triggers; the playback mode follows the bound clip's cycle.
#[derive(Clone, Debug)]
pub(super) struct SequenceNode {
    pub sequence: Option<String>,
}

#[derive(Clone, Debug)]
pub(super) struct Transition {
    pub event: Option<EventId>,
    pub to_state_id: i32,
    pub condition: Option<NodeId>,
    pub effect: Option<NodeId>,
    pub ignore_condition: bool,
    pub allow_self_from_wildcard: bool,
    /// The event id the file wrote, `-1` for none; `event` is `None` for an id outside the events.
    pub raw_event_id: i32,
    pub global_wildcard: bool,
    pub local_wildcard: bool,
}

#[derive(Clone, Debug)]
pub(super) struct StateNode {
    /// The state's name, or `#<stateId>`, as reported in the active state path.
    pub path_name: Arc<str>,
    pub state_id: i32,
    pub generator: Option<NodeId>,
    pub transitions: Vec<Transition>,
    pub enter_events: Vec<EventId>,
    pub exit_events: Vec<EventId>,
    pub enabled: bool,
    /// The state's weight in a random start (`hkbStateMachineStateInfo::m_probability`).
    pub probability: f32,
}

/// Where a state machine starts when it activates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StartPolicy {
    /// The machine's `startStateId`.
    StateId,
    /// The state whose id the variable holds.
    Variable(VariableId),
    /// A random enabled state, weighted by the states' probabilities.
    Random,
}

/// Data that decides where a state machine starts and that the interpreter does not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IgnoredStart {
    /// `startStateMode` chooser.
    Chooser,
    /// A `startStateIdSelector`.
    Selector,
    /// `startStateMode` sync, with no scalar variable to sync to.
    SyncVariable,
}

#[derive(Clone, Debug)]
pub(super) struct StateMachineNode {
    pub states: Vec<NodeId>,
    pub wildcards: Vec<Transition>,
    pub change_event: Option<EventId>,
    pub max_fades: usize,
    pub start: StartPolicy,
    /// Set when the graph names a start the interpreter ignores, so `start` is a fallback.
    pub start_ignored: Option<IgnoredStart>,
}

#[derive(Clone, Debug)]
pub(super) struct BlenderNode {
    pub children: Vec<NodeId>,
    pub sync: bool,
    pub parametric: bool,
    pub cyclic: bool,
    pub keep_zero_weight_children_active: bool,
}

#[derive(Clone, Debug)]
pub(super) struct BlenderChildNode {
    pub generator: Option<NodeId>,
    pub mask: Option<MaskId>,
    /// A pointer variable bound to `boneWeights` replaces `mask` while it names a bone weight array.
    pub mask_binding: Option<ValueSlot>,
}

#[derive(Clone, Debug)]
pub(super) struct SelectorNode {
    pub generators: Vec<NodeId>,
    pub can_change_after_activate: bool,
    pub effect: Option<NodeId>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct BlendingEffectNode {
    pub self_transition: EffectSelfTransitionMode,
    pub event_mode: EffectEventMode,
    pub curve: BlendCurve,
}

#[derive(Clone, Debug)]
pub(super) struct ExpressionNode {
    pub statement: Statement,
    pub event_mode: ExpressionEventMode,
}

/// A state an active node tags its actor with; of several active tags, the highest priority wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct StateTag {
    pub state: i32,
    pub priority: i32,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct EventRangeNode {
    pub upper_bound: f32,
    pub event: Option<EventId>,
    pub mode: EventRangeMode,
}

#[derive(Clone, Debug)]
pub(super) enum NodeKind {
    Clip(ClipNode),
    Sequence(SequenceNode),
    StateMachine(StateMachineNode),
    State(StateNode),
    Blender(BlenderNode),
    BlenderChild(BlenderChildNode),
    /// Per-bone override of a default pose: each child replaces the bones its weights select.
    BoneSwitch {
        default: Option<NodeId>,
        children: Vec<NodeId>,
    },
    BoneSwitchChild(BlenderChildNode),
    Selector(SelectorNode),
    ModifierGenerator {
        modifier: Option<NodeId>,
        generator: Option<NodeId>,
    },
    /// A generator that passes its child through: animation or state tagging, or a resolved
    /// behavior reference.
    Wrapper {
        generator: Option<NodeId>,
        /// The state a `BSiStateTaggingGenerator` tags while it is active.
        tag: Option<StateTag>,
    },
    ReferencePose,
    /// Filled at runtime with a separately compiled behavior; see `BehaviorInstance::swap_graph`.
    GraphSwap,
    /// A default pose plus an additive clip whose time follows a variable (e.g. aim pitch).
    OffsetAnimation {
        default: Option<NodeId>,
        offset_clip: Option<NodeId>,
    },
    /// A blender whose blend can be frozen, then cross-faded to its new value on an event.
    CyclicBlendTransition {
        blender: Option<NodeId>,
        freeze: Option<EventId>,
        cross_blend: Option<EventId>,
        curve: BlendCurve,
    },
    BlendingEffect(BlendingEffectNode),
    Condition(Expr),
    BoneWeights,
    BoneIndices,
    ModifierList {
        modifiers: Vec<NodeId>,
    },
    EventDriven {
        modifier: Option<NodeId>,
        activate: Option<EventId>,
        deactivate: Option<EventId>,
        active_by_default: bool,
    },
    Timer {
        alarm: Option<EventId>,
        repeat: bool,
    },
    EvaluateExpression(Vec<ExpressionNode>),
    Damping {
        scalar: bool,
    },
    InterpValue,
    IsActive,
    EventOnFalseToTrue([Option<EventId>; 3]),
    EventOnDeactivate(Option<EventId>),
    ModifyOnce {
        on_activate: Option<NodeId>,
        on_deactivate: Option<NodeId>,
    },
    AssignVariables,
    EventEveryN {
        check: Option<EventId>,
        send: Option<EventId>,
    },
    EventsFromRange(Vec<EventRangeNode>),
    /// IK, look-at, jiggle and similar pose refinements: active, but leave the pose unchanged.
    PoseRefinement,
    /// A class the interpreter cannot run; a generator yields no pose, a modifier does nothing.
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Role {
    Generator,
    Modifier,
    State,
    BlenderChild,
    Effect,
    Condition,
    BoneWeights,
    /// Unsupported nodes fit any slot; they were reported when compiled.
    Any,
}

impl Role {
    pub fn describe(self) -> &'static str {
        match self {
            Self::Generator => "generator",
            Self::Modifier => "modifier",
            Self::State => "state",
            Self::BlenderChild => "blender child",
            Self::Effect => "transition effect",
            Self::Condition => "condition",
            Self::BoneWeights => "bone weight array",
            Self::Any => "node",
        }
    }
}

impl EnteredPath {
    pub(super) fn ending(machines: Vec<EnteredMachine>, end: PathEnd) -> Self {
        Self { machines, end }
    }
}

impl NodeKind {
    pub fn role(&self) -> Role {
        match self {
            Self::Clip(_)
            | Self::Sequence(_)
            | Self::StateMachine(_)
            | Self::Blender(_)
            | Self::BoneSwitch { .. }
            | Self::Selector(_)
            | Self::ModifierGenerator { .. }
            | Self::Wrapper { .. }
            | Self::ReferencePose
            | Self::GraphSwap
            | Self::OffsetAnimation { .. }
            | Self::CyclicBlendTransition { .. } => Role::Generator,
            Self::State(_) => Role::State,
            Self::BlenderChild(_) | Self::BoneSwitchChild(_) => Role::BlenderChild,
            Self::BlendingEffect(_) => Role::Effect,
            Self::Condition(_) => Role::Condition,
            Self::BoneWeights | Self::BoneIndices => Role::BoneWeights,
            Self::ModifierList { .. }
            | Self::EventDriven { .. }
            | Self::Timer { .. }
            | Self::EvaluateExpression(_)
            | Self::Damping { .. }
            | Self::InterpValue
            | Self::IsActive
            | Self::EventOnFalseToTrue(_)
            | Self::EventOnDeactivate(_)
            | Self::ModifyOnce { .. }
            | Self::AssignVariables
            | Self::EventEveryN { .. }
            | Self::EventsFromRange(_)
            | Self::PoseRefinement => Role::Modifier,
            Self::Unsupported => Role::Any,
        }
    }

    /// The generator a single-child generator passes through: the child of a modifier generator or
    /// of a wrapper (animation or state tagging, a resolved behavior reference), the default of an
    /// offset animation or bone switch, the blender of a cyclic blend transition.
    pub fn single_child(&self) -> Option<NodeId> {
        match self {
            Self::ModifierGenerator { generator, .. } | Self::Wrapper { generator, .. } => {
                *generator
            }
            Self::OffsetAnimation { default, .. } | Self::BoneSwitch { default, .. } => *default,
            Self::CyclicBlendTransition { blender, .. } => *blender,
            _ => None,
        }
    }

    /// Whether this node passes one child through, whether or not it has one.
    pub fn is_single_child_generator(&self) -> bool {
        matches!(
            self,
            Self::ModifierGenerator { .. }
                | Self::Wrapper { .. }
                | Self::OffsetAnimation { .. }
                | Self::BoneSwitch { .. }
                | Self::CyclicBlendTransition { .. }
        )
    }

    /// Every node this node refers to, with the role the reference requires.
    pub fn references(&self) -> Vec<(&'static str, NodeId, Role)> {
        let mut refs = Vec::new();
        let mut add = |member: &'static str, id: Option<NodeId>, role: Role| {
            if let Some(id) = id {
                refs.push((member, id, role));
            }
        };
        match self {
            Self::StateMachine(machine) => {
                for &state in &machine.states {
                    add("states", Some(state), Role::State);
                }
                for transition in &machine.wildcards {
                    add("wildcardTransitions", transition.condition, Role::Condition);
                    add("wildcardTransitions", transition.effect, Role::Effect);
                }
            }
            Self::State(state) => {
                add("generator", state.generator, Role::Generator);
                for transition in &state.transitions {
                    add("transitions", transition.condition, Role::Condition);
                    add("transitions", transition.effect, Role::Effect);
                }
            }
            Self::Blender(blender) => {
                for &child in &blender.children {
                    add("children", Some(child), Role::BlenderChild);
                }
            }
            Self::BlenderChild(child) | Self::BoneSwitchChild(child) => {
                add("generator", child.generator, Role::Generator);
            }
            Self::BoneSwitch { default, children } => {
                add("defaultGenerator", *default, Role::Generator);
                for &child in children {
                    add("children", Some(child), Role::BlenderChild);
                }
            }
            Self::Selector(selector) => {
                for &generator in &selector.generators {
                    add("generators", Some(generator), Role::Generator);
                }
                add(
                    "generatorChangedTransitionEffect",
                    selector.effect,
                    Role::Effect,
                );
            }
            Self::ModifierGenerator {
                modifier,
                generator,
            } => {
                add("modifier", *modifier, Role::Modifier);
                add("generator", *generator, Role::Generator);
            }
            Self::Wrapper { generator, .. } => add("generator", *generator, Role::Generator),
            Self::OffsetAnimation {
                default,
                offset_clip,
            } => {
                add("defaultGenerator", *default, Role::Generator);
                add("offsetClipGenerator", *offset_clip, Role::Generator);
            }
            Self::CyclicBlendTransition { blender, .. } => {
                add("blenderGenerator", *blender, Role::Generator);
            }
            Self::ModifierList { modifiers } => {
                for &modifier in modifiers {
                    add("modifiers", Some(modifier), Role::Modifier);
                }
            }
            Self::EventDriven { modifier, .. } => add("modifier", *modifier, Role::Modifier),
            Self::ModifyOnce {
                on_activate,
                on_deactivate,
            } => {
                add("onActivateModifier", *on_activate, Role::Modifier);
                add("onDeactivateModifier", *on_deactivate, Role::Modifier);
            }
            _ => {}
        }
        refs
    }
}

/// Bindable members of each class, as (inputs, outputs). Inputs are the node's `params`.
pub(super) fn members(kind: &NodeKind) -> (&'static [&'static str], &'static [&'static str]) {
    match kind {
        NodeKind::Clip(_) => (clip_params::MEMBERS, &[]),
        NodeKind::StateMachine(_) => (state_machine_params::MEMBERS, &[]),
        NodeKind::Blender(_) => (blender_params::MEMBERS, &[]),
        NodeKind::BlenderChild(_) => (blender_child_params::MEMBERS, &[]),
        NodeKind::Selector(_) => (selector_params::MEMBERS, &[]),
        NodeKind::BlendingEffect(_) => (effect_params::MEMBERS, &[]),
        NodeKind::ModifierList { .. }
        | NodeKind::EventDriven { .. }
        | NodeKind::EvaluateExpression(_)
        | NodeKind::EventOnDeactivate(_)
        | NodeKind::ModifyOnce { .. } => (&["enable"], &[]),
        NodeKind::Timer { .. } => (timer_params::MEMBERS, &[]),
        NodeKind::Damping { .. } => (damping_params::MEMBERS, damping_params::OUTPUTS),
        NodeKind::InterpValue => (interp_params::MEMBERS, interp_params::OUTPUTS),
        NodeKind::OffsetAnimation { .. } => (offset_params::MEMBERS, &[]),
        NodeKind::CyclicBlendTransition { .. } => (cyclic_params::MEMBERS, &[]),
        NodeKind::IsActive => (is_active_params::MEMBERS, is_active_params::OUTPUTS),
        NodeKind::EventOnFalseToTrue(_) => (false_to_true_params::MEMBERS, &[]),
        NodeKind::AssignVariables => (assign_params::MEMBERS, assign_params::OUTPUTS),
        NodeKind::EventEveryN { .. } => (every_n_params::MEMBERS, &[]),
        NodeKind::EventsFromRange(_) => (range_params::MEMBERS, &[]),
        NodeKind::Sequence(_)
        | NodeKind::State(_)
        | NodeKind::BoneSwitch { .. }
        | NodeKind::BoneSwitchChild(_)
        | NodeKind::ModifierGenerator { .. }
        | NodeKind::Wrapper { .. }
        | NodeKind::ReferencePose
        | NodeKind::GraphSwap
        | NodeKind::Condition(_)
        | NodeKind::BoneWeights
        | NodeKind::BoneIndices
        | NodeKind::PoseRefinement
        | NodeKind::Unsupported => (&[], &[]),
    }
}

/// Every modifier has `enable` as its first input.
pub(super) const ENABLE: usize = 0;

pub(super) mod clip_params {
    pub const MEMBERS: &[&str] = &[
        "playbackSpeed",
        "cropStartAmountLocalTime",
        "cropEndAmountLocalTime",
        "startTime",
        "enforcedDuration",
        "userControlledTimeFraction",
    ];
    pub const SPEED: usize = 0;
    pub const CROP_START: usize = 1;
    pub const CROP_END: usize = 2;
    pub const START_TIME: usize = 3;
    pub const ENFORCED_DURATION: usize = 4;
    pub const USER_FRACTION: usize = 5;
    /// Members of a node that has no such members of its own (a sequence): full speed, no crop,
    /// from the start.
    pub const UNBOUND_DEFAULTS: [f32; 6] = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0];
}

pub(super) mod state_machine_params {
    pub const MEMBERS: &[&str] = &["startStateId"];
    pub const START_STATE_ID: usize = 0;
}

pub(super) mod blender_params {
    pub const MEMBERS: &[&str] = &[
        "blendParameter",
        "referencePoseWeightThreshold",
        "minCyclicBlendParameter",
        "maxCyclicBlendParameter",
        "indexOfSyncMasterChild",
    ];
    pub const BLEND_PARAMETER: usize = 0;
    pub const REFERENCE_THRESHOLD: usize = 1;
    pub const MIN_CYCLIC: usize = 2;
    pub const MAX_CYCLIC: usize = 3;
    pub const SYNC_MASTER: usize = 4;
}

pub(super) mod blender_child_params {
    pub const MEMBERS: &[&str] = &["weight", "worldFromModelWeight"];
    pub const WEIGHT: usize = 0;
}

/// Pointer members that select a bone weight array: a bound pointer variable replaces the authored
/// array while it names one.
pub(super) const BLENDER_CHILD_MASK_MEMBER: &str = "boneWeights";
pub(super) const BONE_SWITCH_MASK_MEMBER: &str = "spBoneWeight";

pub(super) mod selector_params {
    pub const MEMBERS: &[&str] = &["selectedGeneratorIndex"];
    pub const SELECTED: usize = 0;
}

pub(super) mod effect_params {
    pub const MEMBERS: &[&str] = &["duration"];
    pub const DURATION: usize = 0;
}

pub(super) mod timer_params {
    pub const MEMBERS: &[&str] = &["enable", "alarmTimeSeconds"];
    pub const ALARM_TIME: usize = 1;
}

pub(super) mod damping_params {
    pub const MEMBERS: &[&str] = &["enable", "kP", "kI", "kD", "rawValue"];
    pub const OUTPUTS: &[&str] = &["dampedValue"];
    pub const KP: usize = 1;
    pub const KI: usize = 2;
    pub const KD: usize = 3;
    pub const RAW: usize = 4;
}

pub(super) mod interp_params {
    pub const MEMBERS: &[&str] = &["enable", "source", "target", "gain"];
    pub const OUTPUTS: &[&str] = &["result"];
    pub const SOURCE: usize = 1;
    pub const TARGET: usize = 2;
    pub const GAIN: usize = 3;
}

pub(super) mod offset_params {
    pub const MEMBERS: &[&str] = &["fOffsetVariable", "fOffsetRangeStart", "fOffsetRangeEnd"];
    pub const VARIABLE: usize = 0;
    pub const RANGE_START: usize = 1;
    pub const RANGE_END: usize = 2;
}

pub(super) mod cyclic_params {
    pub const MEMBERS: &[&str] = &["fTransitionDuration"];
    pub const DURATION: usize = 0;
}

pub(super) mod is_active_params {
    pub const MEMBERS: &[&str] = &[
        "enable",
        "bInvertActive0",
        "bInvertActive1",
        "bInvertActive2",
        "bInvertActive3",
        "bInvertActive4",
    ];
    pub const OUTPUTS: &[&str] = &[
        "bIsActive0",
        "bIsActive1",
        "bIsActive2",
        "bIsActive3",
        "bIsActive4",
    ];
    pub const FIRST_INVERT: usize = 1;
}

pub(super) mod false_to_true_params {
    pub const MEMBERS: &[&str] = &[
        "enable",
        "bEnableEvent1",
        "bVariableToTest1",
        "bEnableEvent2",
        "bVariableToTest2",
        "bEnableEvent3",
        "bVariableToTest3",
    ];

    /// Params of slot `slot` (0-based): (enable, value under test).
    pub fn slot(slot: usize) -> (usize, usize) {
        (1 + 2 * slot, 2 + 2 * slot)
    }
}

pub(super) mod assign_params {
    pub const MEMBERS: &[&str] = &[
        "enable",
        "floatValue1",
        "floatValue2",
        "floatValue3",
        "floatValue4",
        "intValue1",
        "intValue2",
        "intValue3",
        "intValue4",
    ];
    pub const OUTPUTS: &[&str] = &[
        "floatVariable1",
        "floatVariable2",
        "floatVariable3",
        "floatVariable4",
        "intVariable1",
        "intVariable2",
        "intVariable3",
        "intVariable4",
    ];
}

pub(super) mod every_n_params {
    pub const MEMBERS: &[&str] = &[
        "enable",
        "numberOfEventsBeforeSend",
        "minimumNumberOfEventsBeforeSend",
        "randomizeNumberOfEvents",
    ];
    pub const COUNT: usize = 1;
    pub const MINIMUM: usize = 2;
    pub const RANDOMIZE: usize = 3;
}

pub(super) mod range_params {
    pub const MEMBERS: &[&str] = &["enable", "inputValue", "lowerBound"];
    pub const INPUT: usize = 1;
    pub const LOWER_BOUND: usize = 2;
}

/// The payloads of one event name that the graph's files carry and the runtime never delivers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DroppedPayload {
    pub event: String,
    pub count: usize,
    /// The first payload met, in file and node order.
    pub example: String,
}

/// A state machine on an entered path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnteredMachine {
    pub node: NodeId,
    /// Index into [`CompiledBehavior::graph_files`] of the graph the machine belongs to.
    pub graph: usize,
    pub start: MachineStart,
}

/// Where a state machine starts before anything has run, as the interpreter decides it from the
/// graph's initial values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MachineStart {
    /// The index of the start state in the machine's states.
    At(usize),
    /// The graph names a start the interpreter ignores.
    Ignored(IgnoredStart),
    /// The start state id, from the configuration, a bound variable or a sync variable, names no
    /// state: the interpreter then falls back to the first state.
    UnknownId(i32),
    /// The start state is drawn when the machine activates.
    Drawn,
    NoStates,
}

/// Where an entered path stops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathEnd {
    Clip(NodeId),
    /// A node that passes its child through has none, as a behavior reference that did not resolve.
    NoGenerator(NodeId),
    /// A node the walk does not pass through: several children, a graph swap, a node the compiler
    /// could not read.
    NotFollowed(NodeId),
    /// A state machine whose start is not [`MachineStart::At`]; its `start` says why.
    StartNotFollowed(NodeId),
    /// The path met a node twice.
    Loop,
}

/// The state machines an entered path passes, outermost first, and where it stops.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnteredPath {
    pub machines: Vec<EnteredMachine>,
    pub end: PathEnd,
}

/// What a clip generator plays.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipFacts {
    pub mode: PlaybackMode,
    pub animation: Option<String>,
    /// `playbackSpeed` as the graph starts: a bound variable's initial value, else the node's own.
    pub speed: f32,
}

/// A behavior compiled for one skeleton: the root graph plus every graph it references.
#[derive(Clone, Debug)]
pub struct CompiledBehavior {
    pub(super) nodes: Vec<Node>,
    pub(super) graph_files: Vec<String>,
    pub(super) root: NodeId,
    pub(super) names: NameTable,
    pub(super) initial_values: VariableStore,
    /// The variables this behavior's own files declare, sorted. A swap puts every other variable
    /// back to its initial value.
    pub(super) declared_variables: Vec<VariableId>,
    pub(super) masks: Vec<BoneWeights>,
    pub(super) rest_pose: Vec<Trs>,
    pub(super) skeleton: Arc<Skeleton>,
    /// What `eventMode: default` was resolved to; swapped-in graphs use the same.
    pub(super) default_event_mode: EffectEventMode,
    pub(super) report: GraphReport,
    pub(super) dropped_payloads: Vec<DroppedPayload>,
}

impl CompiledBehavior {
    pub fn names(&self) -> &NameTable {
        &self.names
    }

    /// The value the graph declares for the variable before anything writes it; `None` for an id
    /// the graph has no slot for.
    pub fn initial_value(&self, id: VariableId) -> Option<Value> {
        self.initial_values.get_variable(id)
    }

    /// Load-time problems: unsupported classes, unknown names, expression errors and the like.
    pub fn report(&self) -> &GraphReport {
        &self.report
    }

    /// The event payloads the graph's files carry, one entry per event name in name order. The
    /// runtime raises bare events, so none of them is delivered.
    pub fn dropped_payloads(&self) -> &[DroppedPayload] {
        &self.dropped_payloads
    }

    /// One warning per event name that carries payloads, naming owner.
    pub fn log_dropped_payloads(&self, owner: &str) {
        for dropped in &self.dropped_payloads {
            tracing::warn!(
                "behavior: {owner}: {} payloads of the event '{}' are not delivered, e.g. '{}'",
                dropped.count,
                dropped.event,
                dropped.example
            );
        }
    }

    pub fn joint_count(&self) -> usize {
        self.rest_pose.len()
    }

    /// The skeleton the behavior was compiled for; poses follow its joint order.
    pub fn skeleton(&self) -> &Arc<Skeleton> {
        &self.skeleton
    }

    /// Source files of the root graph and of every referenced graph instance, root first.
    pub fn graph_files(&self) -> &[String] {
        &self.graph_files
    }

    /// The root generator of the root graph.
    pub fn root(&self) -> NodeId {
        self.root
    }

    /// What `from` leads to before anything runs: through single-child generators and each state
    /// machine's start state, the way the runtime walks them. Nothing is swapped in.
    pub fn entered_path(&self, from: NodeId) -> EnteredPath {
        super::runtime::entered_path(self, from)
    }

    /// The clip generator `from` comes down to along [`Self::entered_path`].
    pub fn clip_behind(&self, from: NodeId) -> Option<NodeId> {
        match self.entered_path(from).end {
            PathEnd::Clip(clip) => Some(clip),
            _ => None,
        }
    }

    /// The playback mode and raw animation name of the clip generator `clip`.
    pub fn clip_facts(&self, clip: NodeId) -> Option<ClipFacts> {
        match &self.node(clip).kind {
            NodeKind::Clip(node) => Some(ClipFacts {
                mode: node.mode,
                animation: node.animation.clone(),
                speed: self.initial_param(clip, clip_params::SPEED),
            }),
            _ => None,
        }
    }

    /// Whether the clip generator `clip` plays `bound` forwards from the parameters the graph
    /// starts with, which is what lets a single-play clip end: the runtime's own answer.
    pub fn plays_forwards(&self, clip: NodeId, bound: &BoundClip) -> bool {
        super::runtime::plays_forwards(self, clip, bound)
    }

    /// The class the file gave the node.
    pub fn class_of(&self, id: NodeId) -> &str {
        &self.node(id).label.class
    }

    /// Index into [`Self::graph_files`] of the graph the node belongs to.
    pub fn graph_of(&self, id: NodeId) -> usize {
        self.node(id).graph
    }

    /// Whether the state machine `machine`, in its start state, takes `event` through a transition
    /// that needs no condition: the state's own transitions and the machine's wildcards, as the
    /// runtime offers them.
    pub fn takes_event_without_condition(&self, machine: NodeId, event: &str) -> bool {
        super::runtime::takes_event_without_condition(self, machine, event)
    }

    /// A parameter of the node as the graph starts: the value a bound variable holds before
    /// anything writes it, as `apply_inputs` copies it into the parameter, else the node's own.
    pub(super) fn initial_param(&self, id: NodeId, param: usize) -> f32 {
        let node = self.node(id);
        node.inputs
            .iter()
            .filter(|binding| binding.param == param)
            .find_map(|binding| binding.value_in(&self.initial_values))
            .unwrap_or(node.params[param])
    }

    pub(super) fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.index()]
    }

    pub(super) fn file_of(&self, id: NodeId) -> &str {
        &self.graph_files[self.node(id).graph]
    }
}
