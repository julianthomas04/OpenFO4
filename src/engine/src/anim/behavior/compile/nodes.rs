//! Per-class decoding of raw nodes into typed [`NodeKind`]s with their initial bindable members.

use serde::de::DeserializeOwned;
use serde_json::Value as JsonValue;

use super::super::expr::{AssignTarget, parse_condition, parse_statement};
use super::super::format::{
    AssignVariablesModifierFields, BehaviorReferenceFields, BlendCurve, BlenderChildFields,
    BlenderGeneratorFields, BlendingEndMode, BlendingTransitionEffectFields,
    BoneSwitchBoneDataFields, BoneSwitchFields, BoneWeightArrayFields, ClipGeneratorFields,
    CyclicBlendTransitionFields, DampingModifierFields, EffectEventMode,
    EvaluateExpressionModifierFields, EventDrivenModifierFields, EventEveryNEventsModifierFields,
    EventOnDeactivateModifierFields, EventOnFalseToTrueModifierFields,
    EventsFromRangeModifierFields, ExpressionConditionFields, ExpressionData,
    GamebryoSequenceGeneratorFields, InterpValueModifierFields, IsActiveModifierFields,
    ManualSelectorFields, ModifierGeneratorFields, ModifierListFields, ModifyOnceModifierFields,
    OffsetAnimationFields, RawNode, RawTransition, StartStateMode, StateInfoFields,
    StateMachineFields, StateTaggingFields, TimerModifierFields, WrappedGeneratorFields,
};
use super::super::graph::{
    BlenderChildNode, BlenderNode, BlendingEffectNode, ClipNode, EventRangeNode, ExpressionNode,
    IgnoredStart, Node, NodeKind, SelectorNode, SequenceNode, StartPolicy, StateMachineNode,
    StateNode, StateTag, Transition, Trigger, clip_params,
};
use super::super::names::{MaskId, ValueSlot, VariableId};
use super::super::report::{Issue, NodeLabel};
use super::scope::GraphScope;
use super::{Compiler, label};

const REFERENCE_POSE: &str = "hkbReferencePoseGenerator";

/// Modifiers that only refine the final pose (IK, look-at, secondary motion). They run as no-ops.
const POSE_REFINEMENT_CLASSES: &[&str] = &[
    "hkbHandIkControlsModifier",
    "hkbHandIkModifier",
    "hkbFootIkControlsModifier",
    "hkbFootIkModifier",
    "hkbGetHandleOnBoneModifier",
    "hkbLookAtModifier",
    "BSLookAtModifier",
    "BSDirectAtModifier",
    "hkbTwistModifier",
    "hkbKeyframeBonesModifier",
    "hkbRotateCharacterModifier",
    "hkbComputeAddBoneAnimModifier",
    "BSComputeAddBoneAnimModifier",
    "hkbJigglerModifier",
    "hkbJigglerGroup",
    "hkbPoweredRagdollControlsModifier",
    "hkbRigidBodyRagdollControlsModifier",
];

enum DecodeError {
    UnknownClass,
    Opaque,
    Malformed(serde_json::Error),
}

fn parse<T: DeserializeOwned>(fields: Option<&JsonValue>) -> Result<T, DecodeError> {
    let fields = fields.ok_or(DecodeError::Opaque)?;
    T::deserialize(fields).map_err(DecodeError::Malformed)
}

fn flag(value: bool) -> f32 {
    if value { 1.0 } else { 0.0 }
}

/// Reports every flag outside `understood`; those flags change nothing at runtime.
fn report_ignored_flags(
    flags: &[String],
    understood: &[&str],
    what: &str,
    issues: &mut Vec<Issue>,
) {
    for flag in flags {
        if !understood.contains(&flag.as_str()) {
            issues.push(Issue::IgnoredFeature {
                feature: format!("{what} flag {flag}"),
            });
        }
    }
}

fn ignored(feature: impl Into<String>, issues: &mut Vec<Issue>) {
    issues.push(Issue::IgnoredFeature {
        feature: feature.into(),
    });
}

