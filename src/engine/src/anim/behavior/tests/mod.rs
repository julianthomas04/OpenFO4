//! Behavior graphs built as JSON in the installer's schema, run against synthetic clips.

mod blending;
mod layering;
mod linking;
mod modifiers;
mod playback;
pub(crate) mod pod;
mod reporting;
mod root_motion;
mod sequences;
mod sharing;
mod state_machines;
mod swapping;
mod tagging;

use std::collections::HashMap;
use std::sync::Arc;

use glam::Vec3;
use serde_json::{Value as Json, json};

use super::format::BehaviorFile;
use super::{
    AnimOutput, Annotation, BehaviorInstance, BehaviorResolver, BoundClip, ClipSource,
    CompiledBehavior, EventId, Value, VariableId, compile,
};
use crate::anim::binding::ClipBinding;
use crate::anim::clip::{Clip, Cycle, Interpolation, Keys, Marker, NodeTrack};
use crate::anim::pose_ops::AdditiveMode;
use crate::anim::skeleton::{Skeleton, Trs};
use crate::random::RandomSource;

pub(crate) const REST_X: f32 = -5.0;

/// Two joints, `Root` and its child `Arm`, both resting at x = [`REST_X`].
pub(crate) fn skeleton() -> Skeleton {
    let rest = Trs {
        translation: Vec3::new(REST_X, 0.0, 0.0),
        ..Trs::IDENTITY
    };
    Skeleton::new(
        vec!["Root".to_owned(), "Arm".to_owned()],
        vec![None, Some(0)],
        vec![rest; 2],
    )
    .unwrap()
}

fn x_track(joint: &str, times: Vec<f32>, xs: Vec<f32>) -> NodeTrack {
    NodeTrack {
        node_name: joint.to_owned(),
        translation: Some(
            Keys::new(
                times,
                xs.into_iter().map(|x| Vec3::new(x, 0.0, 0.0)).collect(),
                Interpolation::Linear,
            )
            .unwrap(),
        ),
        rotation: None,
        scale: None,
    }
}

/// A clip that holds `Root` at x = `x` for `duration` seconds.
pub(crate) fn constant_clip(name: &str, duration: f32, x: f32) -> Clip {
    clip_on(name, duration, &[("Root", x)], vec![])
}

/// A clip holding each listed joint at its x, with markers.
pub(crate) fn clip_on(
    name: &str,
    duration: f32,
    joints: &[(&str, f32)],
    markers: Vec<Marker>,
) -> Clip {
    let tracks = joints
        .iter()
        .map(|(joint, x)| x_track(joint, vec![0.0, duration], vec![*x, *x]))
        .collect();
    Clip::new(name.to_owned(), duration, Cycle::Loop, tracks, markers).unwrap()
}

/// A delta clip moving `Root` by `x`.
pub(crate) fn delta_clip(name: &str, x: f32) -> Clip {
    clip_on(name, 1.0, &[("Root", x)], vec![])
}

/// A clip whose `Root` x equals its clip time.
pub(crate) fn ramp_clip(name: &str, duration: f32) -> Clip {
    let tracks = vec![x_track("Root", vec![0.0, duration], vec![0.0, duration])];
    Clip::new(name.to_owned(), duration, Cycle::Loop, tracks, vec![]).unwrap()
}

/// A clip that holds `Root` at x = `x`, with the cycle and markers of the caller's choosing.
pub(crate) fn held_clip(
    name: &str,
    duration: f32,
    x: f32,
    cycle: Cycle,
    markers: Vec<Marker>,
) -> Clip {
    let tracks = vec![x_track("Root", vec![0.0, duration], vec![x, x])];
    Clip::new(name.to_owned(), duration, cycle, tracks, markers).unwrap()
}

/// Like [`ramp_clip`], with the cycle and markers of the caller's choosing.
pub(crate) fn ramp_clip_with(
    name: &str,
    duration: f32,
    cycle: Cycle,
    markers: Vec<Marker>,
) -> Clip {
    let tracks = vec![x_track("Root", vec![0.0, duration], vec![0.0, duration])];
    Clip::new(name.to_owned(), duration, cycle, tracks, markers).unwrap()
}

