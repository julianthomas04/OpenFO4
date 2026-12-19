use super::*;
use crate::anim::behavior::Value;

#[test]
fn a_blender_without_weight_shows_the_reference_pose_also_when_unanimated_channels_hold() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let go = graph.event("Go");
    let held_clip = graph.clip("HeldClip", "Held.hkx", "looping");
    let idle_clip = graph.clip("IdleClip", "Idle.hkx", "looping");
    let idle = graph.blender_child(idle_clip, 0.0, None);
    let blender = graph.blender("Unweighted", &[idle], &[]);
    let held = graph.state("Held", 0, held_clip, vec![transition(go, 1)]);
    let reference = graph.state("Reference", 1, blender, vec![]);
    let machine = graph.machine("M", &[held, reference], 0, vec![]);
    let mut clips = TestClips::default()
        .with("Held.hkx", constant_clip("Held", 1.0, 1.0))
        .with("Idle.hkx", constant_clip("Idle", 1.0, 9.0));
    let mut instance = instance(&graph.file(machine), &mut clips);
    instance.set_unanimated_channels(crate::anim::behavior::UnanimatedChannels::HoldLast);
    assert_close(root_x(&tick(&mut instance, 0.1)), 1.0);

    tick_event(&mut instance, 0.0, "Go");
    let output = tick(&mut instance, 0.1);

    assert_close(root_x(&output), REST_X);
}

#[test]
fn blender_weights_follow_bound_variables() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let walk_weight = graph.variable("WalkWeight", "real", json!(0.0));
    let idle_clip = graph.clip("IdleClip", "Idle.hkx", "looping");
    let walk_clip = graph.clip("WalkClip", "Walk.hkx", "looping");
    let idle_child = graph.blender_child(idle_clip, 1.0, None);
    let walk_child = graph.blender_child(walk_clip, 0.0, None);
    graph.bind(walk_child, "weight", walk_weight);
    let blender = graph.blender("Blend", &[idle_child, walk_child], &[]);
    let file = graph.file(blender);
    let mut clips = TestClips::default()
        .with("Idle.hkx", constant_clip("Idle", 1.0, 1.0))
        .with("Walk.hkx", constant_clip("Walk", 1.0, 3.0));
    let mut instance = instance(&file, &mut clips);

    assert_close(root_x(&tick(&mut instance, 0.1)), 1.0);
    assert_close(
        root_x(&tick_with(
            &mut instance,
            0.1,
            "WalkWeight",
            Value::Real(1.0),
        )),
        2.0,
    );
    assert_close(
        root_x(&tick_with(
            &mut instance,
            0.1,
            "WalkWeight",
            Value::Real(3.0),
        )),
        2.5,
    );
}

#[test]
fn parametric_blend_parameter_picks_the_neighbouring_children() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let direction = graph.variable("Direction", "real", json!(0.25));
    let slow_clip = graph.clip("SlowClip", "Slow.hkx", "looping");
    let fast_clip = graph.clip("FastClip", "Fast.hkx", "looping");
    let slow = graph.blender_child(slow_clip, 0.0, None);
    let fast = graph.blender_child(fast_clip, 1.0, None);
    let blender = graph.blender("Blend", &[slow, fast], &["parametricBlend"]);
    graph.bind(blender, "blendParameter", direction);
    let file = graph.file(blender);
    let mut clips = TestClips::default()
        .with("Slow.hkx", constant_clip("Slow", 1.0, 1.0))
        .with("Fast.hkx", constant_clip("Fast", 1.0, 2.0));
    let mut instance = instance(&file, &mut clips);

    assert_close(root_x(&tick(&mut instance, 0.1)), 1.25);
}