/// Transition flags that are honoured, or that only matter for features the interpreter never
/// triggers (returning to the previous state, random transitions).
const UNDERSTOOD_TRANSITION_FLAGS: &[&str] = &[
    "disabled",
    "disableCondition",
    "allowSelfTransitionByTransitionFromAnyState",
    "isGlobalWildcard",
    "isLocalWildcard",
    "disallowReturnToPreviousState",
    "disallowRandomTransition",
];

/// `None` for a disabled transition.
fn transition(
    scope: &GraphScope<'_>,
    raw: &RawTransition,
    issues: &mut Vec<Issue>,
) -> Option<Transition> {
    let has = |name: &str| raw.flags.iter().any(|flag| flag == name);
    if has("disabled") {
        return None;
    }
    report_ignored_flags(
        &raw.flags,
        UNDERSTOOD_TRANSITION_FLAGS,
        "transition",
        issues,
    );
    Some(Transition {
        event: scope.event(raw.event_id, issues),
        to_state_id: raw.to_state_id,
        condition: scope.node(raw.condition, issues),
        effect: scope.node(raw.transition, issues),
        ignore_condition: has("disableCondition"),
        allow_self_from_wildcard: has("allowSelfTransitionByTransitionFromAnyState"),
        raw_event_id: raw.event_id,
        global_wildcard: has("isGlobalWildcard"),
        local_wildcard: has("isLocalWildcard"),
    })
}

fn transitions(
    scope: &GraphScope<'_>,
    raw: &[RawTransition],
    issues: &mut Vec<Issue>,
) -> Vec<Transition> {
    raw.iter()
        .filter_map(|raw| transition(scope, raw, issues))
        .collect()
}

type Decoded = (NodeKind, Vec<f32>);