pub(crate) fn marker(time: f32, text: &str) -> Marker {
    Marker {
        time,
        text: text.to_owned(),
    }
}

#[derive(Default)]
pub(crate) struct TestClips(HashMap<String, BoundClip>);

impl TestClips {
    pub fn with(self, animation: &str, clip: Clip) -> Self {
        self.insert(animation, clip, None)
    }

    pub fn with_additive(self, animation: &str, clip: Clip) -> Self {
        self.insert(animation, clip, Some(AdditiveMode::Parent))
    }

    fn insert(mut self, animation: &str, clip: Clip, additive: Option<AdditiveMode>) -> Self {
        let binding = ClipBinding::resolve(&clip, &skeleton()).unwrap();
        self.0.insert(
            animation.to_owned(),
            BoundClip {
                clip: Arc::new(clip),
                binding: Arc::new(binding),
                additive,
            },
        );
        self
    }
}

impl ClipSource for TestClips {
    fn clip(&mut self, raw_animation_name: &str) -> Option<BoundClip> {
        self.0.get(raw_animation_name).cloned()
    }
}

#[derive(Default)]
pub(crate) struct TestBehaviors(HashMap<String, Arc<BehaviorFile>>);

impl TestBehaviors {
    pub fn with(mut self, raw_name: &str, file: BehaviorFile) -> Self {
        self.0.insert(raw_name.to_owned(), Arc::new(file));
        self
    }
}

impl BehaviorResolver for TestBehaviors {
    fn behavior(
        &mut self,
        _referrer: Option<&str>,
        raw_behavior_name: &str,
    ) -> Option<Arc<BehaviorFile>> {
        self.0.get(raw_behavior_name).cloned()
    }

    fn identity(&self, _referrer: Option<&str>, raw_behavior_name: &str) -> String {
        raw_behavior_name.replace('\\', "/").to_lowercase()
    }
}

/// Builds one behavior file node by node; ids are assigned in order.
pub(crate) struct Graph {
    file: String,
    events: Vec<String>,
    variables: Vec<Json>,
    nodes: Vec<Json>,
}

impl Graph {
    pub fn new(file: &str) -> Self {
        Self {
            file: file.to_owned(),
            events: Vec::new(),
            variables: Vec::new(),
            nodes: Vec::new(),
        }
    }

    pub fn event(&mut self, name: &str) -> i32 {
        if let Some(index) = self.events.iter().position(|event| event == name) {
            return index as i32;
        }
        self.events.push(name.to_owned());
        self.events.len() as i32 - 1
    }

    pub fn variable(&mut self, name: &str, ty: &str, initial: Json) -> i32 {
        let mut variable = json!({ "name": name, "type": ty });
        variable["initial"] = initial;
        self.variables.push(variable);
        self.variables.len() as i32 - 1
    }

    pub fn node(&mut self, class: &str, name: Option<&str>, fields: Json) -> i32 {
        let id = self.nodes.len() as i32;
        let mut node = json!({ "id": id, "class": class, "name": name, "bindings": [] });
        node["fields"] = fields;
        self.nodes.push(node);
        id
    }