#[test]
fn child_bone_weights_limit_a_child_to_its_bones() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let body_clip = graph.clip("BodyClip", "Body.hkx", "looping");
    let arm_clip = graph.clip("ArmClip", "Arm.hkx", "looping");
    let arm_only = graph.node(
        "hkbBoneWeightArray",
        None,
        json!({ "boneWeights": { "Arm": 1.0 } }),
    );
    let body = graph.blender_child(body_clip, 1.0, None);
    let arm = graph.blender_child(arm_clip, 1.0, Some(arm_only));
    let blender = graph.blender("Layered", &[body, arm], &[]);
    let file = graph.file(blender);
    let mut clips = TestClips::default()
        .with(
            "Body.hkx",
            clip_on("Body", 1.0, &[("Root", 1.0), ("Arm", 1.0)], vec![]),
        )
        .with(
            "Arm.hkx",
            clip_on("Arm", 1.0, &[("Root", 9.0), ("Arm", 9.0)], vec![]),
        );
    let mut instance = instance(&file, &mut clips);

    let output = tick(&mut instance, 0.1);
    assert_close(root_x(&output), 1.0);
    assert_close(arm_x(&output), 5.0);
}

#[test]
fn a_joint_no_child_animates_keeps_the_reference_pose() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let clip = graph.clip("RootOnly", "Root.hkx", "looping");
    let file = graph.file(clip);
    let mut clips = TestClips::default().with("Root.hkx", constant_clip("Root", 1.0, 4.0));
    let output = tick(&mut instance(&file, &mut clips), 0.1);
    assert_eq!(root_x(&output), 4.0);
    assert_eq!(arm_x(&output), REST_X);
}

/// Two looping cycles of different length, each with one footstep marker halfway through.
fn synced_walk_run(flags: &[&str]) -> (BehaviorFile, TestClips) {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let run_weight = graph.variable("RunWeight", "real", json!(0.7));
    let walk_clip = graph.clip("WalkClip", "Walk.hkx", "looping");
    let run_clip = graph.clip("RunClip", "Run.hkx", "looping");
    let walk = graph.blender_child(walk_clip, 0.3, None);
    let run = graph.blender_child(run_clip, 0.7, None);
    graph.bind(run, "weight", run_weight);
    let blender = graph.blender("Move", &[walk, run], flags);
    let file = graph.file(blender);
    let clips = TestClips::default()
        .with(
            "Walk.hkx",
            clip_on("Walk", 1.0, &[("Root", 1.0)], vec![marker(0.5, "FootLeft")]),
        )
        .with(
            "Run.hkx",
            clip_on("Run", 2.0, &[("Root", 2.0)], vec![marker(1.0, "FootLeft")]),
        );
    (file, clips)
}

fn annotations(instance: &mut BehaviorInstance, ticks: usize, dt: f32) -> Vec<(String, String)> {
    (0..ticks)
        .flat_map(|_| tick(instance, dt).annotations)
        .map(|annotation| (annotation.text, annotation.clip))
        .collect()
}

#[test]
fn a_synced_blend_annotates_only_from_its_heaviest_child() {
    let (file, mut clips) = synced_walk_run(&["sync"]);
    let mut instance = instance(&file, &mut clips);
    let cycle = 0.3 * 1.0 + 0.7 * 2.0;
    let fired = annotations(&mut instance, 17, cycle / 16.0);
    assert_eq!(fired, [("FootLeft".to_owned(), "Run".to_owned())]);

    let fired = annotations(&mut instance, 1, 0.0);
    assert_eq!(fired, Vec::<(String, String)>::new());
    let walk_heavier = tick_with(&mut instance, 0.0, "RunWeight", Value::Real(0.1));
    assert_eq!(walk_heavier.annotations, Vec::<Annotation>::new());
    let cycle = 0.75 * 1.0 + 0.25 * 2.0;
    let fired = annotations(&mut instance, 16, cycle / 16.0);
    assert_eq!(
        fired,
        [("FootLeft".to_owned(), "Run".to_owned())],
        "the child latched at the cycle start annotates until the next wrap"
    );
    let fired = annotations(&mut instance, 16, cycle / 16.0);
    assert_eq!(fired, [("FootLeft".to_owned(), "Walk".to_owned())]);
}

#[test]
fn an_unsynced_blend_annotates_from_every_weighted_child() {
    let (file, mut clips) = synced_walk_run(&[]);
    let mut instance = instance(&file, &mut clips);
    let fired = annotations(&mut instance, 21, 0.1);
    assert_eq!(
        fired,
        [
            ("FootLeft".to_owned(), "Walk".to_owned()),
            ("FootLeft".to_owned(), "Run".to_owned()),
            ("FootLeft".to_owned(), "Walk".to_owned()),
        ]
    );
}

