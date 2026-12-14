//! A node that several active parents reach, as vanilla's weapon graph puts its default state
//! machine both under the default state and under every jump blend.

use super::*;

const STEP: f32 = 0.1;

/// `Shared` is a 2 s ramp (x = clip time) raising `Tick` at 0.25, 0.75, 1.25 and 1.75 s, under a
/// counter that raises `Send` on every second `Tick`. `AirBlend` blends an additive `JumpAdd` of
/// zero over the same `Shared` node. Returns the graph with `Shared` and `AirBlend`.
fn shared_and_air_blend() -> (Graph, i32, i32) {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let tick_event = graph.event("Tick");
    let send = graph.event("Send");
    let triggers = [0.25, 0.75, 1.25, 1.75]
        .into_iter()
        .map(|time| trigger(time, tick_event, false))
        .collect();
    let shared_clip = graph.clip_with_triggers("Shared", "Shared.hkx", "looping", triggers);
    let counter = graph.node(
        "BSEventEveryNEventsModifier",
        Some("EveryN"),
        json!({
            "enable": true,
            "eventToCheckFor": { "id": tick_event, "payload": null },
            "eventToSend": { "id": send, "payload": null },
            "numberOfEventsBeforeSend": 2,
            "minimumNumberOfEventsBeforeSend": 1,
            "randomizeNumberOfEvents": false
        }),
    );
    let shared = graph.modifier_generator(counter, shared_clip);
    let jump_clip = graph.clip("JumpAdd", "JumpAdd.hkx", "looping");
    let jump_child = graph.blender_child(jump_clip, 1.0, None);
    let shared_child = graph.blender_child(shared, 1.0, None);
    let air_blend = graph.blender("AirBlend", &[jump_child, shared_child], &[]);
    (graph, shared, air_blend)
}

fn shared_and_air_clips() -> TestClips {
    TestClips::default()
        .with("Shared.hkx", ramp_clip("Shared", 2.0))
        .with_additive("JumpAdd.hkx", delta_clip("JumpAdd", 0.0))
}

/// A state machine whose `Ground` state plays `Shared` and whose `Air` state plays `AirBlend`
/// (see [`shared_and_air_blend`]). `Jump` and `Land` switch between them over `fade` seconds with
/// `event_mode`.
fn ground_and_air(fade: f32, event_mode: &str) -> (BehaviorFile, TestClips) {
    let (mut graph, shared, air_blend) = shared_and_air_blend();
    let jump = graph.event("Jump");
    let land = graph.event("Land");
    let effect = graph.blend_effect_with(fade, "linear", event_mode);
    let states = [
        graph.state(
            "Ground",
            0,
            shared,
            vec![transition_with(jump, 1, None, Some(effect), &[])],
        ),
        graph.state(
            "Air",
            1,
            air_blend,
            vec![transition_with(land, 0, None, Some(effect), &[])],
        ),
    ];
    let machine = graph.machine("JumpMachine", &states, 0, vec![]);
    (graph.file(machine), shared_and_air_clips())
}

/// A manual selector that picks `Shared` (index 0) or `AirBlend` (index 1, see
/// [`shared_and_air_blend`]) by the variable `Pick` and fades between them over `fade` seconds with
/// `event_mode`.
fn selected_ground_or_air(fade: f32, event_mode: &str) -> (BehaviorFile, TestClips) {
    let (mut graph, shared, air_blend) = shared_and_air_blend();
    let pick = graph.variable("Pick", "int32", json!(0));
    let effect = graph.blend_effect_with(fade, "linear", event_mode);
    let selector = graph.node(
        "hkbManualSelectorGenerator",
        Some("GroundOrAir"),
        json!({ "generators": [shared, air_blend], "selectedGeneratorIndex": 0, "indexSelector": null,
                "selectedIndexCanChangeAfterActivate": true, "generatorChangedTransitionEffect": effect }),
    );
    graph.bind(selector, "selectedGeneratorIndex", pick);
    (graph.file(selector), shared_and_air_clips())
}