    pub fn bind(&mut self, node: i32, member: &str, variable: i32) {
        self.nodes[node as usize]["bindings"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "memberPath": member, "variableIndex": variable, "bitIndex": -1, "bindingType": "variable"
            }));
    }

    /// Makes state machine `machine` start in the state that `variable` names.
    pub fn sync_start_state(&mut self, machine: i32, variable: i32) {
        let fields = &mut self.nodes[machine as usize]["fields"];
        fields["startStateMode"] = json!("sync");
        fields["syncVariableIndex"] = json!(variable);
    }

    /// Makes state machine `machine` start in a state drawn by the states' probabilities.
    pub fn random_start_state(&mut self, machine: i32) {
        self.nodes[machine as usize]["fields"]["startStateMode"] = json!("random");
    }

    /// Sets a state's weight in a random start.
    pub fn set_probability(&mut self, state: i32, probability: f32) {
        self.nodes[state as usize]["fields"]["probability"] = json!(probability);
    }

    pub fn disable_state(&mut self, state: i32) {
        self.nodes[state as usize]["fields"]["enable"] = json!(false);
    }

    pub fn clip(&mut self, name: &str, animation: &str, mode: &str) -> i32 {
        self.clip_with_triggers(name, animation, mode, vec![])
    }

    pub fn clip_with_triggers(
        &mut self,
        name: &str,
        animation: &str,
        mode: &str,
        triggers: Vec<Json>,
    ) -> i32 {
        self.node(
            "hkbClipGenerator",
            Some(name),
            json!({
                "animationName": animation, "triggers": Json::Array(triggers), "cropStartAmountLocalTime": 0.0,
                "cropEndAmountLocalTime": 0.0, "startTime": 0.0, "playbackSpeed": 1.0, "enforcedDuration": 0.0,
                "userControlledTimeFraction": 0.0, "mode": mode, "flags": []
            }),
        )
    }

    /// A clip generator as `clip` builds it, with `fields` (an object) set over its defaults.
    pub fn clip_with_fields(
        &mut self,
        name: &str,
        animation: &str,
        mode: &str,
        fields: &Json,
    ) -> i32 {
        let id = self.clip(name, animation, mode);
        for (key, value) in fields.as_object().expect("clip fields are an object") {
            self.nodes[id as usize]["fields"][key] = value.clone();
        }
        id
    }

    /// A `BGSGamebryoSequenceGenerator` playing the sequence `sequence`.
    pub fn sequence(&mut self, name: &str, sequence: &str) -> i32 {
        self.node(
            "BGSGamebryoSequenceGenerator",
            Some(name),
            json!({
                "sequenceName": sequence, "blendModeFunction": 0, "fPercent": 1.0, "fTimePercent": false
            }),
        )
    }

    pub fn state(
        &mut self,
        name: &str,
        state_id: i32,
        generator: i32,
        transitions: Vec<Json>,
    ) -> i32 {
        self.node(
            "hkbStateMachineStateInfo",
            Some(name),
            json!({
                "listeners": [], "enterNotifyEvents": [], "exitNotifyEvents": [], "transitions": Json::Array(transitions),
                "generator": generator, "stateId": state_id, "probability": 1.0, "enable": true
            }),
        )
    }

    /// Makes state `state` raise `event` when it is entered.
    pub fn notify_on_enter(&mut self, state: i32, event: i32) {
        self.nodes[state as usize]["fields"]["enterNotifyEvents"] =
            json!([{ "id": event, "payload": null }]);
    }

    /// Makes state `state` raise `event` when it is left.
    pub fn notify_on_exit(&mut self, state: i32, event: i32) {
        self.nodes[state as usize]["fields"]["exitNotifyEvents"] =
            json!([{ "id": event, "payload": null }]);
    }

    pub fn machine(
        &mut self,
        name: &str,
        states: &[i32],
        start_state_id: i32,
        wildcards: Vec<Json>,
    ) -> i32 {
        self.node(
            "hkbStateMachine",
            Some(name),
            json!({
                "eventToSendWhenStateOrTransitionChanges": null, "startStateIdSelector": null,
                "startStateId": start_state_id, "returnToPreviousStateEventId": -1, "randomTransitionEventId": -1,
                "transitionToNextHigherStateEventId": -1, "transitionToNextLowerStateEventId": -1,
                "syncVariableIndex": -1, "wrapAroundStateId": false, "maxSimultaneousTransitions": 32,
                "startStateMode": "default", "selfTransitionMode": "noTransition", "states": states,
                "wildcardTransitions": Json::Array(wildcards)
            }),
        )
    }

    pub fn blend_effect(&mut self, duration: f32, curve: &str) -> i32 {
        self.blend_effect_with(duration, curve, "default")
    }

    pub fn blend_effect_with(&mut self, duration: f32, curve: &str, event_mode: &str) -> i32 {
        self.self_transition_effect(
            duration,
            curve,
            event_mode,
            "continueIfCyclicBlendIfAcyclic",
        )
    }

    /// A blending effect that treats a transition to the state it leaves as `self_mode` says.
    pub fn self_transition_effect(
        &mut self,
        duration: f32,
        curve: &str,
        event_mode: &str,
        self_mode: &str,
    ) -> i32 {
        self.node(
            "hkbBlendingTransitionEffect",
            Some("Blend"),
            json!({
                "selfTransitionMode": self_mode, "eventMode": event_mode, "duration": duration,
                "toGeneratorStartTimeFraction": 0.0, "flags": [], "endMode": "none", "blendCurve": curve,
                "alignmentBone": null
            }),
        )
    }

    pub fn condition(&mut self, expression: &str) -> i32 {
        self.node(
            "hkbExpressionCondition",
            None,
            json!({ "expression": expression }),
        )
    }

    pub fn blender(&mut self, name: &str, children: &[i32], flags: &[&str]) -> i32 {
        self.node(
            "hkbBlenderGenerator",
            Some(name),
            json!({
                "referencePoseWeightThreshold": 0.0, "blendParameter": 0.0, "minCyclicBlendParameter": 0.0,
                "maxCyclicBlendParameter": 1.0, "indexOfSyncMasterChild": -1, "flags": flags,
                "subtractLastChild": false, "children": children
            }),
        )
    }

    pub fn blender_child(&mut self, generator: i32, weight: f32, bone_weights: Option<i32>) -> i32 {
        self.node(
            "hkbBlenderGeneratorChild",
            None,
            json!({ "generator": generator, "boneWeights": bone_weights, "weight": weight, "worldFromModelWeight": 1.0 }),
        )
    }

    pub fn modifier_generator(&mut self, modifier: i32, generator: i32) -> i32 {
        self.node(
            "hkbModifierGenerator",
            Some("Modified"),
            json!({ "modifier": modifier, "generator": generator }),
        )
    }

    pub fn json(&self, root: i32) -> Json {
        json!({
            "schema": 1, "file": self.file, "events": self.events, "variables": self.variables,
            "characterProperties": [], "nodes": self.nodes, "root": root
        })
    }

    pub fn file(&self, root: i32) -> BehaviorFile {
        serde_json::from_value(self.json(root)).unwrap()
    }
}