#[test]
fn synced_children_stay_in_phase() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let short = graph.clip("Short", "Short.hkx", "looping");
    let long = graph.clip("Long", "Long.hkx", "looping");
    let short_child = graph.blender_child(short, 0.5, None);
    let long_child = graph.blender_child(long, 0.5, None);
    let blender = graph.blender("Synced", &[short_child, long_child], &["sync"]);
    let file = graph.file(blender);
    let mut clips = TestClips::default()
        .with("Short.hkx", ramp_clip("Short", 1.0))
        .with("Long.hkx", ramp_clip("Long", 3.0));
    let mut instance = instance(&file, &mut clips);
    // The shared cycle lasts 0.5 * 1 + 0.5 * 3 = 2 s; after 0.5 s both are a quarter through.
    tick(&mut instance, 0.0);
    let output = tick(&mut instance, 0.5);
    let blended = 0.5 * 0.25 + 0.5 * 0.75;
    assert_close(root_x(&output), blended);
}

#[test]
fn a_child_a_synced_blend_starts_takes_the_shared_phase_and_moves_with_it_in_the_same_tick() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let joining_weight = graph.variable("JoiningWeight", "real", json!(0.0));
    let running = graph.clip("Running", "Running.hkx", "looping");
    let joining = graph.clip("Joining", "Joining.hkx", "looping");
    let running_child = graph.blender_child(running, 1.0, None);
    let joining_child = graph.blender_child(joining, 0.0, None);
    graph.bind(joining_child, "weight", joining_weight);
    let blender = graph.blender("Synced", &[running_child, joining_child], &["sync"]);
    let mut clips = TestClips::default()
        .with("Running.hkx", ramp_clip("Running", 1.0))
        .with("Joining.hkx", ramp_clip("Joining", 1.0));
    let mut instance = instance(&graph.file(blender), &mut clips);
    tick(&mut instance, 0.0);
    tick(&mut instance, 0.25);
    // The joining child starts at the shared quarter and both move on to half the 1 s cycle.
    let joined = tick_with(&mut instance, 0.25, "JoiningWeight", Value::Real(1.0));
    assert_close(root_x(&joined), 0.5);
}

#[test]
fn a_synced_blend_keeps_the_annotating_child_for_the_whole_cycle() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let run_weight = graph.variable("RunWeight", "real", json!(0.4));
    let walk_clip = graph.clip("WalkClip", "Walk.hkx", "looping");
    let run_clip = graph.clip("RunClip", "Run.hkx", "looping");
    let walk = graph.blender_child(walk_clip, 0.6, None);
    let run = graph.blender_child(run_clip, 0.4, None);
    graph.bind(run, "weight", run_weight);
    let blender = graph.blender("Move", &[walk, run], &["sync"]);
    let mut clips = TestClips::default()
        .with(
            "Walk.hkx",
            clip_on("Walk", 1.0, &[("Root", 1.0)], vec![marker(0.5, "FootLeft")]),
        )
        .with(
            "Run.hkx",
            clip_on("Run", 1.0, &[("Root", 2.0)], vec![marker(0.45, "FootLeft")]),
        );
    let mut instance = instance(&graph.file(blender), &mut clips);

    let mut fired = annotations(&mut instance, 1, 0.47);
    let run_heavier = tick_with(&mut instance, 0.1, "RunWeight", Value::Real(0.8));
    fired.extend(
        run_heavier
            .annotations
            .into_iter()
            .map(|a| (a.text, a.clip)),
    );
    fired.extend(annotations(&mut instance, 4, 0.1));
    assert_eq!(
        fired,
        [("FootLeft".to_owned(), "Walk".to_owned())],
        "one step in the first cycle"
    );

    let next_cycle = annotations(&mut instance, 10, 0.1);
    assert_eq!(
        next_cycle,
        [("FootLeft".to_owned(), "Run".to_owned())],
        "the heavier child from the wrap on"
    );
}

