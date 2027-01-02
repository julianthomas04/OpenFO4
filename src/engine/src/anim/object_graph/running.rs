//! One placed object's running behavior graph: events in, pose and event stream out.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;

use super::rig_clips::RigClips;
use crate::anim::behavior::{
    AnimOutput, BehaviorInstance, CompiledBehavior, EventId, NameTable, UnanimatedChannels,
    VariableError,
};
use crate::anim::skeleton::Trs;

/// Two events of a graph whose names differ only in case: a name from a script cannot choose
/// between them.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the graph's events '{first}' and '{second}' differ only in case")]
pub struct EventsDifferOnlyInCase {
    pub first: String,
    pub second: String,
}

/// A graph's events by the name a script gives, compared without regard to ASCII case: the
/// game's own scripts name graph events in another case than the graph does (the extendable
/// catwalk's `Default2StateActivator` plays `stage2` on a `StagesCycle` graph whose event is
/// `Stage2`). A graph whose events differ only in case is refused, so neither a script's name
/// nor a text key of its clips can name two of them.
#[derive(Debug)]
pub struct ScriptEvents {
    /// The graph's event names, by [`EventId`].
    names: Vec<String>,
}

impl ScriptEvents {
    pub fn new(table: &NameTable) -> Result<Self, EventsDifferOnlyInCase> {
        let names: Vec<String> = (0..table.event_count())
            .map(|index| table.event_name(EventId(index as u32)).to_owned())
            .collect();
        let mut seen: HashMap<String, &str> = HashMap::with_capacity(names.len());
        for name in &names {
            match seen.entry(name.to_ascii_lowercase()) {
                Entry::Occupied(taken) => {
                    return Err(EventsDifferOnlyInCase {
                        first: (*taken.get()).to_owned(),
                        second: name.clone(),
                    });
                }
                Entry::Vacant(free) => {
                    free.insert(name);
                }
            }
        }
        Ok(Self { names })
    }

    /// A graph has few events, so a scan that allocates nothing beats hashing a folded copy.
    fn find(&self, name: &str) -> Option<EventId> {
        self.names
            .iter()
            .position(|event| event.eq_ignore_ascii_case(name))
            .map(|index| EventId(index as u32))
    }

    fn name(&self, event: EventId) -> &str {
        &self.names[event.0 as usize]
    }

    fn names(&self) -> impl Iterator<Item = &str> {
        self.names.iter().map(String::as_str)
    }
}

/// Why a running graph did not take an event.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum IgnoredEvent {
    #[error("the graph has no event '{event}'")]
    UnknownEvent { event: String },
    #[error("the graph's state '{state}' has no transition on '{event}'")]
    NotAcceptedInState { state: String, event: String },
}

#[derive(Clone, Debug, PartialEq)]
pub enum EventReply {
    /// The event was delivered and the graph moved on. `time_left` is how long the longest
    /// single-play clip now running still plays; `None` when none runs (a looping clip or none).
    Accepted {
        time_left: Option<f32>,
    },
    Ignored(IgnoredEvent),
}

pub struct ObjectGraph {
    instance: BehaviorInstance,
    events: Arc<ScriptEvents>,
    /// The text keys of the clips the graph's sequences can play.
    text_keys: Arc<[String]>,
    output: AnimOutput,
    /// Event names and text keys since the last [`Self::take_stream`], in the order of
    /// [`Self::collect_output`].
    stream: Vec<String>,
    /// The active state path before the last [`Self::tick`] or accepted [`Self::send_event`].
    path_before: Vec<Arc<str>>,
}

impl ObjectGraph {
    /// A graph at its start state, its sequences taken from `clips` and the events scripts send
    /// looked up in `events`. `seed` fixes the graph's random choices. A channel the playing
    /// sequences do not key keeps the value of the previous tick (unmeasured: nothing shows what
    /// the original shows there).
    pub fn new(
        compiled: Arc<CompiledBehavior>,
        events: Arc<ScriptEvents>,
        clips: &mut RigClips,
        seed: u64,
    ) -> Self {
        let mut instance = BehaviorInstance::new(compiled, seed, clips);
        instance.set_unanimated_channels(UnanimatedChannels::HoldLast);
        Self {
            instance,
            events,
            text_keys: clips.text_keys(),
            output: AnimOutput::default(),
            stream: Vec::new(),
            path_before: Vec::new(),
        }
    }

    pub fn instance(&self) -> &BehaviorInstance {
        &self.instance
    }

