//! A node that several active parents reach, as vanilla's weapon graph puts its default state
//! machine both under the default state and under every jump blend.

use super::*;

const STEP: f32 = 0.1;

/// `Ground` plays `Shared`, a 2 s ramp (x = clip time) raising `Tick` at 0.25, 0.75, 1.25 and
/// 1.75 s, under a counter that raises `Send` on every second `Tick`. `Air` blends an additive
/// `JumpAdd` of zero over the same `Shared` node. `Jump` and `Land` switch between them over
/// `fade` seconds with `event_mode`.
fn ground_and_air(fade: f32, event_mode: &str) -> (BehaviorFile, TestClips) {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let jump = graph.event("Jump");
    let land = graph.event("Land");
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
    let clips = TestClips::default()
        .with("Shared.hkx", ramp_clip("Shared", 2.0))
        .with_additive("JumpAdd.hkx", delta_clip("JumpAdd", 0.0));
    (graph.file(machine), clips)
}

/// Starts the graph, sends `Jump` with the first step and plays `steps` steps of [`STEP`].
/// Returns the elapsed time after each step with the events the graph raised in it.
fn jump_and_play(fade: f32, event_mode: &str, steps: usize) -> Vec<(f32, Vec<String>)> {
    let (file, mut clips) = ground_and_air(fade, event_mode);
    let mut instance = instance(&file, &mut clips);
    tick(&mut instance, 0.0);
    (1..=steps)
        .map(|step| {
            let output = if step == 1 {
                tick_event(&mut instance, STEP, "Jump")
            } else {
                tick(&mut instance, STEP)
            };
            (step as f32 * STEP, event_names(&instance, &output))
        })
        .collect()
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