#[test]
fn a_sync_master_alone_sets_the_cycle_length() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let master = graph.variable("Master", "int32", json!(1));
    let short = graph.clip("Short", "Short.hkx", "looping");
    let long = graph.clip("Long", "Long.hkx", "looping");
    let short_child = graph.blender_child(short, 0.5, None);
    let long_child = graph.blender_child(long, 0.5, None);
    let blender = graph.blender("Synced", &[short_child, long_child], &["sync"]);
    graph.bind(blender, "indexOfSyncMasterChild", master);
    let mut clips = TestClips::default()
        .with("Short.hkx", ramp_clip("Short", 1.0))
        .with("Long.hkx", ramp_clip("Long", 3.0));
    let mut instance = instance(&graph.file(blender), &mut clips);
    tick(&mut instance, 0.0);
    // The 3 s master alone drives the phase: after 1.5 s both are halfway.
    let output = tick(&mut instance, 1.5);
    assert_close(root_x(&output), 0.5 * 0.5 + 0.5 * 1.5);
}

#[test]
fn a_kept_active_child_without_weight_keeps_playing_but_does_not_annotate() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let ramp_weight = graph.variable("RampWeight", "real", json!(0.0));
    let base_clip = graph.clip("BaseClip", "Base.hkx", "looping");
    let ramp_clip_node = graph.clip("RampClip", "Ramp.hkx", "looping");
    let base = graph.blender_child(base_clip, 0.0, None);
    let ramp = graph.blender_child(ramp_clip_node, 0.0, None);
    graph.bind(ramp, "weight", ramp_weight);
    let blender = graph.blender(
        "Kept",
        &[base, ramp],
        &["dontDeactivateChildrenWithZeroWeights"],
    );
    graph.bind(base, "weight", ramp_weight);
    let mut clips = TestClips::default()
        .with("Base.hkx", constant_clip("Base", 1.0, 1.0))
        .with(
            "Ramp.hkx",
            Clip::new(
                "Ramp".to_owned(),
                1.0,
                Cycle::Loop,
                ramp_clip("Ramp", 1.0).tracks().to_vec(),
                vec![marker(0.05, "Tap")],
            )
            .unwrap(),
        );
    let mut instance = instance(&graph.file(blender), &mut clips);
    tick(&mut instance, 0.0);
    let silent = tick(&mut instance, 0.2);
    assert_eq!(silent.annotations, Vec::<Annotation>::new());
    // The ramp kept its clock while weightless: it is at 0.3 s, not restarted at 0.1 s.
    let weighted = tick_with(&mut instance, 0.1, "RampWeight", Value::Real(1.0));
    assert_close(root_x(&weighted), 0.5 * 1.0 + 0.5 * 0.3);
}

/// A synced Walk/Run blend with weights bound to variables, and an extra child.
fn synced_with_extra(
    walk_marker: f32,
    run_marker: f32,
    walk_weight: f32,
    run_weight: f32,
    extra: Option<(&str, f32)>,
) -> (BehaviorFile, TestClips) {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let walk_var = graph.variable("WalkWeight", "real", json!(walk_weight));
    let run_var = graph.variable("RunWeight", "real", json!(run_weight));
    let walk_clip = graph.clip("WalkClip", "Walk.hkx", "looping");
    let run_clip = graph.clip("RunClip", "Run.hkx", "looping");
    let walk = graph.blender_child(walk_clip, walk_weight, None);
    let run = graph.blender_child(run_clip, run_weight, None);
    graph.bind(walk, "weight", walk_var);
    graph.bind(run, "weight", run_var);
    let mut children = vec![walk, run];
    let mut clips = TestClips::default()
        .with(
            "Walk.hkx",
            clip_on(
                "Walk",
                1.0,
                &[("Root", 1.0)],
                vec![marker(walk_marker, "FootLeft")],
            ),
        )
        .with(
            "Run.hkx",
            clip_on(
                "Run",
                1.0,
                &[("Root", 2.0)],
                vec![marker(run_marker, "FootLeft")],
            ),
        );
    if let Some((kind, weight)) = extra {
        let generator = match kind {
            "additive" => {
                clips = clips.with_additive("Lean.hkx", delta_clip("Lean", 0.5));
                graph.clip("LeanClip", "Lean.hkx", "looping")
            }
            _ => graph.node("hkbReferencePoseGenerator", Some("Rest"), json!({})),
        };
        children.push(graph.blender_child(generator, weight, None));
    }
    let blender = graph.blender("Move", &children, &["sync"]);
    (graph.file(blender), clips)
}

