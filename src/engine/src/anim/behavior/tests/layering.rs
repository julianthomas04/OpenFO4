use super::*;
use crate::anim::behavior::Value;

#[test]
fn an_additive_blender_child_applies_on_top_of_the_full_pose_blend() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let base_clip = graph.clip("Base", "Base.hkx", "looping");
    let lean_clip = graph.clip("Lean", "Lean.hkx", "looping");
    let base = graph.blender_child(base_clip, 1.0, None);
    let lean = graph.blender_child(lean_clip, 0.5, None);
    let blender = graph.blender("WithLean", &[base, lean], &[]);
    let mut clips = TestClips::default()
        .with("Base.hkx", constant_clip("Base", 1.0, 1.0))
        .with_additive("Lean.hkx", delta_clip("Lean", 2.0));
    let output = tick(&mut instance(&graph.file(blender), &mut clips), 0.1);
    assert_close(root_x(&output), 2.0);
    assert_eq!(arm_x(&output), REST_X);
}

#[test]
fn an_additive_layer_applies_to_rest_not_to_the_held_pose() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let clip = graph.clip("Lean", "Lean.hkx", "looping");
    let mut clips = TestClips::default().with_additive("Lean.hkx", delta_clip("Lean", 2.0));
    let mut instance = instance(&graph.file(clip), &mut clips);
    instance.set_unanimated_channels(crate::anim::behavior::UnanimatedChannels::HoldLast);
    for _ in 0..10 {
        let output = tick(&mut instance, 0.1);
        assert_close(root_x(&output), REST_X + 2.0);
    }
}

#[test]
fn an_additive_bone_switch_child_applies_to_rest_not_to_the_held_pose() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let lean = graph.clip("Lean", "Lean.hkx", "looping");
    let root_only = graph.node(
        "hkbBoneWeightArray",
        None,
        json!({ "boneWeights": { "Root": 1.0 } }),
    );
    let child = graph.node(
        "BSBoneSwitchGeneratorBoneData",
        None,
        json!({ "generator": lean, "boneWeights": root_only }),
    );
    let switch = graph.node(
        "BSBoneSwitchGenerator",
        Some("LeanSwitch"),
        json!({ "defaultGenerator": null, "children": [child] }),
    );
    let mut clips = TestClips::default().with_additive("Lean.hkx", delta_clip("Lean", 2.0));
    let mut instance = instance(&graph.file(switch), &mut clips);
    instance.set_unanimated_channels(crate::anim::behavior::UnanimatedChannels::HoldLast);
    for _ in 0..10 {
        let output = tick(&mut instance, 0.1);
        assert_close(root_x(&output), REST_X + 2.0);
    }
}

#[test]
fn an_additive_root_output_applies_to_the_reference_pose() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let clip = graph.clip("Lean", "Lean.hkx", "looping");
    let mut clips = TestClips::default().with_additive("Lean.hkx", delta_clip("Lean", 2.0));
    let output = tick(&mut instance(&graph.file(clip), &mut clips), 0.1);
    assert_close(root_x(&output), REST_X + 2.0);
}

#[test]
fn an_offset_animation_scrubs_its_additive_clip_by_the_offset_variable() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let pitch = graph.variable("Pitch", "real", json!(5.0));
    let base = graph.clip("Base", "Base.hkx", "looping");
    let offset = graph.clip("Offset", "Offset.hkx", "userControlled");
    let node = graph.node(
        "BSOffsetAnimationGenerator",
        Some("Aim"),
        json!({ "defaultGenerator": base, "offsetClipGenerator": offset,
                "fOffsetVariable": 0.0, "fOffsetRangeStart": 0.0, "fOffsetRangeEnd": 10.0 }),
    );
    graph.bind(node, "fOffsetVariable", pitch);
    let mut clips = TestClips::default()
        .with("Base.hkx", constant_clip("Base", 1.0, 1.0))
        .with_additive("Offset.hkx", ramp_clip("Offset", 1.0));
    let mut instance = instance(&graph.file(node), &mut clips);
    assert_close(root_x(&tick(&mut instance, 0.1)), 1.5);
    assert_close(
        root_x(&tick_with(&mut instance, 0.1, "Pitch", Value::Real(20.0))),
        2.0,
    );
}

#[test]
fn a_cyclic_blend_transition_freezes_then_cross_blends_to_the_new_blend() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let blend = graph.variable("Blend", "real", json!(0.0));
    let freeze = graph.event("Freeze");
    let cross = graph.event("Cross");
    let slow_clip = graph.clip("Slow", "Slow.hkx", "looping");
    let fast_clip = graph.clip("Fast", "Fast.hkx", "looping");
    let slow = graph.blender_child(slow_clip, 0.0, None);
    let fast = graph.blender_child(fast_clip, 1.0, None);
    let blender = graph.blender("Blend", &[slow, fast], &["parametricBlend"]);
    graph.bind(blender, "blendParameter", blend);
    let cyclic = graph.node(
        "BSCyclicBlendTransitionGenerator",
        Some("Cyclic"),
        json!({ "blenderGenerator": blender, "eventToFreezeBlendValue": { "id": freeze, "payload": null },
                "eventToCrossBlend": { "id": cross, "payload": null }, "fBlendParameter": 0.0,
                "fTransitionDuration": 1.0, "eBlendCurve": "linear" }),
    );
    let mut clips = TestClips::default()
        .with("Slow.hkx", constant_clip("Slow", 1.0, 1.0))
        .with("Fast.hkx", constant_clip("Fast", 1.0, 3.0));
    let mut instance = instance(&graph.file(cyclic), &mut clips);
    assert_close(root_x(&tick(&mut instance, 0.1)), 1.0);
    tick_event(&mut instance, 0.1, "Freeze");
    assert_close(
        root_x(&tick_with(&mut instance, 0.1, "Blend", Value::Real(1.0))),
        1.0,
    );
    assert_close(root_x(&tick_event(&mut instance, 0.5, "Cross")), 2.0);
    assert_close(root_x(&tick(&mut instance, 0.6)), 3.0);
}

#[test]
fn interp_value_moves_from_source_toward_target_by_gain_per_second() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let smoothed = graph.variable("Smoothed", "real", json!(0.0));
    let target = graph.variable("Target", "real", json!(10.0));
    let interp = graph.node(
        "BSInterpValueModifier",
        Some("Smooth"),
        json!({ "enable": true, "source": 0.0, "target": 0.0, "result": 0.0, "gain": 2.0 }),
    );
    graph.bind(interp, "source", smoothed);
    graph.bind(interp, "target", target);
    graph.bind(interp, "result", smoothed);
    let clip = graph.clip("Clip", "Idle.hkx", "looping");
    let root = graph.modifier_generator(interp, clip);
    let mut clips = TestClips::default().with("Idle.hkx", constant_clip("Idle", 1.0, 1.0));
    let mut instance = instance(&graph.file(root), &mut clips);
    let smoothed = variable(&instance, "Smoothed");
    tick(&mut instance, 0.0);
    tick(&mut instance, 0.25);
    assert_eq!(instance.variables().variable(smoothed), Value::Real(5.0));
    tick(&mut instance, 0.25);
    assert_eq!(instance.variables().variable(smoothed), Value::Real(7.5));
}