impl Compiler<'_> {
    /// Compiles every `hkbBoneWeightArray` of the file first, so pointer variables and blender
    /// children can name them by local id.
    pub(super) fn compile_bone_weight_arrays(&mut self, scope: &mut GraphScope<'_>) {
        for raw in &scope.file.nodes {
            if raw.class != "hkbBoneWeightArray" {
                continue;
            }
            match parse::<BoneWeightArrayFields>(raw.fields.as_ref()) {
                Ok(fields) => {
                    let mask = self.mask(&scope.file.file, Some(&label(raw)), &fields.bone_weights);
                    scope.masks.insert(raw.id, mask);
                }
                Err(DecodeError::Malformed(error)) => self.report(
                    scope,
                    &label(raw),
                    Issue::MalformedNode {
                        error: error.to_string(),
                    },
                ),
                Err(DecodeError::Opaque | DecodeError::UnknownClass) => self.report(
                    scope,
                    &label(raw),
                    Issue::OpaqueNode {
                        class: raw.class.clone(),
                    },
                ),
            }
        }
    }

    pub(super) fn compile_node(&mut self, scope: &GraphScope<'_>, raw: &RawNode) -> Node {
        let label = label(raw);
        let mut issues = Vec::new();
        let (kind, params) = self.compile_kind(scope, raw, &label, &mut issues);
        let mut node = Node {
            label,
            graph: scope.graph,
            kind,
            params,
            inputs: Vec::new(),
            outputs: Vec::new(),
        };
        if !matches!(node.kind, NodeKind::Unsupported | NodeKind::PoseRefinement) {
            super::bindings::compile_bindings(scope, raw, &mut node, &mut issues);
        }
        for issue in issues {
            self.report(scope, &node.label, issue);
        }
        node
    }

    fn compile_kind(
        &mut self,
        scope: &GraphScope<'_>,
        raw: &RawNode,
        label: &NodeLabel,
        issues: &mut Vec<Issue>,
    ) -> Decoded {
        let class = raw.class.as_str();
        if class == REFERENCE_POSE {
            return (NodeKind::ReferencePose, Vec::new());
        }
        if POSE_REFINEMENT_CLASSES.contains(&class) {
            issues.push(Issue::PoseRefinementSkipped {
                class: class.to_owned(),
            });
            return (NodeKind::PoseRefinement, Vec::new());
        }
        match self.decode(scope, raw, label, issues) {
            Ok(decoded) => decoded,
            Err(error) => {
                issues.push(match error {
                    DecodeError::UnknownClass => Issue::UnsupportedClass {
                        class: class.to_owned(),
                    },
                    DecodeError::Opaque => Issue::OpaqueNode {
                        class: class.to_owned(),
                    },
                    DecodeError::Malformed(error) => Issue::MalformedNode {
                        error: error.to_string(),
                    },
                });
                (NodeKind::Unsupported, Vec::new())
            }
        }
    }

    fn decode(
        &mut self,
        scope: &GraphScope<'_>,
        raw: &RawNode,
        label: &NodeLabel,
        issues: &mut Vec<Issue>,
    ) -> Result<Decoded, DecodeError> {
        let fields = raw.fields.as_ref();
        Ok(match raw.class.as_str() {
            "hkbClipGenerator" => clip(scope, &parse(fields)?, issues),
            "BGSGamebryoSequenceGenerator" => sequence(&parse(fields)?, issues),
            "hkbStateMachine" => state_machine(scope, &parse(fields)?, issues),
            "hkbStateMachineStateInfo" => {
                state(scope, raw.name.as_deref(), &parse(fields)?, issues)
            }
            "hkbBlenderGenerator" => blender(scope, &parse(fields)?, issues),
            "hkbBlenderGeneratorChild" => blender_child(scope, &parse(fields)?, issues),
            "hkbManualSelectorGenerator" => selector(scope, &parse(fields)?, issues),
            "hkbModifierGenerator" => {
                let f: ModifierGeneratorFields = parse(fields)?;
                let kind = NodeKind::ModifierGenerator {
                    modifier: scope.node(f.modifier, issues),
                    generator: scope.node(f.generator, issues),
                };
                (kind, Vec::new())
            }
            "DynamicAnimationTaggingGenerator" => {
                let f: WrappedGeneratorFields = parse(fields)?;
                let generator = scope.node(f.generator, issues);
                (
                    NodeKind::Wrapper {
                        generator,
                        tag: None,
                    },
                    Vec::new(),
                )
            }
            "BSiStateTaggingGenerator" => {
                let f: StateTaggingFields = parse(fields)?;
                let kind = NodeKind::Wrapper {
                    generator: scope.node(f.default_generator, issues),
                    tag: Some(StateTag {
                        state: f.i_state_to_set_as,
                        priority: f.i_priority_to_set_as,
                    }),
                };
                (kind, Vec::new())
            }
            "BSBoneSwitchGenerator" => {
                let f: BoneSwitchFields = parse(fields)?;
                let kind = NodeKind::BoneSwitch {
                    default: scope.node(f.default_generator, issues),
                    children: scope.nodes(&f.children, issues),
                };
                (kind, Vec::new())
            }
            "BSBoneSwitchGeneratorBoneData" => {
                let f: BoneSwitchBoneDataFields = parse(fields)?;
                let child = BlenderChildNode {
                    generator: scope.node(f.generator, issues),
                    mask: bone_weight_mask(scope, f.bone_weights, issues),
                    mask_binding: None,
                };
                (NodeKind::BoneSwitchChild(child), Vec::new())
            }
            "BSBehaviorGraphSwapGenerator" => (NodeKind::GraphSwap, Vec::new()),
            "BSOffsetAnimationGenerator" => {
                let f: OffsetAnimationFields = parse(fields)?;
                let kind = NodeKind::OffsetAnimation {
                    default: scope.node(f.default_generator, issues),
                    offset_clip: scope.node(f.offset_clip_generator, issues),
                };
                let params = vec![f.offset_variable, f.offset_range_start, f.offset_range_end];
                (kind, params)
            }
            "BSCyclicBlendTransitionGenerator" => {
                let f: CyclicBlendTransitionFields = parse(fields)?;
                let kind = NodeKind::CyclicBlendTransition {
                    blender: scope.node(f.blender_generator, issues),
                    freeze: scope.raw_event(f.event_to_freeze_blend_value.as_ref(), issues),
                    cross_blend: scope.raw_event(f.event_to_cross_blend.as_ref(), issues),
                    curve: supported_curve(f.blend_curve, issues),
                };
                (kind, vec![f.transition_duration])
            }
            "BSInterpValueModifier" => {
                let f: InterpValueModifierFields = parse(fields)?;
                (
                    NodeKind::InterpValue,
                    vec![flag(f.enable), f.source, f.target, f.gain],
                )
            }
            "hkbBehaviorReferenceGenerator" => {
                let f: BehaviorReferenceFields = parse(fields)?;
                let generator = self.compile_reference(scope, label, &f.behavior_name);
                (
                    NodeKind::Wrapper {
                        generator,
                        tag: None,
                    },
                    Vec::new(),
                )
            }
            "hkbBlendingTransitionEffect" => {
                blending_effect(&parse(fields)?, self.default_event_mode, issues)
            }
            "hkbExpressionCondition" => {
                let f: ExpressionConditionFields = parse(fields)?;
                match parse_condition(&f.expression, |name| scope.identifier(name)) {
                    Ok(expr) => (NodeKind::Condition(expr), Vec::new()),
                    Err(error) => {
                        issues.push(Issue::Expression {
                            expression: f.expression,
                            error: error.to_string(),
                        });
                        (NodeKind::Unsupported, Vec::new())
                    }
                }
            }
            "hkbBoneWeightArray" => {
                let kind = if scope.masks.contains_key(&raw.id) {
                    NodeKind::BoneWeights
                } else {
                    NodeKind::Unsupported
                };
                (kind, Vec::new())
            }
            "hkbBoneIndexArray" => {
                fields.ok_or(DecodeError::Opaque)?;
                (NodeKind::BoneIndices, Vec::new())
            }
            "hkbModifierList" => {
                let f: ModifierListFields = parse(fields)?;
                let modifiers = scope.nodes(&f.modifiers, issues);
                (NodeKind::ModifierList { modifiers }, vec![flag(f.enable)])
            }
            "hkbEventDrivenModifier" => {
                let f: EventDrivenModifierFields = parse(fields)?;
                let kind = NodeKind::EventDriven {
                    modifier: scope.node(f.modifier, issues),
                    activate: scope.event(f.activate_event_id, issues),
                    deactivate: scope.event(f.deactivate_event_id, issues),
                    active_by_default: f.active_by_default,
                };
                (kind, vec![flag(f.enable)])
            }
            "BSTimerModifier" | "hkbTimerModifier" => {
                let f: TimerModifierFields = parse(fields)?;
                let kind = NodeKind::Timer {
                    alarm: scope.raw_event(f.alarm_event.as_ref(), issues),
                    repeat: f.reset_alarm,
                };
                (kind, vec![flag(f.enable), f.alarm_time_seconds])
            }
            "hkbEvaluateExpressionModifier" => evaluate_expression(scope, parse(fields)?, issues),
            "hkbDampingModifier" => {
                let f: DampingModifierFields = parse(fields)?;
                if f.enable_vector_damping {
                    ignored("vector damping", issues);
                }
                let params = vec![flag(f.enable), f.k_p, f.k_i, f.k_d, f.raw_value];
                (
                    NodeKind::Damping {
                        scalar: f.enable_scalar_damping,
                    },
                    params,
                )
            }
            "BSIsActiveModifier" => {
                let f: IsActiveModifierFields = parse(fields)?;
                let params = vec![
                    flag(f.enable),
                    flag(f.b_invert_active0),
                    flag(f.b_invert_active1),
                    flag(f.b_invert_active2),
                    flag(f.b_invert_active3),
                    flag(f.b_invert_active4),
                ];
                (NodeKind::IsActive, params)
            }
            "BSEventOnFalseToTrueModifier" => {
                let f: EventOnFalseToTrueModifierFields = parse(fields)?;
                let events = [
                    scope.raw_event(f.event_to_send1.as_ref(), issues),
                    scope.raw_event(f.event_to_send2.as_ref(), issues),
                    scope.raw_event(f.event_to_send3.as_ref(), issues),
                ];
                let params = vec![
                    flag(f.enable),
                    flag(f.b_enable_event1),
                    flag(f.b_variable_to_test1),
                    flag(f.b_enable_event2),
                    flag(f.b_variable_to_test2),
                    flag(f.b_enable_event3),
                    flag(f.b_variable_to_test3),
                ];
                (NodeKind::EventOnFalseToTrue(events), params)
            }
            "BSEventOnDeactivateModifier" => {
                let f: EventOnDeactivateModifierFields = parse(fields)?;
                let event = scope.raw_event(f.event.as_ref(), issues);
                (NodeKind::EventOnDeactivate(event), vec![flag(f.enable)])
            }
            "BSModifyOnceModifier" => {
                let f: ModifyOnceModifierFields = parse(fields)?;
                let kind = NodeKind::ModifyOnce {
                    on_activate: scope.node(f.on_activate_modifier, issues),
                    on_deactivate: scope.node(f.on_deactivate_modifier, issues),
                };
                (kind, vec![flag(f.enable)])
            }
            "BSAssignVariablesModifier" => {
                let f: AssignVariablesModifierFields = parse(fields)?;
                let params = vec![
                    flag(f.enable),
                    f.float_value1,
                    f.float_value2,
                    f.float_value3,
                    f.float_value4,
                    f.int_value1 as f32,
                    f.int_value2 as f32,
                    f.int_value3 as f32,
                    f.int_value4 as f32,
                ];
                (NodeKind::AssignVariables, params)
            }
            "BSEventEveryNEventsModifier" => {
                let f: EventEveryNEventsModifierFields = parse(fields)?;
                let kind = NodeKind::EventEveryN {
                    check: scope.raw_event(f.event_to_check_for.as_ref(), issues),
                    send: scope.raw_event(f.event_to_send.as_ref(), issues),
                };
                (
                    kind,
                    vec![
                        flag(f.enable),
                        f.number_of_events_before_send as f32,
                        f.minimum_number_of_events_before_send as f32,
                        flag(f.randomize_number_of_events),
                    ],
                )
            }
            "hkbEventsFromRangeModifier" => {
                let f: EventsFromRangeModifierFields = parse(fields)?;
                let ranges = f
                    .event_ranges
                    .iter()
                    .map(|range| EventRangeNode {
                        upper_bound: range.upper_bound,
                        event: scope.raw_event(range.event.as_ref(), issues),
                        mode: range.event_mode,
                    })
                    .collect();
                let params = vec![flag(f.enable), f.input_value, f.lower_bound];
                (NodeKind::EventsFromRange(ranges), params)
            }
            _ => return Err(DecodeError::UnknownClass),
        })
    }
}