fn clips_of(fired: &[(String, String)]) -> Vec<&str> {
    fired.iter().map(|(_, clip)| clip.as_str()).collect()
}

#[test]
fn an_additive_child_never_becomes_the_annotator_of_a_synced_blend() {
    let (file, mut clips) = synced_with_extra(0.5, 0.5, 0.6, 0.4, Some(("additive", 1.0)));
    let mut instance = instance(&file, &mut clips);
    let fired = annotations(&mut instance, 10, 0.1);
    assert_eq!(clips_of(&fired), ["Walk"]);
}

#[test]
fn a_child_without_a_cycle_never_becomes_the_annotator_of_a_synced_blend() {
    let (file, mut clips) = synced_with_extra(0.5, 0.5, 0.3, 0.2, Some(("reference", 1.0)));
    let mut instance = instance(&file, &mut clips);
    let fired = annotations(&mut instance, 10, 0.1);
    assert_eq!(clips_of(&fired), ["Walk"]);
}

/// Runs one cycle in which `fading` drops to weight 0 at phase 0.31.
fn steps_when_the_annotator_fades_mid_cycle(walk_first: bool) -> Vec<(String, String)> {
    let (walk_weight, run_weight) = if walk_first { (0.6, 0.4) } else { (0.4, 0.6) };
    let (file, mut clips) = synced_with_extra(0.5, 0.2, walk_weight, run_weight, None);
    let mut instance = instance(&file, &mut clips);
    let mut fired = annotations(&mut instance, 1, 0.31);
    let fading = if walk_first {
        "WalkWeight"
    } else {
        "RunWeight"
    };
    let faded = tick_with(&mut instance, 0.05, fading, Value::Real(0.0));
    fired.extend(faded.annotations.into_iter().map(|a| (a.text, a.clip)));
    fired.extend(annotations(&mut instance, 6, 0.1));
    fired
}

#[test]
fn a_latched_annotator_that_loses_its_weight_still_steps_once_this_cycle() {
    assert_eq!(
        clips_of(&steps_when_the_annotator_fades_mid_cycle(true)),
        ["Walk"]
    );
}

#[test]
fn a_latched_annotator_that_already_stepped_does_not_hand_over_a_second_step() {
    assert_eq!(
        clips_of(&steps_when_the_annotator_fades_mid_cycle(false)),
        ["Run"]
    );
}

/// A root blender of a full-pose clip at x = 4 (weight 1) and a nested blender over `nested`
/// (clip file, x, weight variable name and value) with weight 1.
fn full_pose_beside_a_nested_blender(
    nested: &[(&str, f32, bool, f32)],
) -> (BehaviorFile, TestClips) {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let base_clip = graph.clip("BaseClip", "Base.hkx", "looping");
    let mut clips = TestClips::default().with("Base.hkx", constant_clip("Base", 1.0, 4.0));
    let mut inner_children = Vec::new();
    for (file, x, additive, weight) in nested {
        let generator = graph.clip(file, file, "looping");
        clips = if *additive {
            clips.with_additive(file, delta_clip(file, *x))
        } else {
            clips.with(file, constant_clip(file, 1.0, *x))
        };
        inner_children.push(graph.blender_child(generator, *weight, None));
    }
    let inner = graph.blender("Inner", &inner_children, &[]);
    let base = graph.blender_child(base_clip, 1.0, None);
    let layers = graph.blender_child(inner, 1.0, None);
    let root = graph.blender("Root", &[base, layers], &[]);
    (graph.file(root), clips)
}

#[test]
fn a_nested_blender_of_additive_children_layers_its_deltas_on_the_full_pose_beside_it() {
    let (file, mut clips) = full_pose_beside_a_nested_blender(&[
        ("TurnAdd.hkx", 0.5, true, 1.0),
        ("JiggleAdd.hkx", 0.25, true, 1.0),
    ]);
    let mut instance = instance(&file, &mut clips);

    assert_close(root_x(&tick(&mut instance, 0.1)), 4.75);
}

