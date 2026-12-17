//! One placed object's running behavior graph: events in, pose and event stream out.

use std::collections::HashMap;
use std::sync::Arc;

use crate::anim::behavior::{
    AnimOutput, BehaviorInstance, BoundClip, ClipSource, CompiledBehavior, VariableError,
};
use crate::anim::rig::AnimationRig;
use crate::anim::skeleton::Trs;

/// The clips of an object's model, found by sequence name the way the rig finds a clip by name:
/// without regard to ASCII case.
pub struct RigClips {
    by_name: HashMap<String, BoundClip>,
}

impl RigClips {
    pub fn new(rig: &AnimationRig) -> Self {
        let mut by_name = HashMap::new();
        for (index, clip) in rig.asset.clips.iter().enumerate() {
            by_name
                .entry(clip.name().to_ascii_lowercase())
                .or_insert_with(|| BoundClip {
                    clip: Arc::new(clip.clone()),
                    binding: Arc::new(rig.binding(index).clone()),
                    additive: None,
                });
        }
        Self { by_name }
    }
}

impl ClipSource for RigClips {
    fn clip(&mut self, raw_animation_name: &str) -> Option<BoundClip> {
        self.by_name
            .get(&raw_animation_name.to_ascii_lowercase())
            .cloned()
    }
}

/// Why a running graph did not take an event.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum IgnoredEvent {
    #[error("the graph has no event '{event}'")]
    UnknownEvent { event: String },
    #[error("the graph's state '{state}' has no transition on '{event}'")]
    NotAcceptedInState { state: String, event: String },
    #[error("the graph failed: {reason}")]
    GraphFailed { reason: String },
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
    output: AnimOutput,
    /// Event names and text keys since the last [`Self::take_stream`], in the order of
    /// [`Self::collect_output`].
    stream: Vec<String>,
}

impl ObjectGraph {
    /// A graph at its start state, its sequences taken from `rig`'s clips. `seed` fixes the
    /// graph's random choices.
    pub fn new(compiled: Arc<CompiledBehavior>, rig: &AnimationRig, seed: u64) -> Self {
        let instance = BehaviorInstance::new(compiled, seed, &mut RigClips::new(rig));
        Self {
            instance,
            output: AnimOutput::default(),
            stream: Vec::new(),
        }
    }

    pub fn instance(&self) -> &BehaviorInstance {
        &self.instance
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

    /// The names of the active states from the root down, joined with `/`.
    pub fn state_path(&self) -> String {
        self.output.active_state_path.join("/")
    }

    /// Advances the graph by `dt` seconds.
    pub fn tick(&mut self, dt: f32) -> Result<(), VariableError> {
        self.instance.tick_into(dt, &[], &[], &mut self.output)?;
        self.collect_output();
        Ok(())
    }

    /// Delivers the graph event `name` (compared exactly) if the graph is in a state that takes
    /// it, and ticks by zero seconds so the new state's first pose, its time left and the events
    /// it raised at once are in place when this returns. The answer is decided before the tick: a
    /// transition that has a condition can still refuse afterwards, which the graphs of the
    /// allow-list do not have.
    pub fn send_event(&mut self, name: &str) -> Result<EventReply, VariableError> {
        let Some(event) = self.instance.names().event_id(name) else {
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
        self.instance
            .tick_into(0.0, &[], &[event], &mut self.output)?;
        self.collect_output();
        Ok(EventReply::Accepted {
            time_left: self.instance.single_play_left(),
        })
    }

    /// Whether the graph shows a still pose that only an event can change: every running clip
    /// is a single-play clip that reached its end.
    pub fn is_settled(&self) -> bool {
        self.instance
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
    use crate::anim::behavior::tests::pod::pod_graph;
    use crate::anim::object_graph::test_support::pod_rig;

    fn running_pod() -> ObjectGraph {
        let (graph, root) = pod_graph();
        let compiled = Arc::new(
            crate::anim::behavior::compile(
                &graph.file(root),
                None,
                None,
                &crate::anim::behavior::tests::skeleton(),
                &mut crate::anim::behavior::tests::TestBehaviors::default(),
            )
            .unwrap(),
        );
        let mut graph = ObjectGraph::new(compiled, &pod_rig(), 1);
        graph.tick(0.0).unwrap();
        graph.take_stream();
        graph
    }

    fn root_x(graph: &ObjectGraph) -> f32 {
        graph.pose()[0].translation.x
    }

    #[test]
    fn sequences_are_found_by_name_without_regard_to_case() {
        let mut clips = RigClips::new(&pod_rig());

        assert_eq!(
            clips.clip("sTaGe2tRaNsItIoN").unwrap().clip.name(),
            "Stage2Transition"
        );
        assert!(clips.clip("Stage3").is_none());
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

    #[test]
    fn an_event_matches_by_exact_name_so_another_case_is_unknown() {
        let mut graph = running_pod();

        assert!(matches!(
            graph.send_event("stage2").unwrap(),
            EventReply::Ignored(IgnoredEvent::UnknownEvent { .. })
        ));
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
        assert_eq!(graph.take_stream(), ["SoundPlay.Open"]);

        graph.tick(2.0).unwrap();
        assert_eq!(graph.take_stream(), ["TransitionComplete", "Entered"]);
        assert!(graph.take_stream().is_empty(), "taken once");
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
}