/// Clip flags with no effect on a pose-only interpreter.
const UNDERSTOOD_CLIP_FLAGS: &[&str] = &[
    "continueMotionAtEnd",
    "forceDensePose",
    "dontConvertAnnotationsToTriggers",
    "ignoreMotion",
];

fn clip(scope: &GraphScope<'_>, f: &ClipGeneratorFields, issues: &mut Vec<Issue>) -> Decoded {
    report_ignored_flags(&f.flags, UNDERSTOOD_CLIP_FLAGS, "clip", issues);
    let triggers = f
        .triggers
        .iter()
        .filter_map(|trigger| {
            let event = scope.raw_event(trigger.event.as_ref(), issues)?;
            Some(Trigger {
                local_time: trigger.local_time,
                event,
                relative_to_end: trigger.relative_to_end_of_clip,
                acyclic: trigger.acyclic,
            })
        })
        .collect();
    let params = vec![
        f.playback_speed,
        f.crop_start_amount_local_time,
        f.crop_end_amount_local_time,
        f.start_time,
        f.enforced_duration,
        f.user_controlled_time_fraction,
    ];
    let kind = NodeKind::Clip(ClipNode {
        animation: f.animation_name.clone(),
        mode: f.mode,
        triggers,
    });
    (kind, params)
}