#[test]
fn the_weights_of_a_nested_additive_blenders_children_scale_their_deltas() {
    let (file, mut clips) = full_pose_beside_a_nested_blender(&[
        ("TurnAdd.hkx", 0.5, true, 0.5),
        ("JiggleAdd.hkx", 0.25, true, 1.0),
    ]);
    let mut instance = instance(&file, &mut clips);

    assert_close(root_x(&tick(&mut instance, 0.1)), 4.5);
}

#[test]
fn a_nested_blender_that_also_has_a_full_pose_child_stays_a_full_pose() {
    let (file, mut clips) = full_pose_beside_a_nested_blender(&[
        ("Pose.hkx", 2.0, false, 1.0),
        ("TurnAdd.hkx", 0.5, true, 1.0),
    ]);
    let mut instance = instance(&file, &mut clips);

    // Inner: the full pose 2 with the delta on top = 2.5; the root averages it with 4.
    assert_close(root_x(&tick(&mut instance, 0.1)), 3.25);
}

/// `Idle` keys `Root` (x = 1) only; `Sprint` keys `Root` (x = 2) and `Arm` (x = 8), as the
/// unarmed idle and sprint leave and key the collarbones and `Camera Control`. `Go` fades from
/// `Idle` to `Sprint` and `Stop` back, each over 0.4 s on a linear curve. `Sprint` is `sprint`.
fn idle_and_sprint(sprint: impl FnOnce(&mut Graph) -> i32) -> BehaviorInstance {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let go = graph.event("Go");
    let stop = graph.event("Stop");
    let effect = graph.blend_effect(0.4, "linear");
    let idle_clip = graph.clip("IdleClip", "Idle.hkx", "looping");
    let sprint_generator = sprint(&mut graph);
    let idle = graph.state(
        "Idle",
        0,
        idle_clip,
        vec![transition_with(go, 1, None, Some(effect), &[])],
    );
    let sprinting = graph.state(
        "Sprint",
        1,
        sprint_generator,
        vec![transition_with(stop, 0, None, Some(effect), &[])],
    );
    let machine = graph.machine("Move", &[idle, sprinting], 0, vec![]);
    let mut clips = TestClips::default()
        .with("Idle.hkx", constant_clip("Idle", 1.0, 1.0))
        .with(
            "Sprint.hkx",
            clip_on("Sprint", 1.0, &[("Root", 2.0), ("Arm", 8.0)], vec![]),
        )
        .with("Arm.hkx", clip_on("Arm", 1.0, &[("Arm", 8.0)], vec![]));
    let mut instance = instance(&graph.file(machine), &mut clips);
    tick(&mut instance, 0.0);
    instance
}

fn sprint_clip(graph: &mut Graph) -> i32 {
    graph.clip("SprintClip", "Sprint.hkx", "looping")
}

/// The arm's x over a fade in and, once it has ended, a fade out.
fn arm_through_go_and_stop(instance: &mut BehaviorInstance) -> Vec<f32> {
    let mut arms = vec![arm_x(&tick_event(instance, 0.1, "Go"))];
    arms.extend((0..4).map(|_| arm_x(&tick(instance, 0.1))));
    arms.push(arm_x(&tick_event(instance, 0.1, "Stop")));
    arms.extend((0..4).map(|_| arm_x(&tick(instance, 0.1))));
    arms
}

/// A joint only the state faded to animates fades in from the reference pose with that state's
/// weight, and back out with it, as vanilla's `Camera Control` ramps over a sprint transition.
#[test]
fn a_joint_only_one_side_of_a_transition_animates_fades_with_that_sides_weight() {
    let mut instance = idle_and_sprint(sprint_clip);
    let arms = arm_through_go_and_stop(&mut instance);
    let toward_sprint = |weight: f32| REST_X + (8.0 - REST_X) * weight;
    let expected = [0.25, 0.5, 0.75, 1.0, 1.0, 0.75, 0.5, 0.25, 0.0, 0.0].map(toward_sprint);
    for (tick, (actual, expected)) in arms.iter().zip(expected).enumerate() {
        assert!((actual - expected).abs() < 1e-4, "tick {tick}: {arms:?}");
    }
}