/// Starts the graph, switches it to the air with `to_air` in the first step and plays `steps`
/// steps of [`STEP`]. Returns the elapsed time after each step with the events the graph raised
/// in it.
fn switch_and_play(
    (file, mut clips): (BehaviorFile, TestClips),
    to_air: impl Fn(&mut BehaviorInstance) -> AnimOutput,
    steps: usize,
) -> Vec<(f32, Vec<String>)> {
    let mut instance = instance(&file, &mut clips);
    tick(&mut instance, 0.0);
    (1..=steps)
        .map(|step| {
            let output = if step == 1 {
                to_air(&mut instance)
            } else {
                tick(&mut instance, STEP)
            };
            (step as f32 * STEP, event_names(&instance, &output))
        })
        .collect()
}

fn jump_and_play(fade: f32, event_mode: &str, steps: usize) -> Vec<(f32, Vec<String>)> {
    switch_and_play(
        ground_and_air(fade, event_mode),
        |instance| tick_event(instance, STEP, "Jump"),
        steps,
    )
}

fn elapsed_when_raised(played: &[(f32, Vec<String>)], name: &str) -> Vec<f32> {
    played
        .iter()
        .filter(|(_, events)| events.iter().any(|event| event == name))
        .map(|&(elapsed, _)| (elapsed * 10.0).round() / 10.0)
        .collect()
}

#[test]
fn a_node_both_sides_of_a_fade_reach_advances_once_per_tick_and_resumes_after_it() {
    let (file, mut clips) = ground_and_air(0.5, "processAll");
    let mut instance = instance(&file, &mut clips);
    tick(&mut instance, 0.0);
    let mut elapsed = 0.0;
    for step in 1..=15 {
        let output = match step {
            1 => tick_event(&mut instance, STEP, "Jump"),
            8 => tick_event(&mut instance, STEP, "Land"),
            _ => tick(&mut instance, STEP),
        };
        elapsed += STEP;
        assert_close(root_x(&output), elapsed);
    }
}

#[test]
fn a_counter_in_a_node_both_sides_of_a_fade_reach_counts_each_event_once() {
    let played = jump_and_play(3.0, "processAll", 19);
    assert_eq!(elapsed_when_raised(&played, "Tick"), [0.3, 0.8, 1.3, 1.8]);
    assert_eq!(elapsed_when_raised(&played, "Send"), [0.8, 1.8]);
}

#[test]
fn a_shared_node_raises_its_events_although_the_layer_being_left_is_silenced() {
    let played = jump_and_play(3.0, "ignoreFromGenerator", 19);
    assert_eq!(elapsed_when_raised(&played, "Tick"), [0.3, 0.8, 1.3, 1.8]);
}

#[test]
fn a_shared_node_raises_its_events_although_the_selector_child_being_left_is_silenced() {
    let played = switch_and_play(
        selected_ground_or_air(3.0, "ignoreFromGenerator"),
        |instance| tick_with(instance, STEP, "Pick", Value::Int(1)),
        19,
    );
    assert_eq!(elapsed_when_raised(&played, "Tick"), [0.3, 0.8, 1.3, 1.8]);
}

#[test]
fn a_shared_node_a_later_parent_restarts_in_the_same_tick_starts_afresh_with_the_ticks_time() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    graph.variable("Restart", "real", json!(0.0));
    let shared = graph.clip("Shared", "Shared.hkx", "looping");
    let restart = graph.condition("Restart > 0.5");
    let again = graph.state(
        "Again",
        0,
        shared,
        vec![transition_with(-1, 0, Some(restart), None, &[])],
    );
    let machine = graph.machine("Restarter", &[again], 0, vec![]);
    let direct_child = graph.blender_child(shared, 1.0, None);
    let machine_child = graph.blender_child(machine, 1.0, None);
    let blender = graph.blender("Both", &[direct_child, machine_child], &[]);
    let mut clips = TestClips::default().with("Shared.hkx", ramp_clip("Shared", 2.0));
    let mut instance = instance(&graph.file(blender), &mut clips);
    tick(&mut instance, 0.0);
    assert_close(root_x(&tick(&mut instance, 0.5)), 0.5);
    // The blend advances the ramp first; the machine then restarts it, and the restarted ramp
    // plays the tick's 0.25 s.
    let restarted = tick_with(&mut instance, 0.25, "Restart", Value::Real(1.0));
    assert_close(root_x(&restarted), 0.25);
}