fn sequence(f: &GamebryoSequenceGeneratorFields, issues: &mut Vec<Issue>) -> Decoded {
    if f.blend_mode_function != 0 {
        ignored("blendModeFunction of a sequence generator", issues);
    }
    if (f.f_percent - 1.0).abs() > f32::EPSILON {
        ignored("fPercent of a sequence generator", issues);
    }
    if f.f_time_percent {
        ignored("fTimePercent of a sequence generator", issues);
    }
    let kind = NodeKind::Sequence(SequenceNode {
        sequence: f.sequence_name.clone(),
    });
    (kind, clip_params::UNBOUND_DEFAULTS.to_vec())
}

fn state_machine(
    scope: &GraphScope<'_>,
    f: &StateMachineFields,
    issues: &mut Vec<Issue>,
) -> Decoded {
    let mut start_ignored = None;
    let start = match f.start_state_mode {
        StartStateMode::Default => StartPolicy::StateId,
        StartStateMode::Random => StartPolicy::Random,
        StartStateMode::Sync => {
            let variable = sync_start_state_variable(scope, f.sync_variable_index, issues);
            if variable.is_none() {
                start_ignored = Some(IgnoredStart::SyncVariable);
            }
            variable.map_or(StartPolicy::StateId, StartPolicy::Variable)
        }
        StartStateMode::Chooser => {
            ignored("startStateMode Chooser", issues);
            start_ignored = Some(IgnoredStart::Chooser);
            StartPolicy::StateId
        }
    };
    if f.start_state_id_selector.is_some() {
        ignored("startStateIdSelector", issues);
        start_ignored.get_or_insert(IgnoredStart::Selector);
    }
    for (member, event) in [
        (
            "returnToPreviousStateEventId",
            f.return_to_previous_state_event_id,
        ),
        ("randomTransitionEventId", f.random_transition_event_id),
        (
            "transitionToNextHigherStateEventId",
            f.transition_to_next_higher_state_event_id,
        ),
        (
            "transitionToNextLowerStateEventId",
            f.transition_to_next_lower_state_event_id,
        ),
    ] {
        if event != -1 {
            ignored(member, issues);
        }
    }
    if f.sync_variable_index != -1 && f.start_state_mode != StartStateMode::Sync {
        ignored("syncVariableIndex", issues);
    }
    if f.self_transition_mode != "noTransition" {
        ignored(
            format!("selfTransitionMode {}", f.self_transition_mode),
            issues,
        );
    }
    let max_transitions = usize::try_from(f.max_simultaneous_transitions)
        .unwrap_or(0)
        .max(1);
    let kind = NodeKind::StateMachine(StateMachineNode {
        states: scope.nodes(&f.states, issues),
        wildcards: transitions(scope, &f.wildcard_transitions, issues),
        change_event: scope.raw_event(
            f.event_to_send_when_state_or_transition_changes.as_ref(),
            issues,
        ),
        max_fades: max_transitions + 1,
        start,
        start_ignored,
    });
    (kind, vec![f.start_state_id as f32])
}