/// A side that animates a joint only through a weak, masked blender child still owns that joint
/// in a transition: masks select joints, they do not leave them to the reference pose.
#[test]
fn a_joint_a_side_animates_through_a_masked_child_is_not_pulled_to_the_reference_pose() {
    let mut instance = idle_and_sprint(|graph| {
        let body_clip = graph.clip("BodyClip", "Idle.hkx", "looping");
        let arm_clip = graph.clip("ArmClip", "Arm.hkx", "looping");
        let arm_only = graph.node(
            "hkbBoneWeightArray",
            None,
            json!({ "boneWeights": { "Arm": 1.0 } }),
        );
        let body = graph.blender_child(body_clip, 1.0, None);
        let arm = graph.blender_child(arm_clip, 0.01, Some(arm_only));
        graph.blender("Masked", &[body, arm], &[])
    });
    let arms = arm_through_go_and_stop(&mut instance);
    let toward_masked = |weight: f32| REST_X + (8.0 - REST_X) * weight;
    for (tick, weight) in [0.25, 0.5, 0.75, 1.0].into_iter().enumerate() {
        assert!(
            (arms[tick] - toward_masked(weight)).abs() < 1e-4,
            "tick {tick}: {arms:?}"
        );
    }
}

/// `Idle` keys `Root` only; `Sprint` keys `Root` and, if `sprint_keys_arm`, `Arm`. `Go` fades from
/// `Idle` to `Sprint` over 0.4 s on a linear curve. The machine is beside a clip that keys only
/// `Arm` (x = 3), in a blender whose children weigh the same.
fn transition_beside_an_arm_clip(sprint_keys_arm: bool) -> BehaviorInstance {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let go = graph.event("Go");
    let effect = graph.blend_effect(0.4, "linear");
    let idle_clip = graph.clip("IdleClip", "Idle.hkx", "looping");
    let sprint_clip = graph.clip("SprintClip", "Sprint.hkx", "looping");
    let idle = graph.state(
        "Idle",
        0,
        idle_clip,
        vec![transition_with(go, 1, None, Some(effect), &[])],
    );
    let sprinting = graph.state("Sprint", 1, sprint_clip, vec![]);
    let machine = graph.machine("Move", &[idle, sprinting], 0, vec![]);
    let arm_clip = graph.clip("ArmClip", "Arm.hkx", "looping");
    let moving = graph.blender_child(machine, 1.0, None);
    let arm = graph.blender_child(arm_clip, 1.0, None);
    let root = graph.blender("Layers", &[moving, arm], &[]);
    let sprint_keys: &[(&str, f32)] = if sprint_keys_arm {
        &[("Root", 2.0), ("Arm", 8.0)]
    } else {
        &[("Root", 2.0)]
    };
    let mut clips = TestClips::default()
        .with("Idle.hkx", constant_clip("Idle", 1.0, 1.0))
        .with("Sprint.hkx", clip_on("Sprint", 1.0, sprint_keys, vec![]))
        .with("Arm.hkx", clip_on("Arm", 1.0, &[("Arm", 3.0)], vec![]));
    let mut instance = instance(&graph.file(root), &mut clips);
    tick(&mut instance, 0.0);
    instance
}

/// A joint no side of a transition animates stays uncovered, so the clip beside the transition
/// supplies it instead of averaging with the reference pose.
#[test]
fn a_joint_no_side_of_a_transition_animates_is_left_to_the_layer_beside_it() {
    let mut instance = transition_beside_an_arm_clip(false);
    assert_close(arm_x(&tick_event(&mut instance, 0.1, "Go")), 3.0);
}

/// The reference pose that fills a joint only one side animates covers its share of the joint
/// like the side does: a quarter into the fade the transition's `Arm` is a quarter of the way
/// from the reference pose to the sprint's, with full coverage, and the clip beside it weighs
/// the same.
#[test]
fn the_reference_pose_in_a_transition_covers_its_share_of_the_joint() {
    let mut instance = transition_beside_an_arm_clip(true);
    let transition_arm = REST_X + (8.0 - REST_X) * 0.25;
    assert_close(
        arm_x(&tick_event(&mut instance, 0.1, "Go")),
        f32::midpoint(transition_arm, 3.0),
    );
}