pub(crate) fn transition(event: i32, to_state_id: i32) -> Json {
    transition_with(event, to_state_id, None, None, &[])
}

pub(crate) fn transition_with(
    event: i32,
    to_state_id: i32,
    condition: Option<i32>,
    effect: Option<i32>,
    flags: &[&str],
) -> Json {
    json!({
        "triggerInterval": null, "initiateInterval": null, "transition": effect, "condition": condition,
        "eventId": event, "toStateId": to_state_id, "fromNestedStateId": 0, "toNestedStateId": 0, "priority": 0,
        "flags": flags
    })
}

pub(crate) fn trigger(local_time: f32, event: i32, relative_to_end: bool) -> Json {
    json!({
        "localTime": local_time, "event": { "id": event, "payload": null }, "relativeToEndOfClip": relative_to_end,
        "acyclic": false, "isAnnotation": false
    })
}

/// A parametric blend between `Low` (x = 0) at 0 and `High` (x = 100) at 100, bound to `variable`.
/// `Low` raises each event of `low_triggers`.
pub(crate) fn level_blend(graph: &mut Graph, variable: i32, low_triggers: Vec<Json>) -> i32 {
    let low_clip = graph.clip_with_triggers("Low", "Low.hkx", "looping", low_triggers);
    let high_clip = graph.clip("High", "High.hkx", "looping");
    let low = graph.blender_child(low_clip, 0.0, None);
    let high = graph.blender_child(high_clip, 100.0, None);
    let blender = graph.blender("Level", &[low, high], &["parametricBlend"]);
    graph.bind(blender, "blendParameter", variable);
    blender
}

/// Clips for [`level_blend`] and [`counting_level`].
pub(crate) fn level_clips() -> TestClips {
    TestClips::default()
        .with("Low.hkx", constant_clip("Low", 1.0, 0.0))
        .with("High.hkx", constant_clip("High", 1.0, 100.0))
}