/// The variable a machine in sync start mode starts from: "Set the start state from the variable
/// whose index is `m_syncVariableIndex`" (Haviour `hkclass.inl`,
/// `hkbStateMachine::StartStateMode` `START_STATE_MODE_SYNC`).
fn sync_start_state_variable(
    scope: &GraphScope<'_>,
    index: i32,
    issues: &mut Vec<Issue>,
) -> Option<VariableId> {
    let Some((id, ty)) = scope.variable(index) else {
        issues.push(Issue::UnknownBindingSource {
            member: "syncVariableIndex".to_owned(),
            kind: "variable",
            index,
            count: scope.variables.len(),
        });
        return None;
    };
    if !ty.is_scalar() {
        issues.push(Issue::BindingType {
            member: "syncVariableIndex".to_owned(),
            ty,
        });
        return None;
    }
    Some(id)
}

fn state(
    scope: &GraphScope<'_>,
    name: Option<&str>,
    f: &StateInfoFields,
    issues: &mut Vec<Issue>,
) -> Decoded {
    if !f.listeners.is_empty() {
        ignored("state listeners", issues);
    }
    let events = |raw: &[super::super::format::RawEvent], issues: &mut Vec<Issue>| {
        raw.iter()
            .filter_map(|event| scope.event(event.id, issues))
            .collect()
    };
    let path_name = name.map_or_else(|| format!("#{}", f.state_id), str::to_owned);
    let kind = NodeKind::State(StateNode {
        path_name: path_name.into(),
        state_id: f.state_id,
        generator: scope.node(f.generator, issues),
        transitions: transitions(scope, &f.transitions, issues),
        enter_events: events(&f.enter_notify_events, issues),
        exit_events: events(&f.exit_notify_events, issues),
        enabled: f.enable,
        probability: f.probability,
    });
    (kind, Vec::new())
}