    /// Every name the graph can ever put into [`Self::take_stream`]: its events and the text keys
    /// of the clips it can play, as the graph spells them. The graph never swaps in another graph
    /// or binds other clips, so nothing else can come.
    pub fn raisable_names(&self) -> impl Iterator<Item = &str> {
        self.events
            .names()
            .chain(self.text_keys.iter().map(String::as_str))
    }

    /// Whether the graph has an event `name` names as a script's name does: ASCII case does not
    /// matter, blanks do. A text key of a clip is no event.
    pub fn has_event(&self, name: &str) -> bool {
        self.events.find(name).is_some()
    }

    /// The file of the graph's root behavior.
    pub fn graph_name(&self) -> &str {
        self.instance
            .behavior()
            .graph_files()
            .first()
            .map_or("", String::as_str)
    }

    /// The local pose of the last tick, one transform per joint of the model's skeleton.
    pub fn pose(&self) -> &[Trs] {
        &self.output.local_pose
    }

    /// The text keys the clips of the last tick or accepted event crossed, each with the graph
    /// event it raised, if any.
    #[cfg(test)]
    pub fn annotations(&self) -> &[crate::anim::behavior::Annotation] {
        &self.output.annotations
    }

    /// The names of the active states from the root down, joined with `/`.
    pub fn state_path(&self) -> String {
        self.output.active_state_path.join("/")
    }

    /// The active clip generators with their clip times.
    #[cfg(test)]
    pub fn active_clips(&self) -> Vec<crate::anim::behavior::ActiveClip> {
        self.instance.active_clip_states()
    }

    /// The state path before the last tick or accepted event, joined with `/`.
    pub fn state_path_before(&self) -> String {
        self.path_before.join("/")
    }

    /// The state path before and after the last tick or accepted event, when it moved. Costs
    /// nothing unless the path changed, so a caller may ask every tick.
    pub fn state_move(&self) -> Option<(String, String)> {
        (self.path_before != self.output.active_state_path)
            .then(|| (self.state_path_before(), self.state_path()))
    }

    /// Advances the graph by `dt` seconds.
    pub fn tick(&mut self, dt: f32) -> Result<(), VariableError> {
        self.path_before.clone_from(&self.output.active_state_path);
        self.instance.tick_into(dt, &[], &[], &mut self.output)?;
        self.collect_output();
        Ok(())
    }

    /// Delivers the graph event `name` (a script's name, see [`ScriptEvents`]) if the graph is in
    /// a state that takes it, and ticks by zero seconds so the new state's first pose, its time
    /// left and the events it raised at once are in place when this returns. The answer is
    /// decided before the tick: a transition that has a condition can still refuse afterwards,
    /// which the graphs of the allow-list do not have.
    pub fn send_event(&mut self, name: &str) -> Result<EventReply, VariableError> {
        let Some(event) = self.events.find(name) else {
            return Ok(EventReply::Ignored(IgnoredEvent::UnknownEvent {
                event: name.to_owned(),
            }));
        };
        if !self.instance.in_state_left_on(event) {
            return Ok(EventReply::Ignored(IgnoredEvent::NotAcceptedInState {
                state: self.state_path(),
                event: name.to_owned(),
            }));
        }
        self.path_before.clone_from(&self.output.active_state_path);
        self.instance
            .tick_into(0.0, &[], &[event], &mut self.output)?;
        self.collect_output();
        Ok(EventReply::Accepted {
            time_left: self.instance.single_play_left(),
        })
    }

    /// The graph's event that `unknown`, a name [`Self::send_event`] answered with
    /// [`IgnoredEvent::UnknownEvent`], names once its surrounding blanks are cut; scripts get no
    /// such match.
    pub fn near_event(&self, unknown: &str) -> Option<&str> {
        let trimmed = unknown.trim();
        if trimmed.len() == unknown.len() {
            return None;
        }
        self.events
            .find(trimmed)
            .map(|event| self.events.name(event))
    }

    /// Whether the graph shows a still pose that only an event can change: no transition is
    /// still blending and every running clip is a single-play clip that reached its end.
    pub fn is_settled(&self) -> bool {
        !self.instance.is_blending()
            && self
                .instance
                .active_clip_states()
                .iter()
                .all(|clip| clip.single_play_left.is_some_and(|left| left <= 0.0))
    }

    /// What the graph raised since the last call, for scripts: first every graph event in the
    /// order it was raised (a text key that raised one appears once, as that event), then the
    /// text keys that raised none (sounds and the like), in time order.
    pub fn take_stream(&mut self) -> Vec<String> {
        std::mem::take(&mut self.stream)
    }

