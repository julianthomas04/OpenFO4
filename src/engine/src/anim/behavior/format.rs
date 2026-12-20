//! Serde mirror of the installer's behavior JSON (schema 1). Member names are the Havok member names,
//! so a binding's `memberPath` names a field of the node's `fields` object.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::Value as JsonValue;

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BehaviorFile {
    pub schema: u32,
    pub file: String,
    pub events: Vec<String>,
    pub variables: Vec<RawVariable>,
    pub character_properties: Vec<RawCharacterProperty>,
    pub nodes: Vec<RawNode>,
    pub root: i32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CharacterFile {
    pub schema: u32,
    pub file: String,
    pub name: Option<String>,
    pub rig: Option<String>,
    pub behavior: Option<String>,
    pub variables: Vec<RawVariable>,
    pub bone_weight_arrays: Vec<RawBoneWeightArray>,
    pub bone_index_arrays: Vec<RawBoneIndexArray>,
    pub animations: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFile {
    pub schema: u32,
    pub file: String,
    pub characters: Vec<String>,
    pub behaviors: Vec<String>,
    /// What a transition effect's `eventMode: default` resolves to; absent in older conversions.
    #[serde(default)]
    pub default_event_mode: Option<EffectEventMode>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum VariableType {
    Bool,
    Int8,
    Int16,
    Int32,
    Real,
    Pointer,
    Vector3,
    Vector4,
    Quaternion,
}

impl VariableType {
    /// Booleans, integers and reals: the types node members and expressions can use.
    pub fn is_scalar(self) -> bool {
        matches!(
            self,
            Self::Bool | Self::Int8 | Self::Int16 | Self::Int32 | Self::Real
        )
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct RawVariable {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: VariableType,
    /// bool, integer, number, `[x, y, z, w]`, or a node / array id (pointer); null when the file has no value set.
    pub initial: JsonValue,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RawCharacterProperty {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: VariableType,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawBoneWeightArray {
    pub id: i32,
    pub bone_weights: HashMap<String, f32>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RawBoneIndexArray {
    pub id: i32,
    pub bones: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RawNode {
    pub id: i32,
    pub class: String,
    pub name: Option<String>,
    /// `None` for an opaque node of a class the installer does not decode.
    pub fields: Option<JsonValue>,
    pub bindings: Vec<RawBinding>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum BindingType {
    Variable,
    CharacterProperty,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawBinding {
    pub member_path: String,
    pub variable_index: i32,
    /// `-1` binds the whole member.
    pub bit_index: i32,
    pub binding_type: BindingType,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RawEvent {
    /// Index into the file's events; `-1` for none.
    pub id: i32,
    pub payload: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawInterval {
    pub enter_event_id: i32,
    pub exit_event_id: i32,
    pub enter_time: f32,
    pub exit_time: f32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawTransition {
    pub trigger_interval: Option<RawInterval>,
    pub initiate_interval: Option<RawInterval>,
    pub transition: Option<i32>,
    pub condition: Option<i32>,
    pub event_id: i32,
    pub to_state_id: i32,
    pub from_nested_state_id: i32,
    pub to_nested_state_id: i32,
    pub priority: i32,
    pub flags: Vec<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum StartStateMode {
    Default,
    Sync,
    Random,
    Chooser,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StateMachineFields {
    pub event_to_send_when_state_or_transition_changes: Option<RawEvent>,
    pub start_state_id_selector: Option<i32>,
    pub start_state_id: i32,
    pub return_to_previous_state_event_id: i32,
    pub random_transition_event_id: i32,
    pub transition_to_next_higher_state_event_id: i32,
    pub transition_to_next_lower_state_event_id: i32,
    pub sync_variable_index: i32,
    pub wrap_around_state_id: bool,
    pub max_simultaneous_transitions: i32,
    pub start_state_mode: StartStateMode,
    pub self_transition_mode: String,
    pub states: Vec<i32>,
    pub wildcard_transitions: Vec<RawTransition>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StateInfoFields {
    pub listeners: Vec<i32>,
    pub enter_notify_events: Vec<RawEvent>,
    pub exit_notify_events: Vec<RawEvent>,
    pub transitions: Vec<RawTransition>,
    pub generator: Option<i32>,
    pub state_id: i32,
    pub probability: f32,
    pub enable: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PlaybackMode {
    SinglePlay,
    Looping,
    UserControlled,
    PingPong,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipTrigger {
    pub local_time: f32,
    pub event: Option<RawEvent>,
    pub relative_to_end_of_clip: bool,
    pub acyclic: bool,
    pub is_annotation: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipGeneratorFields {
    pub animation_name: Option<String>,
    pub triggers: Vec<ClipTrigger>,
    pub crop_start_amount_local_time: f32,
    pub crop_end_amount_local_time: f32,
    pub start_time: f32,
    pub playback_speed: f32,
    pub enforced_duration: f32,
    pub user_controlled_time_fraction: f32,
    pub mode: PlaybackMode,
    pub flags: Vec<String>,
}

/// `BGSGamebryoSequenceGenerator`: plays the sequence of the model's own animation set that
/// `sequence_name` names. Its playback mode comes from that sequence, not from the graph.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GamebryoSequenceGeneratorFields {
    pub sequence_name: Option<String>,
    pub blend_mode_function: i32,
    pub f_percent: f32,
    pub f_time_percent: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlenderGeneratorFields {
    pub reference_pose_weight_threshold: f32,
    pub blend_parameter: f32,
    pub min_cyclic_blend_parameter: f32,
    pub max_cyclic_blend_parameter: f32,
    pub index_of_sync_master_child: i32,
    pub flags: Vec<String>,
    pub subtract_last_child: bool,
    pub children: Vec<i32>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlenderChildFields {
    pub generator: Option<i32>,
    pub bone_weights: Option<i32>,
    pub weight: f32,
    pub world_from_model_weight: f32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoneWeightArrayFields {
    pub bone_weights: HashMap<String, f32>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManualSelectorFields {
    pub generators: Vec<i32>,
    pub selected_generator_index: i32,
    pub index_selector: Option<i32>,
    pub selected_index_can_change_after_activate: bool,
    pub generator_changed_transition_effect: Option<i32>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ModifierGeneratorFields {
    pub modifier: Option<i32>,
    pub generator: Option<i32>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct WrappedGeneratorFields {
    pub generator: Option<i32>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StateTaggingFields {
    pub default_generator: Option<i32>,
    pub i_state_to_set_as: i32,
    pub i_priority_to_set_as: i32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoneSwitchFields {
    pub default_generator: Option<i32>,
    pub children: Vec<i32>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoneSwitchBoneDataFields {
    pub generator: Option<i32>,
    pub bone_weights: Option<i32>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BehaviorReferenceFields {
    pub behavior_name: String,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum EffectSelfTransitionMode {
    ContinueIfCyclicBlendIfAcyclic,
    Continue,
    Reset,
    Blend,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum EffectEventMode {
    Default,
    ProcessAll,
    IgnoreFromGenerator,
    IgnoreToGenerator,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum BlendingEndMode {
    None,
    TransitionUntilEndOfFromGenerator,
    CapDurationAtEndOfFromGenerator,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum BlendCurve {
    Smooth,
    Linear,
    LinearToSmooth,
    SmoothToLinear,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlendingTransitionEffectFields {
    pub self_transition_mode: EffectSelfTransitionMode,
    pub event_mode: EffectEventMode,
    pub duration: f32,
    pub to_generator_start_time_fraction: f32,
    pub flags: Vec<String>,
    pub end_mode: BlendingEndMode,
    pub blend_curve: BlendCurve,
    pub alignment_bone: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ExpressionConditionFields {
    pub expression: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ModifierListFields {
    pub enable: bool,
    pub modifiers: Vec<i32>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventDrivenModifierFields {
    pub enable: bool,
    pub modifier: Option<i32>,
    pub activate_event_id: i32,
    pub deactivate_event_id: i32,
    pub active_by_default: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum EventRangeMode {
    SendOnEnterRange,
    SendWhenInRange,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventRange {
    pub upper_bound: f32,
    pub event: Option<RawEvent>,
    pub event_mode: EventRangeMode,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventsFromRangeModifierFields {
    pub enable: bool,
    pub input_value: f32,
    pub lower_bound: f32,
    pub event_ranges: Vec<EventRange>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IsActiveModifierFields {
    pub enable: bool,
    pub b_invert_active0: bool,
    pub b_invert_active1: bool,
    pub b_invert_active2: bool,
    pub b_invert_active3: bool,
    pub b_invert_active4: bool,
}

/// `BSTimerModifier`, and `hkbTimerModifier` (opaque in schema 1, which has no `resetAlarm`).
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimerModifierFields {
    #[serde(default = "enabled")]
    pub enable: bool,
    pub alarm_time_seconds: f32,
    pub alarm_event: Option<RawEvent>,
    #[serde(default)]
    pub reset_alarm: bool,
}

fn enabled() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize)]
pub struct EventOnDeactivateModifierFields {
    pub enable: bool,
    pub event: Option<RawEvent>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModifyOnceModifierFields {
    pub enable: bool,
    pub on_activate_modifier: Option<i32>,
    pub on_deactivate_modifier: Option<i32>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventEveryNEventsModifierFields {
    pub enable: bool,
    pub event_to_check_for: Option<RawEvent>,
    pub event_to_send: Option<RawEvent>,
    pub number_of_events_before_send: i32,
    pub minimum_number_of_events_before_send: i32,
    pub randomize_number_of_events: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssignVariablesModifierFields {
    pub enable: bool,
    pub float_value1: f32,
    pub float_value2: f32,
    pub float_value3: f32,
    pub float_value4: f32,
    pub int_value1: i32,
    pub int_value2: i32,
    pub int_value3: i32,
    pub int_value4: i32,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ExpressionEventMode {
    SendOnce,
    SendOnTrue,
    SendOnFalseToTrue,
    SendEveryFrameOnceTrue,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpressionData {
    pub expression: String,
    /// Variable that receives the result when the text has no assignment; `-1` for none.
    #[serde(default = "no_index")]
    pub assignment_variable_index: i32,
    /// Event sent per `event_mode` when the text has no assignment; `-1` for none.
    #[serde(default = "no_index")]
    pub assignment_event_index: i32,
    pub event_mode: ExpressionEventMode,
}

fn no_index() -> i32 {
    -1
}

/// `hkbEvaluateExpressionModifier`, with its `hkbExpressionDataArray` inlined as `expressions`.
#[derive(Clone, Debug, Deserialize)]
pub struct EvaluateExpressionModifierFields {
    pub enable: bool,
    pub expressions: Vec<ExpressionData>,
}

/// `hkbDampingModifier`; `dampedValue` exists only through its output binding.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DampingModifierFields {
    pub enable: bool,
    #[serde(rename = "kP")]
    pub k_p: f32,
    #[serde(rename = "kI")]
    pub k_i: f32,
    #[serde(rename = "kD")]
    pub k_d: f32,
    pub enable_scalar_damping: bool,
    pub enable_vector_damping: bool,
    pub raw_value: f32,
}

/// `BSEventOnFalseToTrueModifier`. Opaque in schema 1.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventOnFalseToTrueModifierFields {
    pub enable: bool,
    pub b_enable_event1: bool,
    pub b_variable_to_test1: bool,
    pub event_to_send1: Option<RawEvent>,
    pub b_enable_event2: bool,
    pub b_variable_to_test2: bool,
    pub event_to_send2: Option<RawEvent>,
    pub b_enable_event3: bool,
    pub b_variable_to_test3: bool,
    pub event_to_send3: Option<RawEvent>,
}

/// `BSInterpValueModifier`; `source`, `target`, `result` and `gain` are normally bound.
#[derive(Clone, Debug, Deserialize)]
pub struct InterpValueModifierFields {
    pub enable: bool,
    pub source: f32,
    pub target: f32,
    pub result: f32,
    pub gain: f32,
}

/// `BSOffsetAnimationGenerator`. Opaque in schema 1; these are the names the engine expects.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OffsetAnimationFields {
    pub default_generator: Option<i32>,
    pub offset_clip_generator: Option<i32>,
    #[serde(rename = "fOffsetVariable")]
    pub offset_variable: f32,
    #[serde(rename = "fOffsetRangeStart")]
    pub offset_range_start: f32,
    #[serde(rename = "fOffsetRangeEnd")]
    pub offset_range_end: f32,
}

/// `BSCyclicBlendTransitionGenerator`. Opaque in schema 1; these are the names the engine expects.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CyclicBlendTransitionFields {
    pub blender_generator: Option<i32>,
    pub event_to_freeze_blend_value: Option<RawEvent>,
    pub event_to_cross_blend: Option<RawEvent>,
    #[serde(rename = "fBlendParameter")]
    pub blend_parameter: f32,
    #[serde(rename = "fTransitionDuration")]
    pub transition_duration: f32,
    #[serde(rename = "eBlendCurve")]
    pub blend_curve: BlendCurve,
}