/// Blender flags that are honoured, or that only concern dense poses.
const UNDERSTOOD_BLENDER_FLAGS: &[&str] = &[
    "sync",
    "dontDeactivateChildrenWithZeroWeights",
    "parametricBlend",
    "isParametricBlendCyclic",
    "forceDensePose",
];

fn blender(scope: &GraphScope<'_>, f: &BlenderGeneratorFields, issues: &mut Vec<Issue>) -> Decoded {
    report_ignored_flags(&f.flags, UNDERSTOOD_BLENDER_FLAGS, "blender", issues);
    if f.subtract_last_child {
        ignored("subtractLastChild", issues);
    }
    let has = |name: &str| f.flags.iter().any(|flag| flag == name);
    let kind = NodeKind::Blender(BlenderNode {
        children: scope.nodes(&f.children, issues),
        sync: has("sync"),
        parametric: has("parametricBlend"),
        cyclic: has("isParametricBlendCyclic"),
        keep_zero_weight_children_active: has("dontDeactivateChildrenWithZeroWeights"),
    });
    let params = vec![
        f.blend_parameter,
        f.reference_pose_weight_threshold,
        f.min_cyclic_blend_parameter,
        f.max_cyclic_blend_parameter,
        f.index_of_sync_master_child as f32,
    ];
    (kind, params)
}

/// The mask of a referenced `hkbBoneWeightArray`; another target is reported.
fn bone_weight_mask(
    scope: &GraphScope<'_>,
    local: Option<i32>,
    issues: &mut Vec<Issue>,
) -> Option<MaskId> {
    let local = local?;
    let mask = scope.masks.get(&local).copied();
    if mask.is_none() && scope.node(Some(local), issues).is_some() {
        issues.push(Issue::RoleMismatch {
            member: "boneWeights".to_owned(),
            target: local,
            class: scope.file.nodes[local as usize].class.clone(),
            expected: "bone weight array",
        });
    }
    mask
}

fn blender_child(
    scope: &GraphScope<'_>,
    f: &BlenderChildFields,
    issues: &mut Vec<Issue>,
) -> Decoded {
    let kind = NodeKind::BlenderChild(BlenderChildNode {
        generator: scope.node(f.generator, issues),
        mask: bone_weight_mask(scope, f.bone_weights, issues),
        mask_binding: None,
    });
    (kind, vec![f.weight, f.world_from_model_weight])
}