    fn collect_output(&mut self) {
        let names = self.instance.names();
        self.stream.extend(
            self.output
                .graph_events
                .iter()
                .map(|&event| names.event_name(event).to_owned()),
        );
        self.stream.extend(
            self.output
                .annotations
                .iter()
                .filter(|annotation| annotation.event.is_none())
                .map(|annotation| annotation.text.clone()),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::behavior::tests::pod::{pod_graph, pod_sequences_lasting};
    use crate::anim::behavior::tests::{Graph, held_clip, marker, transition_with};
    use crate::anim::clip::Cycle;
    use crate::anim::object_graph::test_support::{pod_rig, rig_of};

    fn compiled(graph: &Graph, root: i32) -> Arc<CompiledBehavior> {
        Arc::new(
            crate::anim::behavior::compile(
                &graph.file(root),
                None,
                None,
                &crate::anim::behavior::tests::skeleton(),
                &mut crate::anim::behavior::tests::TestBehaviors::default(),
            )
            .unwrap(),
        )
    }

    fn running(compiled: Arc<CompiledBehavior>, clips: &mut RigClips) -> ObjectGraph {
        let events = Arc::new(ScriptEvents::new(compiled.names()).unwrap());
        ObjectGraph::new(compiled, events, clips, 1)
    }

    fn running_pod() -> ObjectGraph {
        let (graph, root) = pod_graph();
        let mut graph = running(
            compiled(&graph, root),
            &mut RigClips::new(&pod_rig(), "pod"),
        );
        graph.tick(0.0).unwrap();
        graph.take_stream();
        graph
    }

    fn root_x(graph: &ObjectGraph) -> f32 {
        graph.pose()[0].translation.x
    }

    /// Two single-play sequences that end within 0.1 s, with a one second blend from the first
    /// to the second on Go.
    fn blended_pair() -> ObjectGraph {
        let mut graph = Graph::new("Blend.hkx");
        let go = graph.event("Go");
        let first = graph.sequence("FirstClip", "First");
        let second = graph.sequence("SecondClip", "Second");
        let blend = graph.blend_effect(1.0, "linear");
        let from = graph.state(
            "from",
            0,
            first,
            vec![transition_with(go, 1, None, Some(blend), &[])],
        );
        let to = graph.state("to", 1, second, vec![]);
        let machine = graph.machine("M", &[from, to], 0, vec![]);
        let rig = rig_of(vec![
            held_clip("First", 0.1, 1.0, Cycle::Clamp, vec![]),
            held_clip("Second", 0.1, 5.0, Cycle::Clamp, vec![]),
        ]);
        let mut graph = running(compiled(&graph, machine), &mut RigClips::new(&rig, "pair"));
        graph.tick(0.0).unwrap();
        graph
    }

    #[test]
    fn a_graph_is_not_settled_while_a_blend_between_two_finished_clips_runs() {
        let mut graph = blended_pair();
        graph.tick(0.2).unwrap();
        assert!(graph.is_settled());

        graph.send_event("Go").unwrap();
        graph.tick(0.3).unwrap();
        assert!(!graph.is_settled(), "30 % into the blend");
        assert!(root_x(&graph) > 1.0 && root_x(&graph) < 5.0);

        graph.tick(1.0).unwrap();
        assert!(graph.is_settled());
        assert!((root_x(&graph) - 5.0).abs() < 1e-4);
    }

    fn pod_with_real_durations() -> ObjectGraph {
        let (graph, root) = pod_graph();
        let rig = rig_of(pod_sequences_lasting(5.3333, 4.8333));
        let mut graph = running(compiled(&graph, root), &mut RigClips::new(&rig, "pod"));
        graph.tick(0.0).unwrap();
        graph.take_stream();
        graph
    }

    fn completions(graph: &mut ObjectGraph) -> usize {
        graph
            .take_stream()
            .iter()
            .filter(|name| *name == "TransitionComplete")
            .count()
    }

    /// Plays seconds in steps equal ticks and counts the completions they raised.
    fn play(graph: &mut ObjectGraph, seconds: f32, steps: u32) -> usize {
        (0..steps)
            .map(|_| {
                graph.tick(seconds / steps as f32).unwrap();
                completions(graph)
            })
            .sum()
    }

    /// Time that has passed when a frame ends is never the clip's length to the last bit; a
    /// hundredth of a second more stands for that.
    const FRAME_SLACK: f32 = 0.01;

    #[test]
    fn a_single_tick_of_exactly_the_clip_length_completes_it_once() {
        let mut graph = pod_with_real_durations();
        graph.send_event("Stage2").unwrap();
        graph.take_stream();

        assert_eq!(play(&mut graph, 5.3333, 1), 1);
        assert_eq!(graph.state_path(), "stage2State");
    }

    #[test]
    fn the_pod_opens_closes_and_opens_again_with_one_completion_each_whatever_the_tick_size() {
        for steps in [1, 7, 320] {
            let mut graph = pod_with_real_durations();

            let opening = graph.send_event("Stage2").unwrap();
            assert!(matches!(
                opening,
                EventReply::Accepted { time_left: Some(left) } if (left - 5.3333).abs() < 1e-4
            ));
            assert!(matches!(
                graph.send_event("Stage2").unwrap(),
                EventReply::Ignored(IgnoredEvent::NotAcceptedInState { .. })
            ));
            graph.take_stream();
            assert_eq!(
                play(&mut graph, 5.3333 + FRAME_SLACK, steps),
                1,
                "{steps} steps"
            );
            assert_eq!(graph.state_path(), "stage2State");
            assert_eq!(play(&mut graph, 3.0, steps), 0);
            assert!(matches!(
                graph.send_event("Stage2").unwrap(),
                EventReply::Ignored(IgnoredEvent::NotAcceptedInState { .. })
            ));

            let closing = graph.send_event("Stage1").unwrap();
            assert!(matches!(
                closing,
                EventReply::Accepted { time_left: Some(left) } if (left - 4.8333).abs() < 1e-4
            ));
            assert_eq!(graph.state_path(), "stage1Transition");
            graph.take_stream();
            assert_eq!(
                play(&mut graph, 4.8333 + FRAME_SLACK, steps),
                1,
                "{steps} steps"
            );
            assert_eq!(graph.state_path(), "stage1State");

            assert!(matches!(
                graph.send_event("Stage2").unwrap(),
                EventReply::Accepted { .. }
            ));
        }
    }

    fn is_resting_in_a_transition(graph: &ObjectGraph) -> bool {
        graph.is_settled() && graph.state_path().ends_with("Transition")
    }

    #[test]
    fn the_pod_graph_never_rests_in_a_transition_at_any_of_six_tick_lengths() {
        for step in [0.001_f32, 0.01, 1.0 / 60.0, 0.5, 5.3333, 5.4] {
            let mut graph = pod_with_real_durations();
            graph.send_event("Stage2").unwrap();
            let mut elapsed = 0.0;
            while elapsed < 12.0 {
                graph.tick(step).unwrap();
                elapsed += step;
                assert!(
                    !is_resting_in_a_transition(&graph),
                    "step {step}: settled in {} at {elapsed} s",
                    graph.state_path()
                );
            }
            assert_eq!(graph.state_path(), "stage2State", "step {step}");
        }
    }

    #[test]
    fn the_state_move_names_both_paths_when_a_tick_or_event_changed_the_state_and_nothing_when_not()
    {
        let mut graph = running_pod();
        graph.tick(0.01).unwrap();
        assert_eq!(graph.state_move(), None);

        graph.send_event("Stage2").unwrap();
        assert_eq!(
            graph.state_move(),
            Some(("stage1State".to_owned(), "stage2Transition".to_owned()))
        );
        assert_eq!(graph.state_path_before(), "stage1State");

        graph.tick(0.5).unwrap();
        assert_eq!(graph.state_move(), None);
        graph.tick(2.0).unwrap();
        assert_eq!(
            graph.state_move(),
            Some(("stage2Transition".to_owned(), "stage2State".to_owned()))
        );
    }

    #[test]
    fn the_graph_starts_in_its_first_state_with_that_states_pose() {
        let graph = running_pod();

        assert_eq!(graph.state_path(), "stage1State");
        assert!((root_x(&graph) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn an_accepted_event_answers_with_the_time_the_new_clip_still_plays_and_poses_its_first_frame()
    {
        let mut graph = running_pod();

        let reply = graph.send_event("Stage2").unwrap();

        assert_eq!(
            reply,
            EventReply::Accepted {
                time_left: Some(2.0)
            }
        );
        assert_eq!(graph.state_path(), "stage2Transition");
        assert!((root_x(&graph) - 2.0).abs() < 1e-4);
    }

    #[test]
    fn an_event_the_graph_does_not_know_is_ignored_and_changes_nothing() {
        let mut graph = running_pod();

        let reply = graph.send_event("Dance").unwrap();

        assert_eq!(
            reply,
            EventReply::Ignored(IgnoredEvent::UnknownEvent {
                event: "Dance".to_owned()
            })
        );
        assert_eq!(graph.state_path(), "stage1State");
        assert_eq!(graph.take_stream(), Vec::<String>::new());
    }

    /// The extendable catwalk (`0A3A59:Fallout4.esm`, `IndCat1WayExtendable01`) runs the
    /// `StagesCycle` graph, whose event is `Stage2`; its `Default2StateActivator` property
    /// `openAnim` asks for `stage2`.
    #[test]
    fn a_script_names_an_event_whatever_its_case_as_the_catwalk_asks_for_stage2() {
        let mut graph = running_pod();

        let reply = graph.send_event("stage2").unwrap();

        assert!(matches!(reply, EventReply::Accepted { .. }), "{reply:?}");
        assert_eq!(graph.state_path(), "stage2Transition");
    }

    #[test]
    fn a_name_with_surrounding_blanks_is_unknown_and_the_graph_names_its_near_match() {
        let mut graph = running_pod();

        let reply = graph.send_event(" stage2 ").unwrap();

        assert!(
            matches!(
                reply,
                EventReply::Ignored(IgnoredEvent::UnknownEvent { .. })
            ),
            "{reply:?}"
        );
        assert_eq!(graph.near_event(" stage2 "), Some("Stage2"));
        assert_eq!(graph.near_event("Stage2"), None, "a known name");
        assert_eq!(graph.near_event(" Dance "), None, "no event after cutting");
        assert_eq!(graph.state_path(), "stage1State");
    }

    #[test]
    fn two_events_differing_only_in_case_are_refused_naming_both() {
        let mut graph = Graph::new("Twins.hkx");
        let upper = graph.event("Reset");
        graph.event("reset");
        let clip = graph.sequence("IdleClip", "Idle");
        let state = graph.state(
            "idle",
            0,
            clip,
            vec![transition_with(upper, 0, None, None, &[])],
        );
        let machine = graph.machine("M", &[state], 0, vec![]);

        let refused = ScriptEvents::new(compiled(&graph, machine).names()).unwrap_err();

        assert_eq!(
            refused,
            EventsDifferOnlyInCase {
                first: "Reset".to_owned(),
                second: "reset".to_owned(),
            }
        );
    }

    #[test]
    fn an_event_the_current_state_has_no_transition_for_is_ignored_with_the_state_named() {
        let mut graph = running_pod();

        let reply = graph.send_event("Stage1").unwrap();

        assert_eq!(
            reply,
            EventReply::Ignored(IgnoredEvent::NotAcceptedInState {
                state: "stage1State".to_owned(),
                event: "Stage1".to_owned(),
            })
        );
        assert_eq!(graph.state_path(), "stage1State");
    }

    #[test]
    fn the_stream_lists_events_in_raise_order_and_text_keys_without_an_event_in_time_order() {
        let mut graph = running_pod();

        graph.send_event("Stage2").unwrap();
        assert_eq!(graph.take_stream(), ["SoundPlay.FixtureOpen"]);

        graph.tick(2.0).unwrap();
        assert_eq!(graph.take_stream(), ["TransitionComplete", "Entered"]);
        assert!(graph.take_stream().is_empty(), "taken once");
    }

    #[test]
    fn a_text_key_that_raised_an_event_in_another_case_reaches_the_stream_once_as_the_graph_spells_it()
     {
        let (graph, root) = pod_graph();
        let mut sequences = pod_sequences_lasting(2.0, 2.0);
        sequences[1] = held_clip(
            "Stage2Transition",
            2.0,
            2.0,
            Cycle::Clamp,
            vec![marker(2.0, "transitioncomplete")],
        );
        let rig = rig_of(sequences);
        let mut graph = running(compiled(&graph, root), &mut RigClips::new(&rig, "pod"));
        graph.tick(0.0).unwrap();
        graph.send_event("Stage2").unwrap();
        graph.take_stream();

        graph.tick(2.5).unwrap();

        assert_eq!(graph.state_path(), "stage2State");
        assert_eq!(graph.take_stream(), ["TransitionComplete", "Entered"]);
    }

    #[test]
    fn the_raisable_names_are_the_graphs_events_and_the_text_keys_of_its_clips() {
        let graph = running_pod();

        let mut names: Vec<&str> = graph.raisable_names().collect();
        names.sort_unstable();

        assert_eq!(
            names,
            [
                "Entered",
                "SoundPlay.FixtureOpen",
                "Stage1",
                "Stage2",
                "TransitionComplete",
                "TransitionComplete"
            ],
            "an event of the graph and a text key of its clips"
        );
    }

    #[test]
    fn every_name_the_stream_carries_is_raisable() {
        let mut graph = running_pod();
        let mut streamed = Vec::new();
        for event in ["Stage2", "Stage1", "Stage2"] {
            graph.send_event(event).unwrap();
            streamed.extend(graph.take_stream());
            graph.tick(2.5).unwrap();
            streamed.extend(graph.take_stream());
        }

        assert!(streamed.len() >= 6, "{streamed:?}");
        for name in &streamed {
            assert!(
                graph.raisable_names().any(|raisable| raisable == name),
                "{name}"
            );
        }
    }

    #[test]
    fn the_graph_is_settled_only_while_every_clip_holds_its_end() {
        let mut graph = running_pod();
        assert!(!graph.is_settled(), "Stage1 still has 0.1 s to play");

        graph.tick(0.2).unwrap();
        assert!(graph.is_settled());

        graph.send_event("Stage2").unwrap();
        assert!(!graph.is_settled());

        graph.tick(2.0).unwrap();
        assert_eq!(graph.state_path(), "stage2State");
        assert!(!graph.is_settled(), "a looping clip never settles");
    }

    mod unanimated_channels {
        use glam::{Quat, Vec3};
        use serde_json::json;

        use super::*;
        use crate::anim::behavior::tests::{REST_X, tick, tick_event, transition};
        use crate::anim::clip::{Clip, Interpolation, Keys, NodeTrack};
        use crate::anim::rig::AnimationRig;

        const CLIP_SECONDS: f32 = 0.1;
        const SLID_X: f32 = 3.0;
        const ARM_X: f32 = 2.0;
        const TOLERANCE: f32 = 1e-4;
        const RAMP_SECONDS: f32 = 1.0;

        fn turned(angle: f32) -> Quat {
            Quat::from_rotation_z(angle)
        }

        fn constant<T: Clone>(value: T) -> Keys<T> {
            Keys::new(
                vec![0.0, CLIP_SECONDS],
                vec![value.clone(), value],
                Interpolation::Linear,
            )
            .unwrap()
        }

        fn track(joint: &str, x: Option<f32>, angle: Option<f32>) -> NodeTrack {
            NodeTrack {
                node_name: joint.to_owned(),
                translation: x.map(|x| constant(Vec3::new(x, 0.0, 0.0))),
                rotation: angle.map(|angle| constant(turned(angle))),
                scale: None,
            }
        }

        fn clip(name: &str, tracks: Vec<NodeTrack>) -> Clip {
            Clip::new(name.to_owned(), CLIP_SECONDS, Cycle::Clamp, tracks, vec![]).unwrap()
        }

        /// `Turn` keys only the rotation of `Root`; `Slide` keys the translation and rotation of
        /// `Root` and the translation of `Arm`; `Ramp` moves `Root`'s x by one per second.
        fn turn_and_slide() -> Arc<AnimationRig> {
            let ramp = NodeTrack {
                node_name: "Root".to_owned(),
                translation: Some(
                    Keys::new(
                        vec![0.0, RAMP_SECONDS],
                        vec![Vec3::ZERO, Vec3::new(RAMP_SECONDS, 0.0, 0.0)],
                        Interpolation::Linear,
                    )
                    .unwrap(),
                ),
                rotation: None,
                scale: None,
            };
            rig_of(vec![
                clip("Turn", vec![track("Root", None, Some(0.5))]),
                clip(
                    "Slide",
                    vec![
                        track("Root", Some(SLID_X), Some(1.0)),
                        track("Arm", Some(ARM_X), None),
                    ],
                ),
                Clip::new(
                    "Ramp".to_owned(),
                    RAMP_SECONDS,
                    Cycle::Clamp,
                    vec![ramp],
                    vec![],
                )
                .unwrap(),
            ])
        }

        /// Starts in `turn`; `Go` slides, `Back` turns again (blending over `back_blend` seconds
        /// when given), `Lose` goes to a state whose sequence the model lacks, `Blend` to one that
        /// turns through a blender and `Switch` to one that turns `Root` through a bone switch.
        /// From `turn`, `Ramp` goes to a state that plays `Ramp`, and `Back` returns.
        fn turn_and_slide_graph(back_blend: Option<f32>) -> Arc<CompiledBehavior> {
            let mut graph = Graph::new("TurnAndSlide.hkx");
            let go = graph.event("Go");
            let back = graph.event("Back");
            let lose = graph.event("Lose");
            let blend = graph.event("Blend");
            let switch_event = graph.event("Switch");
            let ramp_event = graph.event("Ramp");
            let ramp_clip = graph.sequence("RampClip", "Ramp");
            let ramping = graph.state("ramping", 5, ramp_clip, vec![transition(back, 0)]);
            let turn_clip = graph.sequence("TurnClip", "Turn");
            let slide_clip = graph.sequence("SlideClip", "Slide");
            let missing_clip = graph.sequence("MissingClip", "Missing");
            let blended_turn_clip = graph.sequence("BlendedTurnClip", "Turn");
            let blended_turn = graph.blender_child(blended_turn_clip, 1.0, None);
            let blender = graph.blender("TurnBlender", &[blended_turn], &[]);
            let back_effect = back_blend.map(|seconds| graph.blend_effect(seconds, "linear"));
            let turn = graph.state(
                "turn",
                0,
                turn_clip,
                vec![transition(go, 1), transition(ramp_event, 5)],
            );
            let slide = graph.state(
                "slide",
                1,
                slide_clip,
                vec![
                    transition_with(back, 0, None, back_effect, &[]),
                    transition(lose, 2),
                    transition(blend, 3),
                    transition(switch_event, 4),
                ],
            );
            let gone = graph.state("gone", 2, missing_clip, vec![]);
            let blended = graph.state("blended", 3, blender, vec![]);
            let switched_turn_clip = graph.sequence("SwitchedTurnClip", "Turn");
            let root_only = graph.node(
                "hkbBoneWeightArray",
                None,
                json!({ "boneWeights": { "Root": 1.0 } }),
            );
            let switched_turn = graph.node(
                "BSBoneSwitchGeneratorBoneData",
                None,
                json!({ "generator": switched_turn_clip, "boneWeights": root_only }),
            );
            let switch = graph.node(
                "BSBoneSwitchGenerator",
                Some("TurnSwitch"),
                json!({ "defaultGenerator": null, "children": [switched_turn] }),
            );
            let switched = graph.state("switched", 4, switch, vec![]);
            let machine = graph.machine(
                "M",
                &[turn, slide, gone, blended, switched, ramping],
                0,
                vec![],
            );
            compiled(&graph, machine)
        }

        /// The graph after `Slide` played to its end and stood still.
        fn slid(graph: &mut ObjectGraph) {
            graph.tick(0.0).unwrap();
            graph.send_event("Go").unwrap();
            graph.tick(2.0 * CLIP_SECONDS).unwrap();
            assert_eq!(graph.state_path(), "slide");
        }

        fn slid_graph(back_blend: Option<f32>) -> ObjectGraph {
            let mut graph = running(
                turn_and_slide_graph(back_blend),
                &mut RigClips::new(&turn_and_slide(), "turner"),
            );
            slid(&mut graph);
            graph
        }

        fn assert_x(actual: f32, expected: f32, what: &str) {
            assert!(
                (actual - expected).abs() < TOLERANCE,
                "{what}: x = {actual}, expected {expected}"
            );
        }

        fn assert_turned(actual: Quat, angle: f32, what: &str) {
            let off = actual.angle_between(turned(angle));
            assert!(off < TOLERANCE, "{what}: {off} rad off {angle}");
        }

        #[test]
        fn a_channel_the_next_clip_does_not_key_holds_its_last_value() {
            let mut graph = slid_graph(None);

            graph.send_event("Back").unwrap();
            graph.tick(0.05).unwrap();

            assert_eq!(graph.state_path(), "turn");
            let [root, arm] = graph.pose() else {
                panic!("two joints")
            };
            assert_x(
                root.translation.x,
                SLID_X,
                "Root's translation Turn does not key",
            );
            assert_turned(root.rotation, 0.5, "Root's rotation Turn keys");
            assert_x(
                arm.translation.x,
                ARM_X,
                "Arm, which Turn does not key at all",
            );
        }

        #[test]
        fn a_moving_channel_holds_the_value_of_the_last_frame_not_an_earlier_one() {
            let mut graph = running(
                turn_and_slide_graph(None),
                &mut RigClips::new(&turn_and_slide(), "turner"),
            );
            graph.tick(0.0).unwrap();
            graph.send_event("Ramp").unwrap();
            for _ in 0..3 {
                graph.tick(0.1).unwrap();
            }
            let shown = graph.pose()[0].translation.x;

            graph.send_event("Back").unwrap();
            let first = graph.pose()[0].translation.x;
            graph.tick(0.05).unwrap();

            assert_eq!(graph.state_path(), "turn");
            assert_x(first, shown, "the first pose of turn");
            assert_x(graph.pose()[0].translation.x, shown, "a frame into turn");
        }

        #[test]
        fn the_pose_an_event_shows_without_time_passing_is_held_too() {
            let mut graph = running(
                turn_and_slide_graph(None),
                &mut RigClips::new(&turn_and_slide(), "turner"),
            );
            graph.tick(0.0).unwrap();
            graph.send_event("Go").unwrap();
            assert_x(
                graph.pose()[0].translation.x,
                SLID_X,
                "the first pose of slide",
            );

            graph.send_event("Back").unwrap();
            graph.tick(0.05).unwrap();

            assert_eq!(graph.state_path(), "turn");
            assert_x(
                graph.pose()[0].translation.x,
                SLID_X,
                "Root's translation Turn does not key",
            );
            assert_x(
                graph.pose()[1].translation.x,
                ARM_X,
                "Arm, which Turn does not key at all",
            );
        }

        #[test]
        fn an_unbound_sequence_holds_the_whole_pose() {
            let mut graph = slid_graph(None);

            graph.send_event("Lose").unwrap();
            graph.tick(0.05).unwrap();

            assert_eq!(graph.state_path(), "gone");
            let [root, arm] = graph.pose() else {
                panic!("two joints")
            };
            assert_x(root.translation.x, SLID_X, "Root's translation");
            assert_turned(root.rotation, 1.0, "Root's rotation");
            assert_x(arm.translation.x, ARM_X, "Arm's translation");
        }

        #[test]
        fn a_clip_under_a_blender_holds_what_it_does_not_key_too() {
            assert_a_turn_through("Blend", "blended");
        }

        #[test]
        fn a_clip_under_a_bone_switch_holds_what_it_does_not_key_too() {
            assert_a_turn_through("Switch", "switched");
        }

        /// After `event` the graph turns in `state` and holds every other channel.
        fn assert_a_turn_through(event: &str, state: &str) {
            let mut graph = slid_graph(None);

            graph.send_event(event).unwrap();
            graph.tick(0.05).unwrap();

            assert_eq!(graph.state_path(), state);
            let [root, arm] = graph.pose() else {
                panic!("two joints")
            };
            assert_x(
                root.translation.x,
                SLID_X,
                "Root's translation Turn does not key",
            );
            assert_turned(root.rotation, 0.5, "Root's rotation Turn keys");
            assert_x(
                arm.translation.x,
                ARM_X,
                "Arm, which Turn does not key at all",
            );
        }

        #[test]
        fn a_player_instance_still_returns_unkeyed_channels_to_rest() {
            let mut instance = BehaviorInstance::new(
                turn_and_slide_graph(None),
                1,
                &mut RigClips::new(&turn_and_slide(), "player"),
            );
            tick(&mut instance, 0.0);
            tick_event(&mut instance, 0.0, "Go");
            tick(&mut instance, 2.0 * CLIP_SECONDS);

            tick_event(&mut instance, 0.0, "Back");
            let output = tick(&mut instance, 0.05);

            let [root, arm] = output.local_pose.as_slice() else {
                panic!("two joints")
            };
            assert_x(
                root.translation.x,
                REST_X,
                "Root's translation Turn does not key",
            );
            assert_turned(root.rotation, 0.5, "Root's rotation Turn keys");
            assert_x(
                arm.translation.x,
                REST_X,
                "Arm, which Turn does not key at all",
            );
        }

        #[test]
        fn a_cross_fade_fades_an_outgoing_only_channel_toward_the_shown_pose() {
            let mut graph = slid_graph(Some(0.5));

            graph.send_event("Back").unwrap();
            for when in ["halfway", "at the blend's end"] {
                graph.tick(0.25).unwrap();
                let [root, arm] = graph.pose() else {
                    panic!("two joints")
                };
                assert_x(root.translation.x, SLID_X, when);
                assert_x(arm.translation.x, ARM_X, when);
            }
            assert_turned(
                graph.pose()[0].rotation,
                0.5,
                "the incoming Turn at full weight",
            );
        }

        #[test]
        fn the_cross_fade_turns_halfway_while_it_holds_the_rest() {
            let mut graph = slid_graph(Some(0.5));

            graph.send_event("Back").unwrap();
            graph.tick(0.25).unwrap();

            assert_turned(
                graph.pose()[0].rotation,
                0.75,
                "halfway from Slide's to Turn's",
            );
        }

        #[test]
        fn a_re_added_object_starts_from_rest() {
            let rig = turn_and_slide();
            let compiled = turn_and_slide_graph(None);
            let mut clips = RigClips::new(&rig, "turner");
            let mut placed_first = running(Arc::clone(&compiled), &mut clips);
            slid(&mut placed_first);
            drop(placed_first);

            let mut placed_again = running(compiled, &mut clips);
            placed_again.tick(0.0).unwrap();

            assert_eq!(placed_again.state_path(), "turn");
            let [root, arm] = placed_again.pose() else {
                panic!("two joints")
            };
            assert_x(
                root.translation.x,
                REST_X,
                "Root's translation Turn does not key",
            );
            assert_turned(root.rotation, 0.5, "Root's rotation Turn keys");
            assert_x(
                arm.translation.x,
                REST_X,
                "Arm, which Turn does not key at all",
            );
        }
    }
}