/// `generator` under a modifier that raises the variable `Count` by 1 each tick. The generator is
/// visited before the modifier, so members bound to `Count` see the count the tick started with.
pub(crate) fn counting(graph: &mut Graph, generator: i32) -> i32 {
    let counter = graph.node(
        "hkbEvaluateExpressionModifier",
        Some("Counter"),
        json!({ "enable": true, "expressions": [
            { "expression": "Count = Count + 1", "eventMode": "sendOnTrue" }
        ] }),
    );
    graph.modifier_generator(counter, generator)
}

/// A [`level_blend`] bound to `Count` under [`counting`]: each tick's root x is the count the tick
/// started with. With `ping_at`, `Low` raises `Ping` at that clip time.
pub(crate) fn counting_level(file: &str, ping_at: Option<f32>) -> BehaviorFile {
    let mut graph = Graph::new(file);
    let count = graph.variable("Count", "real", json!(0.0));
    let ping = graph.event("Ping");
    let triggers = ping_at
        .iter()
        .map(|&time| trigger(time, ping, false))
        .collect();
    let blend = level_blend(&mut graph, count, triggers);
    let root = counting(&mut graph, blend);
    graph.file(root)
}

pub(crate) fn compiled(
    file: &BehaviorFile,
    behaviors: &mut TestBehaviors,
) -> Arc<CompiledBehavior> {
    Arc::new(compile(file, None, None, &skeleton(), behaviors).unwrap())
}

pub(crate) fn instance(file: &BehaviorFile, clips: &mut TestClips) -> BehaviorInstance {
    instance_seeded(file, clips, 1)
}

pub(crate) fn instance_seeded(
    file: &BehaviorFile,
    clips: &mut TestClips,
    seed: u64,
) -> BehaviorInstance {
    BehaviorInstance::new(compiled(file, &mut TestBehaviors::default()), seed, clips)
}

/// Like [`instance`], with a random source of the test's choosing.
pub(crate) fn instance_drawing_from(
    file: &BehaviorFile,
    clips: &mut TestClips,
    rng: impl RandomSource + Send + 'static,
) -> BehaviorInstance {
    let mut instance = instance(file, clips);
    instance.replace_random_source(rng);
    instance
}

/// The active state path as plain names.
pub(crate) trait StatePath {
    fn path(&self) -> Vec<&str>;
}

impl StatePath for AnimOutput {
    fn path(&self) -> Vec<&str> {
        self.active_state_path.iter().map(|name| &**name).collect()
    }
}

pub(crate) fn root_x(output: &AnimOutput) -> f32 {
    output.local_pose[0].translation.x
}

pub(crate) fn arm_x(output: &AnimOutput) -> f32 {
    output.local_pose[1].translation.x
}

pub(crate) fn event(instance: &BehaviorInstance, name: &str) -> EventId {
    instance.names().event_id(name).unwrap()
}

pub(crate) fn variable(instance: &BehaviorInstance, name: &str) -> VariableId {
    instance.names().variable_id(name).unwrap()
}

pub(crate) fn tick(instance: &mut BehaviorInstance, dt: f32) -> AnimOutput {
    instance.tick(dt, &[], &[]).unwrap()
}

pub(crate) fn tick_event(instance: &mut BehaviorInstance, dt: f32, name: &str) -> AnimOutput {
    let event = event(instance, name);
    instance.tick(dt, &[], &[event]).unwrap()
}

pub(crate) fn tick_with(
    instance: &mut BehaviorInstance,
    dt: f32,
    name: &str,
    value: Value,
) -> AnimOutput {
    let variable = variable(instance, name);
    instance.tick(dt, &[(variable, value)], &[]).unwrap()
}

pub(crate) fn assert_close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 1e-4, "{actual} vs {expected}");
}

pub(crate) fn event_names(instance: &BehaviorInstance, output: &AnimOutput) -> Vec<String> {
    output
        .graph_events
        .iter()
        .map(|&event| instance.names().event_name(event).to_owned())
        .collect()
}