fn selector(scope: &GraphScope<'_>, f: &ManualSelectorFields, issues: &mut Vec<Issue>) -> Decoded {
    if f.index_selector.is_some() {
        ignored("indexSelector", issues);
    }
    let kind = NodeKind::Selector(SelectorNode {
        generators: scope.nodes(&f.generators, issues),
        can_change_after_activate: f.selected_index_can_change_after_activate,
        effect: scope.node(f.generator_changed_transition_effect, issues),
    });
    (kind, vec![f.selected_generator_index as f32])
}

/// Effect flags that only concern root motion, which the interpreter does not extract.
const UNDERSTOOD_EFFECT_FLAGS: &[&str] = &[
    "ignoreFromWorldFromModel",
    "ignoreToWorldFromModel",
    "ignoreToWorldFromModelRotation",
];

/// Smooth and linear are exact; the other curves are reported and blended as smooth.
fn supported_curve(curve: BlendCurve, issues: &mut Vec<Issue>) -> BlendCurve {
    match curve {
        BlendCurve::Smooth | BlendCurve::Linear => curve,
        other => {
            ignored(format!("blendCurve {other:?} (blended as smooth)"), issues);
            BlendCurve::Smooth
        }
    }
}

fn blending_effect(
    f: &BlendingTransitionEffectFields,
    default_event_mode: EffectEventMode,
    issues: &mut Vec<Issue>,
) -> Decoded {
    report_ignored_flags(
        &f.flags,
        UNDERSTOOD_EFFECT_FLAGS,
        "transition effect",
        issues,
    );
    if f.to_generator_start_time_fraction != 0.0 {
        ignored("toGeneratorStartTimeFraction", issues);
    }
    if f.end_mode != BlendingEndMode::None {
        ignored(format!("endMode {:?}", f.end_mode), issues);
    }
    if f.alignment_bone.is_some() {
        ignored("alignmentBone", issues);
    }
    let curve = supported_curve(f.blend_curve, issues);
    let kind = NodeKind::BlendingEffect(BlendingEffectNode {
        self_transition: f.self_transition_mode,
        event_mode: match f.event_mode {
            EffectEventMode::Default => default_event_mode,
            explicit => explicit,
        },
        curve,
    });
    (kind, vec![f.duration])
}

/// The target the expression data names by index, for expression text without an assignment.
fn assignment_target(
    scope: &GraphScope<'_>,
    data: &ExpressionData,
    issues: &mut Vec<Issue>,
) -> Option<AssignTarget> {
    if data.assignment_variable_index != -1 {
        let Some((id, ty)) = scope.variable(data.assignment_variable_index) else {
            issues.push(Issue::UnknownBindingSource {
                member: "assignmentVariableIndex".to_owned(),
                kind: "variable",
                index: data.assignment_variable_index,
                count: scope.variables.len(),
            });
            return None;
        };
        if !ty.is_scalar() {
            issues.push(Issue::BindingType {
                member: "assignmentVariableIndex".to_owned(),
                ty,
            });
            return None;
        }
        return Some(AssignTarget::Value(ValueSlot::Variable(id)));
    }
    scope
        .event(data.assignment_event_index, issues)
        .map(AssignTarget::Event)
}

fn evaluate_expression(
    scope: &GraphScope<'_>,
    f: EvaluateExpressionModifierFields,
    issues: &mut Vec<Issue>,
) -> Decoded {
    let expressions = f
        .expressions
        .into_iter()
        .filter_map(
            |data| match parse_statement(&data.expression, |name| scope.identifier(name)) {
                Ok(mut statement) => {
                    statement.target = statement
                        .target
                        .or_else(|| assignment_target(scope, &data, issues));
                    Some(ExpressionNode {
                        statement,
                        event_mode: data.event_mode,
                    })
                }
                Err(error) => {
                    issues.push(Issue::Expression {
                        expression: data.expression,
                        error: error.to_string(),
                    });
                    None
                }
            },
        )
        .collect();
    (
        NodeKind::EvaluateExpression(expressions),
        vec![flag(f.enable)],
    )
}
