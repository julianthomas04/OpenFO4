//! Runtime state of animated placed objects (doors, containers, activators,
//! furniture): which clip plays, the sampled pose, and the open/closed state.
//! Only objects with a running clip are ticked; a finished object keeps its
//! final pose without costing anything per frame.

use std::collections::HashMap;
use std::sync::Arc;

use glam::{Mat4, Vec3};
use tracing::{debug, error, info, warn};

use super::row_pose::{PoseSource, RowPose};
use super::skeleton_overlay::PosedSkeleton;
use crate::anim::behavior::VariableError;
use crate::anim::object_graph::{
    EventReply, GraphUnavailable, IgnoredEvent, ObjectGraph, ObjectGraphs,
};
use crate::anim::{
    ActiveSet, AnimPlayer, AnimationRig, ClipCursors, Cycle, FiredMarker, PoseError, SampleError,
    Trs, local_to_model, sample,
};
use crate::papyrus::{animation_event_name, same_animation_event};
use crate::sim::{EntityId, KinematicPose, SimCommand};

/// Where in its loop a looping static starts, as a fraction of the clip: derived from the ref,
/// so neighbouring copies of one model do not run in lockstep and every load looks the same.
fn loop_phase(form_key: &str) -> f32 {
    let hash = xxhash_rust::xxh3::xxh3_64(form_key.as_bytes());
    (hash >> 40) as f32 / (1u64 << 24) as f32
}

/// Activators reuse the door states: Closed is off, Open is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoorState {
    Closed,
    Opening,
    Open,
    Closing,
}

/// What an animated object is, as far as the door prompt cares.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ActivatorKind {
    /// A door; `name` is its base record name, `None` when the base has none.
    Door { name: Option<Arc<str>> },
    #[default]
    Other,
}

/// One animated REFR a freshly integrated cell hands to the runtime.
pub struct AnimatedRefr {
    pub entity: EntityId,
    pub model_path: String,
    pub form_key: String,
    pub world: Mat4,
    pub rig: Arc<AnimationRig>,
    /// Doors, containers, activators and furniture respond to activation;
    /// anything else only runs its looping sequence on its own.
    pub activatable: bool,
    pub kind: ActivatorKind,
    /// The allow-listed behavior graph project the object's model engages, in the index's form.
    pub graph_project: Option<String>,
}

impl AnimatedRefr {
    /// Whether the runtime has anything to do with this object: it responds to activation, runs
    /// a looping sequence on its own, or runs a behavior graph.
    pub fn is_runtime_object(&self) -> bool {
        self.activatable || self.rig.roles().auto_loop.is_some() || self.graph_project.is_some()
    }
}

pub enum AnimatedObjectEvent {
    Added(AnimatedRefr),
    Removed(EntityId),
    /// Every cell was torn down at once (worldspace or interior switch).
    Cleared,
}

#[derive(Debug, thiserror::Error)]
pub enum ActivationError {
    #[error("{0:?} is not a resident animated object")]
    NotResident(EntityId),
    #[error("{0}: the model has no clips to play")]
    NoClips(String),
    #[error("{reference}: the model has no clip named {wanted:?}, only {available:?}")]
    NoClipNamed {
        reference: String,
        wanted: String,
        available: Vec<String>,
    },
    #[error("{0}: could not reset the pose before playing: {1}")]
    Pose(String, #[source] TickError),
    #[error(
        "{reference}: its behavior graph {graph} owns its animation; neither an activation nor a clip played by name moves it"
    )]
    OwnedByGraph { reference: String, graph: String },
    #[error(
        "{reference}: its behavior graph {graph} is unavailable ({reason}); neither an activation nor a clip played by name moves it"
    )]
    GraphUnavailable {
        reference: String,
        graph: String,
        reason: String,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum TickError {
    #[error(transparent)]
    Sample(#[from] SampleError),
    #[error(transparent)]
    Pose(#[from] PoseError),
    #[error("its behavior graph failed: {0}")]
    Graph(#[from] VariableError),
    #[error("its behavior graph posed {got} joints, the model has {expected}")]
    GraphPoseLength { expected: usize, got: usize },
}

/// What an object's behavior graph made of an event sent to it.
#[derive(Debug, Clone, PartialEq)]
pub enum GraphReply {
    /// The object runs no behavior graph (or is not resident); the caller plays clips by name.
    NoGraph,
    /// The graph did not take the event, and did nothing.
    Ignored(IgnoredEvent),
    /// The graph took the event and moved on; `time_left` is how long the longest single-play
    /// clip now running still plays, `None` when none runs.
    Accepted { time_left: Option<f32> },
    /// The graph or the pose it produced is unusable: the event may or may not have been taken,
    /// and nothing it raised reaches the scripts. The reason names the graph; the caller reports
    /// it and must not wait on the object.
    Failed(String),
}

/// An activated object that finished opening or closing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settled {
    pub key: String,
    /// `Open` or `Closed`.
    pub state: DoorState,
    /// The reference whose activation started the motion, or last reversed it; `None` when the
    /// activation names none.
    pub cause: Option<String>,
}

/// A named marker an object's playing clip passed, or a graph event or text key its behavior
/// graph produced, for the scripts that listen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkerReached {
    pub key: String,
    /// The marker's text exactly as the converted model or the graph gives it.
    pub name: String,
}

/// An object whose animation can no longer raise what scripts wait for on it: its graph stopped
/// or failed, or it was placed anew over its running state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnimationLost {
    pub key: String,
    pub reason: String,
    pub kind: LostKind,
}

/// What an [`AnimationLost`] lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LostKind {
    /// The running state of the object's behavior graph.
    Graph,
    /// The clip the object played.
    Clip,
}

/// What moves an object.
enum Animator {
    /// Its clips: by activation, by name, or its looping sequence.
    Clips,
    /// The behavior graph `project` of an object on the allow-list.
    Graph {
        project: String,
        graph: Box<ObjectGraph>,
    },
    /// The allow-listed graph `project`, which cannot run for the `reason`: nothing moves the
    /// object.
    GraphUnavailable { project: String, reason: String },
}

pub struct AnimatedObjectState {
    refr: String,
    model: Arc<AnimationRig>,
    world: Mat4,
    /// Uniform REFR scale; kinematic bodies carry no scale.
    scale: f32,
    player: Option<AnimPlayer>,
    cursors: Option<ClipCursors>,
    local_pose: Vec<Trs>,
    model_pose: Vec<Mat4>,
    door_state: DoorState,
    /// What the playing clip ends in unless reversed again.
    target: DoorState,
    /// Responds to activation; false for statics that merely loop.
    activatable: bool,
    kind: ActivatorKind,
    /// Whether the playing clip is an open or close motion an activation started (not a clip a
    /// script played), so that its end is reported as `Settled`.
    activated: bool,
    /// The activator of that motion.
    cause: Option<String>,
    /// The markers of the playing clip a script was told about since it started: scripts hear a
    /// marker once per played animation, also when the motion is reversed and passes it again.
    /// A looping clip passes its markers every cycle and tells about each pass.
    reported: Vec<usize>,
    animator: Animator,
}

impl AnimatedObjectState {
    fn new(refr: AnimatedRefr) -> Self {
        let (scale, _, _) = refr.world.to_scale_rotation_translation();
        let activatable = refr.activatable;
        Self {
            kind: refr.kind,
            refr: refr.form_key,
            world: refr.world,
            scale: scale.x,
            local_pose: refr.rig.rest_local().to_vec(),
            model_pose: refr.rig.rest_model().to_vec(),
            model: refr.rig,
            player: None,
            cursors: None,
            door_state: DoorState::Closed,
            target: DoorState::Closed,
            activatable,
            activated: false,
            cause: None,
            reported: Vec::new(),
            animator: Animator::Clips,
        }
    }

    /// Hands the object's animation to the graph of `project`, or, when it is unavailable or
    /// cannot pose the model, to nothing: the object then refuses its clips too. One tick by zero
    /// seconds puts the start state's first pose on the model; what that tick raised is dropped,
    /// as the object was not asked to do anything. True once the graph runs.
    fn engage(&mut self, project: &str, graph: Result<ObjectGraph, GraphUnavailable>) -> bool {
        let started = graph
            .map_err(|unavailable| unavailable.to_string())
            .and_then(|mut graph| {
                graph
                    .tick(0.0)
                    .map_err(TickError::from)
                    .and_then(|()| self.copy_graph_pose(&graph))
                    .map(|()| graph)
                    .map_err(|error| format!("it cannot start: {error}"))
            });
        match started {
            Ok(mut graph) => {
                let dropped = graph.take_stream();
                debug!(
                    "anim: {} runs graph {} in {}; {} start events not forwarded",
                    self.refr,
                    graph.graph_name(),
                    graph.state_path(),
                    dropped.len()
                );
                self.animator = Animator::Graph {
                    project: project.to_owned(),
                    graph: Box::new(graph),
                };
                true
            }
            Err(reason) => {
                error!(
                    "anim: {} runs no graph, its graph {project} is unavailable: {reason}; nothing moves it",
                    self.refr
                );
                self.animator = Animator::GraphUnavailable {
                    project: project.to_owned(),
                    reason,
                };
                false
            }
        }
    }

    /// The running graph and its project, taken out so that the state can be changed beside it;
    /// hand them back with [`Self::restore_graph`].
    fn take_graph(&mut self) -> Option<(String, Box<ObjectGraph>)> {
        match std::mem::replace(&mut self.animator, Animator::Clips) {
            Animator::Graph { project, graph } => Some((project, graph)),
            other => {
                self.animator = other;
                None
            }
        }
    }

    fn restore_graph(&mut self, (project, graph): (String, Box<ObjectGraph>)) {
        self.animator = Animator::Graph { project, graph };
    }

    /// The object comes again over its running state, which starts over.
    fn placed_anew(&self) -> AnimationLost {
        let (reason, kind) = match &self.animator {
            Animator::Graph { project, .. } => (
                format!("it was placed anew, and its behavior graph {project} starts over"),
                LostKind::Graph,
            ),
            Animator::Clips | Animator::GraphUnavailable { .. } => (
                "it was placed anew and starts over".to_owned(),
                LostKind::Clip,
            ),
        };
        AnimationLost {
            key: self.refr.clone(),
            reason,
            kind,
        }
    }

    /// The running graph cannot go on for the `reason`: the object becomes one whose graph is
    /// unavailable, and the scripts waiting on it are owed an end. `None` when it runs no graph.
    fn give_up_graph(&mut self, reason: &str) -> Option<AnimationLost> {
        let Animator::Graph { project, .. } = &self.animator else {
            return None;
        };
        let project = project.clone();
        let lost = AnimationLost {
            key: self.refr.clone(),
            reason: format!("its behavior graph {project} {reason}"),
            kind: LostKind::Graph,
        };
        self.animator = Animator::GraphUnavailable {
            project,
            reason: reason.to_owned(),
        };
        Some(lost)
    }

    /// Refuses a clip on an object whose graph owns its animation, or whose graph cannot run.
    fn refuse_unless_clips(&self) -> Result<(), ActivationError> {
        match &self.animator {
            Animator::Clips => Ok(()),
            Animator::Graph { project, .. } => Err(ActivationError::OwnedByGraph {
                reference: self.refr.clone(),
                graph: project.clone(),
            }),
            Animator::GraphUnavailable { project, reason } => {
                Err(ActivationError::GraphUnavailable {
                    reference: self.refr.clone(),
                    graph: project.clone(),
                    reason: reason.clone(),
                })
            }
        }
    }

    /// Copies the graph's pose over the local pose and refreshes the model pose.
    fn copy_graph_pose(&mut self, graph: &ObjectGraph) -> Result<(), TickError> {
        let pose = graph.pose();
        if pose.len() != self.local_pose.len() {
            return Err(TickError::GraphPoseLength {
                expected: self.local_pose.len(),
                got: pose.len(),
            });
        }
        self.local_pose.copy_from_slice(pose);
        local_to_model(
            &self.model.asset.skeleton,
            &self.local_pose,
            &mut self.model_pose,
        )?;
        Ok(())
    }

    /// Advances the graph; true once it shows a still pose only an event can change.
    fn advance_graph(
        &mut self,
        dt: f32,
        markers: &mut Vec<MarkerReached>,
    ) -> Result<bool, TickError> {
        let Some((project, mut graph)) = self.take_graph() else {
            return Ok(true);
        };
        let result = graph
            .tick(dt)
            .map_err(TickError::from)
            .and_then(|()| self.copy_graph_pose(&graph));
        if let Some((from, to)) = graph.state_move() {
            debug!("anim: graph {} state {from} -> {to}", self.refr);
        }
        self.forward(&mut graph, markers, result.is_ok(), "tick");
        let settled = graph.is_settled();
        self.restore_graph((project, graph));
        result.map(|()| settled)
    }

    /// Hands the scripts what the graph raised in a `step` that `succeeded`. What a failed step
    /// raised goes nowhere: the graph is given up, and the waits on it end through that.
    fn forward(
        &self,
        graph: &mut ObjectGraph,
        markers: &mut Vec<MarkerReached>,
        succeeded: bool,
        step: &str,
    ) {
        if !succeeded {
            let dropped = graph.take_stream();
            debug!(
                "anim: {} drops what its failed {step} raised: {dropped:?}",
                self.refr
            );
            return;
        }
        markers.extend(graph.take_stream().into_iter().map(|name| {
            debug!("anim: graph {} raised '{name}'", self.refr);
            MarkerReached {
                key: self.refr.clone(),
                name,
            }
        }));
    }

    /// Sends `name` to the object's graph and, when it took it, poses the model in the new
    /// state's first pose. What a request that fails raised never reaches the scripts. `None`
    /// when the object runs no graph.
    fn send_graph_event(
        &mut self,
        name: &str,
        markers: &mut Vec<MarkerReached>,
    ) -> Option<Result<EventReply, TickError>> {
        let (project, mut graph) = self.take_graph()?;
        let reply = graph.send_event(name).map_err(TickError::from);
        let posed = match reply {
            Ok(EventReply::Accepted { time_left }) => {
                debug!(
                    "anim: {} took the event '{name}' in graph {}: state {} -> {}, time_left {time_left:?}",
                    self.refr,
                    graph.graph_name(),
                    graph.state_path_before(),
                    graph.state_path()
                );
                self.copy_graph_pose(&graph)
            }
            Ok(EventReply::Ignored(ref reason)) => {
                let near = match reason {
                    IgnoredEvent::UnknownEvent { .. } => graph.near_event(name),
                    IgnoredEvent::NotAcceptedInState { .. } => None,
                }
                .map_or_default(|event| format!(" (the graph has '{event}', without the blanks)"));
                warn!(
                    "anim: {} in graph {}, state {}, ignored the event '{name}': {reason}{near}",
                    self.refr,
                    graph.graph_name(),
                    graph.state_path()
                );
                Ok(())
            }
            Err(_) => Ok(()),
        };
        let reply = posed.and(reply);
        self.forward(
            &mut graph,
            markers,
            reply.is_ok(),
            &format!("event '{name}'"),
        );
        self.restore_graph((project, graph));
        Some(reply)
    }

    /// Starts the looping sequence of a non-activatable object; false when it has none.
    fn start_auto_loop(&mut self) -> bool {
        let Some(clip) = self.model.roles().auto_loop else {
            return false;
        };
        let clip_data = &self.model.asset.clips[clip];
        let start = loop_phase(&self.refr) * clip_data.duration();
        self.player = Some(AnimPlayer::new(clip, start, 1.0));
        self.cursors = Some(ClipCursors::new(clip_data));
        true
    }

    /// Writes a pose clip's single state over the local pose and refreshes the model pose.
    fn apply_pose_clip(&mut self, clip: usize) -> Result<(), TickError> {
        self.apply_clip_at(clip, 0.0)
    }

    /// Writes the state of `clip` at `time` over the local pose and refreshes the model pose.
    fn apply_clip_at(&mut self, clip: usize, time: f32) -> Result<(), TickError> {
        let asset = &self.model.asset;
        let mut cursors = ClipCursors::new(&asset.clips[clip]);
        sample(
            &asset.clips[clip],
            self.model.binding(clip),
            &mut cursors,
            time,
            &mut self.local_pose,
        )?;
        local_to_model(&asset.skeleton, &self.local_pose, &mut self.model_pose)?;
        Ok(())
    }

    /// Resets the local pose to the closed state: the rest pose under the closed pose clip, if any.
    fn reset_to_closed(&mut self) -> Result<(), TickError> {
        self.local_pose.copy_from_slice(self.model.rest_local());
        match self.model.roles().closed_pose {
            Some(clip) => self.apply_pose_clip(clip),
            None => Ok(()),
        }
    }

    /// Puts a freshly loaded object into its closed pose; false when it has none to apply.
    fn settle_closed_pose(&mut self) -> bool {
        if self.model.roles().closed_pose.is_none() {
            return false;
        }
        match self.reset_to_closed() {
            Ok(()) => true,
            Err(error) => {
                error!(
                    "anim: {} keeps its rest pose, closed pose failed: {error}",
                    self.refr
                );
                self.local_pose.copy_from_slice(self.model.rest_local());
                self.model_pose.copy_from_slice(self.model.rest_model());
                false
            }
        }
    }

    fn start(&mut self, clip: usize, from_end: bool) -> Result<(), ActivationError> {
        self.refuse_unless_clips()?;
        let duration = self.model.asset.clips[clip].duration();
        let (time, speed) = if from_end {
            (duration, -1.0)
        } else {
            (0.0, 1.0)
        };
        info!(
            "anim: start {} {} speed={speed}",
            self.refr,
            self.model.asset.clips[clip].name()
        );
        self.reset_to_closed()
            .map_err(|error| ActivationError::Pose(self.refr.clone(), error))?;
        self.player = Some(AnimPlayer::new(clip, time, speed));
        self.cursors = Some(ClipCursors::new(&self.model.asset.clips[clip]));
        self.reported.clear();
        Ok(())
    }

    /// The settled event of an activated motion whose marker was passed while its clip still
    /// plays: an activation now replaces that clip, so the event is owed before it.
    fn reached_settle(&self) -> Option<Settled> {
        if self.player.is_none() || self.is_in_motion() || !self.activated {
            return None;
        }
        Some(Settled {
            key: self.refr.clone(),
            state: self.door_state,
            cause: self.cause.clone(),
        })
    }

    fn toggle(&mut self, cause: Option<String>) -> Result<(), ActivationError> {
        let in_motion = self.is_in_motion();
        if let (Some(player), true) = (self.player.as_mut(), in_motion) {
            let reversed = -player.speed();
            player.set_speed(reversed);
            (self.door_state, self.target) = match self.door_state {
                DoorState::Opening => (DoorState::Closing, DoorState::Closed),
                _ => (DoorState::Opening, DoorState::Open),
            };
            info!("anim: reverse {} speed={reversed}", self.refr);
            self.cause = cause;
            return Ok(());
        }
        let roles = self.model.roles();
        let (open, close, opened_pose, closed_pose) = (
            roles.open,
            roles.close,
            roles.opened_pose,
            roles.closed_pose,
        );
        let no_clips = || ActivationError::NoClips(self.refr.clone());
        if self.door_state == DoorState::Closed {
            let clip = open.or(opened_pose).ok_or_else(no_clips)?;
            self.start(clip, false)?;
            (self.door_state, self.target) = (DoorState::Opening, DoorState::Open);
        } else {
            match (close, open, closed_pose) {
                (Some(close), _, _) => self.start(close, false)?,
                (None, Some(open), _) => self.start(open, true)?,
                (None, None, Some(closed)) => self.start(closed, false)?,
                (None, None, None) => return Err(no_clips()),
            }
            (self.door_state, self.target) = (DoorState::Closing, DoorState::Closed);
        }
        self.activated = true;
        self.cause = cause;
        Ok(())
    }

    /// Puts a freshly loaded object into the last pose of `clip`, played on it earlier; the tick
    /// that follows writes the pose to its rows.
    fn hold_end_of(&mut self, clip: usize) {
        let end = self.model.asset.clips[clip].duration();
        if let Err(error) = self.apply_clip_at(clip, end) {
            error!(
                "anim: {} keeps its rest pose, the end of its last played clip failed: {error}",
                self.refr
            );
        }
    }

    fn is_in_motion(&self) -> bool {
        matches!(self.door_state, DoorState::Opening | DoorState::Closing)
    }

    /// Advances the playing clip and refreshes the pose; true once it finished.
    fn advance(
        &mut self,
        dt: f32,
        fired: &mut Vec<FiredMarker>,
        reached_markers: &mut Vec<MarkerReached>,
    ) -> Result<bool, TickError> {
        match self.animator {
            Animator::Clips => {}
            Animator::Graph { .. } => return self.advance_graph(dt, reached_markers),
            Animator::GraphUnavailable { .. } => return Ok(true),
        }
        let (Some(player), Some(cursors)) = (&mut self.player, &mut self.cursors) else {
            return Ok(true);
        };
        let clip = &self.model.asset.clips[player.clip()];
        fired.clear();
        player.advance(dt, clip, fired);
        sample(
            clip,
            self.model.binding(player.clip()),
            cursors,
            player.time(),
            &mut self.local_pose,
        )?;
        local_to_model(
            &self.model.asset.skeleton,
            &self.local_pose,
            &mut self.model_pose,
        )?;

        for (index, marker) in fired
            .iter()
            .map(|fired| (fired.marker_index, &clip.markers()[fired.marker_index]))
        {
            debug!(
                "anim: marker {} {} {:?} at {:.3}",
                self.refr,
                clip.name(),
                marker.text,
                marker.time
            );
            let looping = clip.cycle() == Cycle::Loop;
            if looping || !self.reported.contains(&index) {
                if !looping {
                    self.reported.push(index);
                }
                reached_markers.push(MarkerReached {
                    key: self.refr.clone(),
                    name: marker.text.clone(),
                });
            }
            let reached = match animation_event_name(&marker.text)
                .to_ascii_lowercase()
                .as_str()
            {
                "opened" => Some(DoorState::Open),
                "closed" => Some(DoorState::Closed),
                _ => None,
            };
            if reached == Some(self.target) {
                self.door_state = self.target;
            }
        }
        let finished = player.is_finished();
        if finished {
            info!(
                "anim: done {} {} state={:?}",
                self.refr,
                clip.name(),
                self.target
            );
            self.door_state = self.target;
            self.player = None;
            self.cursors = None;
        }
        Ok(finished)
    }

    fn push_kinematic_poses(&self, entity: EntityId, out: &mut Vec<KinematicPose>) {
        if !(self.scale.is_finite() && self.scale > 0.0) {
            return;
        }
        let unscale = Mat4::from_scale(Vec3::splat(1.0 / self.scale));
        let rest_inverse = self.model.rest_model_inverse();
        #[allow(
            clippy::needless_range_loop,
            reason = "joint indexes two parallel pose arrays and is also emitted as the joint id"
        )]
        for joint in 0..self.model_pose.len() {
            if !self.model.is_moving(joint as u16) {
                continue;
            }
            let delta = self.model_pose[joint] * rest_inverse[joint];
            let body = self.world * delta * unscale;
            let (_, rotation, translation) = body.to_scale_rotation_translation();
            out.push(KinematicPose {
                entity,
                joint: joint as u16,
                translation,
                rotation,
            });
        }
    }
}

/// An activatable animated door as the prompt sees it.
#[derive(Debug, PartialEq, Eq)]
pub struct AnimatedDoor<'a> {
    pub name: Option<&'a Arc<str>>,
    /// Where the door is heading: `Open` or `Closed`, flipped the moment it is activated.
    pub target: DoorState,
}

/// A clip a script played on an object, which then holds the clip's last pose.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayedClip {
    pub name: String,
    /// Seconds.
    pub length: f32,
    /// The text of every marker the clip carries.
    pub markers: Vec<String>,
}

impl PlayedClip {
    /// Whether the clip carries a marker named `event`, whatever its case.
    pub fn has_marker(&self, event: &str) -> bool {
        self.markers
            .iter()
            .any(|marker| same_animation_event(marker, event))
    }
}

pub struct AnimatedObjects {
    states: HashMap<EntityId, AnimatedObjectState>,
    /// The clip a script played last on each object, by entity, for the session: an object
    /// streamed in again starts in that clip's last pose, as the original keeps it.
    held: HashMap<EntityId, usize>,
    active: ActiveSet<EntityId>,
    fired: Vec<FiredMarker>,
    /// Entities whose pose changed this frame, for the row writer.
    updated: Vec<EntityId>,
    /// The seconds each animation was handed in the last tick.
    steps: Vec<(EntityId, f32)>,
    kinematic: Vec<KinematicPose>,
    finished: Vec<EntityId>,
    /// Objects that reached their open or closed state since the last `take_settled`.
    settled: Vec<Settled>,
    /// Markers the playing clips passed and the graph events and text keys the objects' graphs
    /// produced since the last `take_markers`, in the order they fired.
    markers: Vec<MarkerReached>,
    /// Objects whose animation can no longer raise what scripts wait for, since the last
    /// `take_lost`.
    lost: Vec<AnimationLost>,
    /// Entities whose remembered kinematic poses the sim must forget.
    released: Vec<EntityId>,
    released_all: bool,
    graphs: ObjectGraphs,
}

#[cfg(test)]
impl Default for AnimatedObjects {
    /// Objects whose graphs have no converted unit to load from, for tests whose objects engage
    /// none.
    fn default() -> Self {
        Self::with_graphs(ObjectGraphs::new(""))
    }
}

impl AnimatedObjects {
    /// Objects whose model names an allow-listed graph in `graphs` run it; the others play their
    /// clips by name.
    pub fn with_graphs(graphs: ObjectGraphs) -> Self {
        Self {
            states: HashMap::new(),
            held: HashMap::new(),
            active: ActiveSet::new(),
            fired: Vec::new(),
            updated: Vec::new(),
            steps: Vec::new(),
            kinematic: Vec::new(),
            finished: Vec::new(),
            settled: Vec::new(),
            markers: Vec::new(),
            lost: Vec::new(),
            released: Vec::new(),
            released_all: false,
            graphs,
        }
    }

    pub fn apply_events(&mut self, events: Vec<AnimatedObjectEvent>) {
        let mut auto_loops = 0;
        for event in events {
            match event {
                AnimatedObjectEvent::Added(refr) => {
                    let entity = refr.entity;
                    self.active.remove(entity);
                    self.released.push(entity);
                    self.drop_markers_of(entity);
                    self.lost.extend(
                        self.states
                            .get(&entity)
                            .map(AnimatedObjectState::placed_anew),
                    );
                    let graph = refr.graph_project.clone().map(|project| {
                        let graph = self.graphs.engage(
                            &project,
                            &refr.model_path,
                            &refr.rig,
                            &refr.form_key,
                        );
                        (project, graph)
                    });
                    let mut state = AnimatedObjectState::new(refr);
                    let running = if let Some((project, graph)) = graph {
                        state.engage(&project, graph)
                    } else if let Some(&clip) = self.held.get(&entity) {
                        state.hold_end_of(clip);
                        true
                    } else if state.activatable {
                        state.settle_closed_pose()
                    } else {
                        let started = state.start_auto_loop();
                        auto_loops += usize::from(started);
                        started
                    };
                    if running {
                        self.active.insert(entity);
                    }
                    self.states.insert(entity, state);
                }
                AnimatedObjectEvent::Removed(entity) => {
                    self.drop_markers_of(entity);
                    if let Some(state) = self.states.remove(&entity) {
                        self.settled.retain(|settled| settled.key != state.refr);
                        self.lost.retain(|lost| lost.key != state.refr);
                    }
                    self.active.remove(entity);
                    self.released.push(entity);
                }
                AnimatedObjectEvent::Cleared => {
                    self.states.clear();
                    self.settled.clear();
                    self.markers.clear();
                    self.lost.clear();
                    self.active = ActiveSet::new();
                    self.released.clear();
                    self.released_all = true;
                }
            }
        }
        if auto_loops > 0 {
            info!("auto-play loops: {auto_loops} refs");
        }
    }

    /// Forgets the graph events and text keys of the object's earlier state that no script has
    /// taken: they belong to an object that is gone or has just been placed anew.
    fn drop_markers_of(&mut self, entity: EntityId) {
        if let Some(state) = self.states.get(&entity) {
            self.markers.retain(|marker| marker.key != state.refr);
        }
    }

    /// Whether the entity is an activatable animated object.
    pub fn contains(&self, entity: EntityId) -> bool {
        self.states
            .get(&entity)
            .is_some_and(|state| state.activatable)
    }

    /// Whether the entity's clip is playing.
    pub fn is_playing(&self, entity: EntityId) -> bool {
        self.active.contains(entity)
    }

    /// The active states of the entity's running graph from the root down, joined with `/`;
    /// `None` when it runs no graph.
    pub fn graph_state_path(&self, entity: EntityId) -> Option<String> {
        match &self.states.get(&entity)?.animator {
            Animator::Graph { graph, .. } => Some(graph.state_path()),
            Animator::Clips | Animator::GraphUnavailable { .. } => None,
        }
    }

    /// The active clip generators of the entity's running graph with their clip times; `None`
    /// when it runs no graph.
    #[cfg(test)]
    pub fn graph_active_clips(
        &self,
        entity: EntityId,
    ) -> Option<Vec<crate::anim::behavior::ActiveClip>> {
        match &self.states.get(&entity)?.animator {
            Animator::Graph { graph, .. } => Some(graph.active_clips()),
            Animator::Clips | Animator::GraphUnavailable { .. } => None,
        }
    }

    /// The door the entity is, when it is an activatable one.
    pub fn door(&self, entity: EntityId) -> Option<AnimatedDoor<'_>> {
        let state = self.states.get(&entity).filter(|state| state.activatable)?;
        let ActivatorKind::Door { name } = &state.kind else {
            return None;
        };
        Some(AnimatedDoor {
            name: name.as_ref(),
            target: state.target,
        })
    }

    /// Opens a closed object, closes an open one, reverses one mid-motion. `cause` is the
    /// reference that activated it, reported with the `Settled` that ends the motion.
    pub fn toggle(
        &mut self,
        entity: EntityId,
        cause: Option<String>,
    ) -> Result<(), ActivationError> {
        let state = self
            .states
            .get_mut(&entity)
            .filter(|state| state.activatable)
            .ok_or(ActivationError::NotResident(entity))?;
        let owed = state.reached_settle();
        state.toggle(cause)?;
        self.settled.extend(owed);
        self.held.remove(&entity);
        self.active.insert(entity);
        Ok(())
    }

    /// Plays the clip named `name` (case-insensitive) on the object once from its start, as a
    /// script's `PlayAnimation` asks, and holds its last pose afterwards, also when the object
    /// streams in again; the open/closed state it is heading for stays. A motion an activation
    /// started still settles when this clip ends; a clip played on its own settles nothing.
    pub fn play_named(
        &mut self,
        entity: EntityId,
        name: &str,
    ) -> Result<PlayedClip, ActivationError> {
        let state = self
            .states
            .get_mut(&entity)
            .ok_or(ActivationError::NotResident(entity))?;
        state.refuse_unless_clips()?;
        let clips = &state.model.asset.clips;
        let clip = clips
            .iter()
            .position(|clip| clip.name().eq_ignore_ascii_case(name))
            .ok_or_else(|| ActivationError::NoClipNamed {
                reference: state.refr.clone(),
                wanted: name.to_owned(),
                available: clips.iter().map(|clip| clip.name().to_owned()).collect(),
            })?;
        let played = PlayedClip {
            name: clips[clip].name().to_owned(),
            length: clips[clip].duration(),
            markers: clips[clip]
                .markers()
                .iter()
                .map(|marker| marker.text.clone())
                .collect(),
        };
        state.start(clip, false)?;
        self.held.insert(entity, clip);
        self.active.insert(entity);
        Ok(played)
    }

    /// Whether the activatable object is open or on its way there; `None` when it is not resident
    /// or not activatable.
    pub fn target_is_open(&self, entity: EntityId) -> Option<bool> {
        self.states
            .get(&entity)
            .filter(|state| state.activatable)
            .map(|state| state.target == DoorState::Open)
    }

    /// Opens (`open`) or closes the object, unless it is already on its way there or there:
    /// reverses one moving the other way. True when it set out.
    pub fn move_to(&mut self, entity: EntityId, open: bool) -> Result<bool, ActivationError> {
        let already = self
            .target_is_open(entity)
            .ok_or(ActivationError::NotResident(entity))?
            == open;
        if already {
            return Ok(false);
        }
        self.toggle(entity, None)?;
        Ok(true)
    }

    /// Sends the graph event `name` to the object's behavior graph, as a script's `PlayAnimation`
    /// does for an object that runs one. A graph never plays a clip by name instead: an event it
    /// does not take is [`GraphReply::Ignored`], reported with the object, graph, state and event.
    /// [`GraphReply::NoGraph`] for an object without a graph and for one that is not resident;
    /// [`GraphReply::Failed`] for one whose allow-listed graph is unavailable, and for one that
    /// fails taking the event, which is given up.
    pub fn send_event(&mut self, entity: EntityId, name: &str) -> GraphReply {
        let Some(state) = self.states.get_mut(&entity) else {
            return GraphReply::NoGraph;
        };
        if let Animator::GraphUnavailable { project, reason } = &state.animator {
            return GraphReply::Failed(format!(
                "its behavior graph {project} is unavailable: {reason}"
            ));
        }
        let Some(reply) = state.send_graph_event(name, &mut self.markers) else {
            return GraphReply::NoGraph;
        };
        match reply {
            Ok(EventReply::Accepted { time_left }) => {
                self.active.insert(entity);
                GraphReply::Accepted { time_left }
            }
            Ok(EventReply::Ignored(reason)) => GraphReply::Ignored(reason),
            Err(error) => {
                let failure = format!("could not take the event '{name}': {error}");
                let lost = state.give_up_graph(&failure);
                let reason = lost.as_ref().map_or(failure, |lost| lost.reason.clone());
                self.lost.extend(lost);
                self.active.remove(entity);
                GraphReply::Failed(reason)
            }
        }
    }

    /// The project of the behavior graph the object runs; `None` for an object that runs none,
    /// one whose graph is unavailable, and one that is not resident.
    pub fn graph_project(&self, entity: EntityId) -> Option<&str> {
        self.running_graph(entity).map(|(project, _)| project)
    }

    /// Whether the behavior graph the object runs has an event of that name, as a script names
    /// one: its events only, not the text keys of its clips (unlike [`Self::cannot_raise`]).
    pub fn has_graph_event(&self, entity: EntityId, name: &str) -> bool {
        self.running_graph(entity)
            .is_some_and(|(_, graph)| graph.has_event(name))
    }

    fn running_graph(&self, entity: EntityId) -> Option<(&str, &ObjectGraph)> {
        match &self.states.get(&entity)?.animator {
            Animator::Graph { project, graph } => Some((project.as_str(), graph.as_ref())),
            Animator::Clips | Animator::GraphUnavailable { .. } => None,
        }
    }

    /// Why the behavior graph running on the object can never raise `name`, matched as a
    /// script's wait matches it: none of its events and none of its clips' text keys is that name.
    /// `None` when it can, and for an object that runs no graph.
    pub fn cannot_raise(&self, entity: EntityId, name: &str) -> Option<String> {
        let Animator::Graph { project, graph } = &self.states.get(&entity)?.animator else {
            return None;
        };
        (!graph
            .raisable_names()
            .any(|raisable| same_animation_event(raisable, name)))
        .then(|| format!("its behavior graph {project} has no event or text key {name:?}"))
    }

    /// Advances every playing clip by `dt`. Costs nothing when none plays.
    pub fn tick(&mut self, dt: f32) {
        self.tick_each(|_| dt);
    }

    /// Advances every playing clip by the seconds `dt_of` gives its entity. Costs nothing when
    /// none plays.
    pub fn tick_each(&mut self, dt_of: impl Fn(EntityId) -> f32) {
        self.updated.clear();
        self.steps.clear();
        self.kinematic.clear();
        if self.active.is_empty() {
            return;
        }
        self.finished.clear();
        for entity in self.active.iter() {
            let Some(state) = self.states.get_mut(&entity) else {
                self.finished.push(entity);
                continue;
            };
            let step = dt_of(entity);
            self.steps.push((entity, step));
            match state.advance(step, &mut self.fired, &mut self.markers) {
                Ok(finished) => {
                    self.updated.push(entity);
                    state.push_kinematic_poses(entity, &mut self.kinematic);
                    if finished {
                        self.finished.push(entity);
                        if std::mem::take(&mut state.activated) {
                            self.settled.push(Settled {
                                key: state.refr.clone(),
                                state: state.door_state,
                                cause: state.cause.take(),
                            });
                        }
                    }
                }
                Err(error) => {
                    error!("anim: {} stopped: {error}", state.refr);
                    self.lost
                        .extend(state.give_up_graph(&format!("stopped: {error}")));
                    state.player = None;
                    state.cursors = None;
                    state.door_state = state.target;
                    state.activated = false;
                    state.cause = None;
                    self.finished.push(entity);
                }
            }
        }
        for entity in &self.finished {
            self.active.remove(*entity);
        }
    }

    /// The seconds each animation was handed in the last tick, for the scripts waiting on them.
    pub fn steps(&self) -> &[(EntityId, f32)] {
        &self.steps
    }

    /// The objects an activation opened or closed since the last call. Doors, containers and the
    /// other activators the engine animates all appear here; a clip a script played does not.
    pub fn take_settled(&mut self) -> Vec<Settled> {
        std::mem::take(&mut self.settled)
    }

    /// The named markers the playing clips passed since the last call, for the toggle clips and
    /// the clips a script played alike.
    pub fn take_markers(&mut self) -> Vec<MarkerReached> {
        std::mem::take(&mut self.markers)
    }

    /// The objects whose animation can no longer raise what scripts wait for, since the last
    /// call.
    pub fn take_lost(&mut self) -> Vec<AnimationLost> {
        std::mem::take(&mut self.lost)
    }

    /// This frame's world poses for the kinematic bodies; valid until the next tick.
    pub fn kinematic_poses(&self) -> &[KinematicPose] {
        &self.kinematic
    }

    /// Commands telling the sim to forget the poses of objects that were
    /// removed or replaced since the last call.
    pub fn take_kinematic_releases(&mut self) -> Vec<SimCommand> {
        let mut commands = Vec::new();
        if std::mem::take(&mut self.released_all) {
            commands.push(SimCommand::ReleaseAllKinematicPoses);
        }
        if !self.released.is_empty() {
            commands.push(SimCommand::ReleaseKinematicPoses(std::mem::take(
                &mut self.released,
            )));
        }
        commands
    }

    pub fn has_updates(&self) -> bool {
        !self.updated.is_empty()
    }

    /// Every resident animated object in its current pose, idle ones included.
    pub fn skeletons(&self) -> impl Iterator<Item = PosedSkeleton<'_>> {
        self.states.values().map(|state| PosedSkeleton {
            parents: state.model.asset.skeleton.parents(),
            model_pose: &state.model_pose,
            world: state.world,
            joint_reach: state.model.joint_reach(),
        })
    }

    pub fn poses(&self) -> AnimatedPoses<'_> {
        AnimatedPoses { objects: self }
    }
}

/// The poses of the objects that moved this frame.
pub struct AnimatedPoses<'a> {
    objects: &'a AnimatedObjects,
}

impl PoseSource for AnimatedPoses<'_> {
    fn len(&self) -> usize {
        self.objects.updated.len()
    }

    fn entity(&self, index: usize) -> EntityId {
        self.objects.updated[index]
    }

    fn pose(&self, index: usize) -> Option<RowPose<'_>> {
        let entity = *self.objects.updated.get(index)?;
        let Some(state) = self.objects.states.get(&entity) else {
            crate::utils::error_once(&format!("anim-pose-missing:{entity:?}"), || {
                format!(
                    "anim: {entity:?} was updated but has no state; its rows keep their last pose"
                )
            });
            return None;
        };
        Some(RowPose::Skeletal {
            refr_world: state.world,
            model_pose: &state.model_pose,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::anim::clip::Marker;
    use crate::anim::{AnimationAsset, Clip, Cycle, Interpolation, Keys, NodeTrack, Skeleton};
    use crate::sim::refr_entity_id;

    pub(crate) fn rig(clips: &[(&str, Cycle)]) -> Arc<AnimationRig> {
        rig_with_markers(clips, &[])
    }

    /// Every clip carries the markers `(time, text)`.
    pub(crate) fn rig_with_markers(
        clips: &[(&str, Cycle)],
        markers: &[(f32, &str)],
    ) -> Arc<AnimationRig> {
        let skeleton = Skeleton::new(
            vec!["node".to_owned()],
            vec![None],
            vec![Trs {
                translation: Vec3::ZERO,
                rotation: glam::Quat::IDENTITY,
                scale: Vec3::ONE,
            }],
        )
        .unwrap();
        let clips = clips
            .iter()
            .map(|(name, cycle)| {
                let track = NodeTrack {
                    node_name: "node".to_owned(),
                    translation: Some(
                        Keys::new(
                            vec![0.0, 1.0],
                            vec![Vec3::ZERO, Vec3::X],
                            Interpolation::Linear,
                        )
                        .unwrap(),
                    ),
                    rotation: None,
                    scale: None,
                };
                let markers = markers
                    .iter()
                    .map(|&(time, text)| Marker {
                        time,
                        text: text.to_owned(),
                    })
                    .collect();
                Clip::new((*name).to_owned(), 1.0, *cycle, vec![track], markers).unwrap()
            })
            .collect();
        let asset = AnimationAsset {
            skeleton,
            anim_joints: vec![],
            clips,
            skins: vec![],
            warnings: vec![],
        };
        Arc::new(AnimationRig::new(asset).unwrap())
    }

    /// Every clip is `seconds` long and carries the markers `(time, text)`.
    pub(crate) fn rig_of_length(
        clips: &[(&str, Cycle)],
        markers: &[(f32, &str)],
        seconds: f32,
    ) -> Arc<AnimationRig> {
        let skeleton = Skeleton::new(
            vec!["node".to_owned()],
            vec![None],
            vec![Trs {
                translation: Vec3::ZERO,
                rotation: glam::Quat::IDENTITY,
                scale: Vec3::ONE,
            }],
        )
        .unwrap();
        let clips = clips
            .iter()
            .map(|(name, cycle)| {
                let track = NodeTrack {
                    node_name: "node".to_owned(),
                    translation: Some(
                        Keys::new(
                            vec![0.0, seconds],
                            vec![Vec3::ZERO, Vec3::X],
                            Interpolation::Linear,
                        )
                        .unwrap(),
                    ),
                    rotation: None,
                    scale: None,
                };
                let markers = markers
                    .iter()
                    .map(|&(time, text)| Marker {
                        time,
                        text: text.to_owned(),
                    })
                    .collect();
                Clip::new((*name).to_owned(), seconds, *cycle, vec![track], markers).unwrap()
            })
            .collect();
        let asset = AnimationAsset {
            skeleton,
            anim_joints: vec![],
            clips,
            skins: vec![],
            warnings: vec![],
        };
        Arc::new(AnimationRig::new(asset).unwrap())
    }

    pub(crate) fn placed(
        key: &str,
        rig: &Arc<AnimationRig>,
        activatable: bool,
    ) -> AnimatedObjectEvent {
        placed_as(key, rig, activatable, ActivatorKind::Other)
    }

    fn placed_as(
        key: &str,
        rig: &Arc<AnimationRig>,
        activatable: bool,
        kind: ActivatorKind,
    ) -> AnimatedObjectEvent {
        AnimatedObjectEvent::Added(AnimatedRefr {
            entity: refr_entity_id(key),
            model_path: "m.glb".to_owned(),
            form_key: key.to_owned(),
            world: Mat4::IDENTITY,
            rig: Arc::clone(rig),
            activatable,
            kind,
            graph_project: None,
        })
    }

    fn door_named(name: Option<&str>) -> ActivatorKind {
        ActivatorKind::Door {
            name: name.map(Arc::from),
        }
    }

    fn target_of(objects: &AnimatedObjects, key: &str) -> DoorState {
        objects.door(refr_entity_id(key)).unwrap().target
    }

    fn tick_for(objects: &mut AnimatedObjects, steps: u32) {
        for _ in 0..steps {
            objects.tick(0.1);
        }
    }

    fn x_of(objects: &AnimatedObjects, key: &str) -> f32 {
        objects.states[&refr_entity_id(key)].model_pose[0].w_axis.x
    }

    #[test]
    fn play_named_starts_the_clip_of_that_name_whatever_its_case() {
        let rig = rig(&[("AnimIdle01", Cycle::Clamp), ("AnimPlay01", Cycle::Clamp)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("f", &rig, true)]);

        objects
            .play_named(refr_entity_id("f"), "animplay01")
            .unwrap();
        tick_for(&mut objects, 5);

        let state = &objects.states[&refr_entity_id("f")];
        assert_eq!(state.player.as_ref().map(AnimPlayer::clip), Some(1));
        assert!((x_of(&objects, "f") - 0.5).abs() < 1e-3);
    }

    #[test]
    fn a_played_clip_names_the_markers_it_carries_whatever_their_case() {
        let rig = rig_with_markers(&[("Stage2", Cycle::Clamp)], &[(0.5, "TransitionComplete")]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("f", &rig, true)]);

        let played = objects.play_named(refr_entity_id("f"), "stage2").unwrap();

        assert!(played.has_marker("transitioncomplete"));
        assert!(!played.has_marker("Stage3"));
    }

    #[test]
    fn play_named_refuses_a_clip_the_model_lacks_and_an_absent_object() {
        let rig = rig(&[("AnimIdle01", Cycle::Clamp)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("f", &rig, true)]);

        assert!(matches!(
            objects.play_named(refr_entity_id("f"), "stage2"),
            Err(ActivationError::NoClipNamed { available, .. }) if available == ["AnimIdle01"]
        ));
        assert!(matches!(
            objects.play_named(refr_entity_id("gone"), "AnimIdle01"),
            Err(ActivationError::NotResident(_))
        ));
    }

    /// The shape of the tripwire model: a fallback open clip `Set` and a one-frame clip `Trip`
    /// whose single key turns the node away from its rest pose.
    fn tripwire_rig() -> Arc<AnimationRig> {
        let skeleton = Skeleton::new(
            vec!["node".to_owned()],
            vec![None],
            vec![Trs {
                translation: Vec3::ZERO,
                rotation: glam::Quat::IDENTITY,
                scale: Vec3::ONE,
            }],
        )
        .unwrap();
        let held = |name: &str, x: f32| {
            let track = NodeTrack {
                node_name: "node".to_owned(),
                translation: Some(
                    Keys::new(vec![0.0], vec![Vec3::X * x], Interpolation::Linear).unwrap(),
                ),
                rotation: None,
                scale: None,
            };
            Clip::new(
                name.to_owned(),
                0.033_333,
                Cycle::Clamp,
                vec![track],
                vec![],
            )
            .unwrap()
        };
        let asset = AnimationAsset {
            skeleton,
            anim_joints: vec![],
            clips: vec![held("Set", 1.0), held("Trip", 3.0)],
            skins: vec![],
            warnings: vec![],
        };
        Arc::new(AnimationRig::new(asset).unwrap())
    }

    #[test]
    fn a_one_frame_clip_played_by_name_ends_in_its_pose_and_holds_it() {
        let rig = tripwire_rig();
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("wire", &rig, true)]);
        objects.toggle(refr_entity_id("wire"), None).unwrap();
        tick_for(&mut objects, 2);

        let played = objects.play_named(refr_entity_id("wire"), "trip").unwrap();
        objects.tick(1.0 / 60.0);
        let first_frame = x_of(&objects, "wire");
        tick_for(&mut objects, 100);

        assert_eq!(played.name, "Trip");
        assert!((played.length - 0.033_333).abs() < 1e-6);
        assert!((first_frame - 3.0).abs() < 1e-5, "{first_frame}");
        assert!((x_of(&objects, "wire") - 3.0).abs() < 1e-5);
    }

    #[test]
    fn an_object_that_streams_in_again_starts_in_the_last_pose_a_script_played() {
        let rig = tripwire_rig();
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("wire", &rig, true)]);
        objects.play_named(refr_entity_id("wire"), "Trip").unwrap();
        tick_for(&mut objects, 2);

        objects.apply_events(vec![
            AnimatedObjectEvent::Removed(refr_entity_id("wire")),
            placed("wire", &rig, true),
        ]);
        objects.tick(1.0 / 60.0);

        assert!((x_of(&objects, "wire") - 3.0).abs() < 1e-5);
        assert!(objects.has_updates(), "the held pose reaches the rows");
    }

    #[test]
    fn the_target_tells_where_an_activatable_object_heads_and_nothing_for_others() {
        let rig = rig(&[("Open", Cycle::Clamp), ("Close", Cycle::Clamp)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("c", &rig, true), placed("s", &rig, false)]);
        let lid = refr_entity_id("c");

        let at_rest = objects.target_is_open(lid);
        objects.move_to(lid, true).unwrap();
        let opening = objects.target_is_open(lid);
        objects.move_to(lid, false).unwrap();
        let closing = objects.target_is_open(lid);

        assert_eq!(at_rest, Some(false));
        assert_eq!(opening, Some(true));
        assert_eq!(closing, Some(false), "reversed mid-motion");
        assert_eq!(objects.target_is_open(refr_entity_id("s")), None);
        assert_eq!(objects.target_is_open(refr_entity_id("gone")), None);
    }

    #[test]
    fn a_looping_static_advances_without_activation() {
        let rig = rig(&[("Spin", Cycle::Loop)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("s", &rig, false)]);
        let phase = loop_phase("s");
        tick_for(&mut objects, 5);
        assert!((x_of(&objects, "s") - (phase + 0.5).fract()).abs() < 1e-3);
        tick_for(&mut objects, 7);
        assert!(
            (x_of(&objects, "s") - (phase + 1.2).fract()).abs() < 1e-3,
            "it wraps"
        );
        assert!(objects.has_updates());
    }

    #[test]
    fn looping_statics_start_at_a_phase_of_their_own_that_is_stable_per_ref() {
        let rig = rig(&[("Spin", Cycle::Loop)]);
        let start_of = |key: &str| {
            let mut objects = AnimatedObjects::default();
            objects.apply_events(vec![placed(key, &rig, false)]);
            objects.tick(0.0);
            x_of(&objects, key)
        };
        assert!((start_of("a") - start_of("a")).abs() < f32::EPSILON);
        assert!((start_of("a") - loop_phase("a")).abs() < 1e-3);
        assert!(
            (start_of("a") - start_of("b")).abs() > 1e-3,
            "two refs of one model are out of step"
        );
        assert!((0.0..1.0).contains(&loop_phase("anything")));
    }

    #[test]
    fn a_clamped_static_does_not_play() {
        let rig = rig(&[("Swing", Cycle::Clamp)]);
        let refr = AnimatedRefr {
            entity: refr_entity_id("s"),
            model_path: String::new(),
            form_key: "s".to_owned(),
            world: Mat4::IDENTITY,
            rig: Arc::clone(&rig),
            activatable: false,
            kind: ActivatorKind::Other,
            graph_project: None,
        };
        assert!(!refr.is_runtime_object());
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("s", &rig, false)]);
        tick_for(&mut objects, 5);
        assert!(x_of(&objects, "s").abs() < 1e-6);
        assert!(!objects.has_updates());
    }

    #[test]
    fn loop_wins_over_clamp_when_both_exist() {
        let rig = rig(&[("Swing", Cycle::Clamp), ("Spin", Cycle::Loop)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("s", &rig, false)]);
        tick_for(&mut objects, 5);
        assert!((x_of(&objects, "s") - (loop_phase("s") + 0.5).fract()).abs() < 1e-3);
    }

    #[test]
    fn a_looping_static_is_not_activatable() {
        let rig = rig(&[("Spin", Cycle::Loop)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("s", &rig, false)]);
        assert!(!objects.contains(refr_entity_id("s")));
        assert!(matches!(
            objects.toggle(refr_entity_id("s"), None),
            Err(ActivationError::NotResident(_))
        ));
    }

    #[test]
    fn an_activatable_object_waits_for_activation() {
        let rig = rig(&[("Open", Cycle::Clamp), ("Spin", Cycle::Loop)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("d", &rig, true)]);
        tick_for(&mut objects, 5);
        assert!(x_of(&objects, "d").abs() < 1e-6);
        assert!(objects.contains(refr_entity_id("d")));
        objects.toggle(refr_entity_id("d"), None).unwrap();
        tick_for(&mut objects, 5);
        assert!((x_of(&objects, "d") - 0.5).abs() < 1e-4);
    }

    #[test]
    fn moving_to_a_side_sets_out_only_when_the_object_is_not_bound_there() {
        let rig = rig(&[("Open", Cycle::Clamp), ("Close", Cycle::Clamp)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("c", &rig, true)]);
        let lid = refr_entity_id("c");

        assert!(!objects.move_to(lid, false).unwrap(), "already closed");
        assert!(objects.move_to(lid, true).unwrap());
        assert!(!objects.move_to(lid, true).unwrap(), "already opening");
        tick_for(&mut objects, 20);
        assert!(!objects.move_to(lid, true).unwrap(), "already open");
        assert!(objects.move_to(lid, false).unwrap());
        assert!(matches!(
            objects.move_to(refr_entity_id("elsewhere"), true),
            Err(ActivationError::NotResident(_))
        ));
    }

    #[test]
    fn a_door_reports_its_base_name_and_a_nameless_base_reports_none() {
        let rig = rig(&[("Open", Cycle::Clamp)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![
            placed_as("named", &rig, true, door_named(Some("Door"))),
            placed_as("nameless", &rig, true, door_named(None)),
        ]);
        let name_of = |key: &str| {
            objects
                .door(refr_entity_id(key))
                .unwrap()
                .name
                .map(ToString::to_string)
        };
        assert_eq!(name_of("named").as_deref(), Some("Door"));
        assert_eq!(name_of("nameless"), None);
    }

    #[test]
    fn a_door_heads_for_open_once_activated_and_back_to_closed_when_reversed() {
        let rig = rig(&[("Open", Cycle::Clamp)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed_as("d", &rig, true, door_named(Some("Door")))]);
        let entity = refr_entity_id("d");
        assert_eq!(target_of(&objects, "d"), DoorState::Closed);

        objects.toggle(entity, None).unwrap();
        assert_eq!(target_of(&objects, "d"), DoorState::Open, "opening");
        tick_for(&mut objects, 3);
        assert_eq!(target_of(&objects, "d"), DoorState::Open, "still opening");

        objects.toggle(entity, None).unwrap();
        assert_eq!(target_of(&objects, "d"), DoorState::Closed, "closing");

        tick_for(&mut objects, 15);
        assert_eq!(target_of(&objects, "d"), DoorState::Closed, "closed");
        objects.toggle(entity, None).unwrap();
        tick_for(&mut objects, 15);
        assert_eq!(target_of(&objects, "d"), DoorState::Open, "open");
    }

    #[test]
    fn only_activatable_doors_are_doors() {
        let rig = rig(&[("Open", Cycle::Clamp), ("Spin", Cycle::Loop)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![
            placed("container", &rig, true),
            placed_as("looping_door", &rig, false, door_named(Some("Door"))),
        ]);
        assert_eq!(objects.door(refr_entity_id("container")), None);
        assert_eq!(objects.door(refr_entity_id("looping_door")), None);
        assert_eq!(objects.door(refr_entity_id("unknown")), None);
    }

    #[test]
    fn removing_a_looping_static_stops_it() {
        let rig = rig(&[("Spin", Cycle::Loop)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("s", &rig, false)]);
        objects.apply_events(vec![AnimatedObjectEvent::Removed(refr_entity_id("s"))]);
        tick_for(&mut objects, 5);
        assert!(!objects.has_updates());
    }

    #[test]
    fn the_markers_a_toggle_clip_and_a_played_clip_pass_are_taken_once_as_the_model_spells_them() {
        let markers = [(0.25, "Stage2"), (0.5, "Sound: Open")];
        let rig = rig_with_markers(&[("Open", Cycle::Clamp), ("Play", Cycle::Clamp)], &markers);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("d", &rig, true)]);
        let entity = refr_entity_id("d");
        let reached = |names: &[&str]| -> Vec<MarkerReached> {
            names
                .iter()
                .map(|name| MarkerReached {
                    key: "d".to_owned(),
                    name: (*name).to_owned(),
                })
                .collect()
        };

        objects.toggle(entity, None).unwrap();
        tick_for(&mut objects, 15);
        assert_eq!(objects.take_markers(), reached(&["Stage2", "Sound: Open"]));
        assert_eq!(objects.take_markers(), [], "taken once");

        objects.play_named(entity, "Play").unwrap();
        tick_for(&mut objects, 15);
        assert_eq!(objects.take_markers(), reached(&["Stage2", "Sound: Open"]));
    }

    #[test]
    fn an_activated_object_settles_open_then_closed_each_with_its_activator() {
        let rig = rig(&[("Open", Cycle::Clamp)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("d", &rig, true)]);
        let entity = refr_entity_id("d");

        objects.toggle(entity, Some("player".to_owned())).unwrap();
        tick_for(&mut objects, 5);
        assert_eq!(objects.take_settled(), [], "still opening");
        tick_for(&mut objects, 10);
        let opened = objects.take_settled();
        objects.toggle(entity, None).unwrap();
        tick_for(&mut objects, 15);
        let closed = objects.take_settled();

        let settled = |state, cause: Option<&str>| Settled {
            key: "d".to_owned(),
            state,
            cause: cause.map(str::to_owned),
        };
        assert_eq!(opened, [settled(DoorState::Open, Some("player"))]);
        assert_eq!(closed, [settled(DoorState::Closed, None)]);
        assert_eq!(objects.take_settled(), [], "reported once");
    }

    #[test]
    fn an_object_reversed_mid_motion_settles_closed_with_the_last_activator() {
        let rig = rig(&[("Open", Cycle::Clamp)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("d", &rig, true)]);
        let entity = refr_entity_id("d");

        objects.toggle(entity, Some("first".to_owned())).unwrap();
        tick_for(&mut objects, 3);
        objects.toggle(entity, Some("second".to_owned())).unwrap();
        tick_for(&mut objects, 15);

        let settled = objects.take_settled();
        assert_eq!(settled.len(), 1);
        assert_eq!(settled[0].state, DoorState::Closed);
        assert_eq!(settled[0].cause.as_deref(), Some("second"));
    }

    #[test]
    fn a_clip_a_script_played_settles_nothing() {
        let rig = rig(&[("Open", Cycle::Clamp), ("Idle", Cycle::Clamp)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("d", &rig, true)]);

        objects.play_named(refr_entity_id("d"), "Idle").unwrap();
        tick_for(&mut objects, 15);

        assert_eq!(objects.take_settled(), []);
    }

    #[test]
    fn an_activatable_whose_only_clip_is_a_clamped_motion_opens_with_it_and_settles_open() {
        let rig = rig(&[("Idle", Cycle::Clamp)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("a", &rig, true)]);

        objects.toggle(refr_entity_id("a"), None).unwrap();
        tick_for(&mut objects, 15);

        assert_eq!(
            objects.take_settled(),
            [Settled {
                key: "a".to_owned(),
                state: DoorState::Open,
                cause: None
            }]
        );
    }

    #[test]
    fn an_activatable_with_only_a_looping_clip_refuses_activation_and_settles_nothing() {
        let rig = rig(&[("Idle", Cycle::Loop)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("a", &rig, true)]);

        let result = objects.toggle(refr_entity_id("a"), Some("player".to_owned()));
        tick_for(&mut objects, 15);

        assert!(matches!(result, Err(ActivationError::NoClips(_))));
        assert_eq!(objects.take_settled(), []);
    }

    #[test]
    fn an_object_toggled_twice_before_any_tick_settles_closed_once_with_the_second_activator() {
        let rig = rig(&[("Open", Cycle::Clamp)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("d", &rig, true)]);
        let entity = refr_entity_id("d");

        objects.toggle(entity, Some("first".to_owned())).unwrap();
        objects.toggle(entity, Some("second".to_owned())).unwrap();
        tick_for(&mut objects, 15);

        assert_eq!(
            objects.take_settled(),
            [Settled {
                key: "d".to_owned(),
                state: DoorState::Closed,
                cause: Some("second".to_owned())
            }]
        );
    }

    #[test]
    fn a_clip_a_script_played_while_an_activated_motion_ran_does_not_cancel_its_settled_event() {
        let rig = rig(&[("Open", Cycle::Clamp), ("Idle", Cycle::Clamp)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("d", &rig, true)]);
        let entity = refr_entity_id("d");

        objects.toggle(entity, Some("player".to_owned())).unwrap();
        tick_for(&mut objects, 3);
        objects.play_named(entity, "Idle").unwrap();
        tick_for(&mut objects, 15);

        let settled = objects.take_settled();
        assert_eq!(settled.len(), 1);
        assert_eq!(settled[0].state, DoorState::Open);
    }

    #[test]
    fn an_object_closed_again_after_its_opened_marker_still_settles_open_before_it_settles_closed()
    {
        let rig = rig_with_markers(&[("Open", Cycle::Clamp)], &[(0.5, "opened")]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed_as("d", &rig, true, door_named(None))]);
        let entity = refr_entity_id("d");

        objects.toggle(entity, Some("first".to_owned())).unwrap();
        tick_for(&mut objects, 7);
        assert_eq!(target_of(&objects, "d"), DoorState::Open);
        objects.toggle(entity, Some("second".to_owned())).unwrap();
        tick_for(&mut objects, 15);

        let states: Vec<_> = objects
            .take_settled()
            .into_iter()
            .map(|settled| settled.state)
            .collect();
        assert_eq!(states, [DoorState::Open, DoorState::Closed]);
    }

    #[test]
    fn a_motion_that_failed_to_play_settles_nothing_and_leaves_no_stale_activator_behind() {
        let rig = rig(&[("Open", Cycle::Clamp), ("Idle", Cycle::Clamp)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("d", &rig, true)]);
        let entity = refr_entity_id("d");
        objects.toggle(entity, Some("player".to_owned())).unwrap();
        let state = objects.states.get_mut(&entity).unwrap();
        state.local_pose.pop();

        tick_for(&mut objects, 15);
        assert_eq!(objects.take_settled(), []);

        let state = objects.states.get_mut(&entity).unwrap();
        state.local_pose = rig.rest_local().to_vec();
        objects.play_named(entity, "Idle").unwrap();
        tick_for(&mut objects, 15);
        assert_eq!(objects.take_settled(), []);
    }

    fn marker_names_taken_from(objects: &mut AnimatedObjects) -> Vec<String> {
        objects
            .take_markers()
            .into_iter()
            .map(|marker| marker.name)
            .collect()
    }

    fn played_with_marker_at(time: f32, cycle: Cycle) -> AnimatedObjects {
        let rig = rig_with_markers(&[("Play", cycle)], &[(time, "mark")]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("d", &rig, true)]);
        objects.play_named(refr_entity_id("d"), "Play").unwrap();
        objects
    }

    #[test]
    fn a_marker_at_the_start_of_a_played_clip_is_passed_once() {
        let mut objects = played_with_marker_at(0.0, Cycle::Clamp);

        tick_for(&mut objects, 15);

        assert_eq!(marker_names_taken_from(&mut objects), ["mark"]);
    }

    #[test]
    fn a_marker_at_the_very_end_of_a_played_clip_is_passed_once_however_the_time_is_stepped() {
        let missed: Vec<u32> = [10_u32, 16, 40]
            .into_iter()
            .filter(|&steps| {
                let mut objects = played_with_marker_at(1.0, Cycle::Clamp);
                for _ in 0..steps {
                    objects.tick(1.0 / steps as f32);
                }
                objects.tick(0.1);
                marker_names_taken_from(&mut objects) != ["mark"]
            })
            .collect();

        assert_eq!(missed, Vec::<u32>::new(), "steps that lost the marker");
    }

    #[test]
    fn a_looping_clip_passes_its_marker_in_every_loop() {
        let mut objects = played_with_marker_at(0.5, Cycle::Loop);

        tick_for(&mut objects, 23);

        assert_eq!(marker_names_taken_from(&mut objects), ["mark", "mark"]);
    }

    #[test]
    fn ticks_of_no_time_pass_no_marker_twice() {
        let mut objects = played_with_marker_at(0.5, Cycle::Clamp);

        objects.tick(0.0);
        tick_for(&mut objects, 6);
        objects.tick(0.0);
        objects.tick(0.0);

        assert_eq!(marker_names_taken_from(&mut objects), ["mark"]);
    }

    #[test]
    fn a_motion_reversed_after_its_marker_does_not_pass_the_marker_again_on_the_way_back() {
        let mut objects = played_with_marker_at(0.5, Cycle::Clamp);
        let entity = refr_entity_id("d");
        objects.toggle(entity, None).unwrap();
        tick_for(&mut objects, 7);
        let on_the_way_out = marker_names_taken_from(&mut objects);

        objects.toggle(entity, None).unwrap();
        tick_for(&mut objects, 15);

        assert_eq!(on_the_way_out, ["mark"]);
        assert_eq!(
            marker_names_taken_from(&mut objects),
            [] as [&str; 0],
            "the clip passes the marker again backwards"
        );
    }

    #[test]
    fn a_motion_reversed_twice_passes_its_marker_once_in_all() {
        let mut objects = played_with_marker_at(0.5, Cycle::Clamp);
        let entity = refr_entity_id("d");
        objects.toggle(entity, None).unwrap();
        tick_for(&mut objects, 7);
        objects.toggle(entity, None).unwrap();
        tick_for(&mut objects, 3);
        objects.toggle(entity, None).unwrap();
        tick_for(&mut objects, 15);

        assert_eq!(marker_names_taken_from(&mut objects), ["mark"]);
    }

    #[test]
    fn a_motion_reversed_before_its_marker_passes_it_once_when_it_goes_on() {
        let mut objects = played_with_marker_at(0.5, Cycle::Clamp);
        let entity = refr_entity_id("d");
        objects.toggle(entity, None).unwrap();
        tick_for(&mut objects, 3);
        objects.toggle(entity, None).unwrap();
        tick_for(&mut objects, 2);
        objects.toggle(entity, None).unwrap();
        tick_for(&mut objects, 15);

        assert_eq!(marker_names_taken_from(&mut objects), ["mark"]);
    }

    #[test]
    fn the_same_clip_played_again_passes_its_marker_again() {
        let mut objects = played_with_marker_at(0.5, Cycle::Clamp);
        let entity = refr_entity_id("d");
        tick_for(&mut objects, 7);
        objects.play_named(entity, "Play").unwrap();
        tick_for(&mut objects, 15);

        assert_eq!(marker_names_taken_from(&mut objects), ["mark", "mark"]);
    }

    #[test]
    fn a_looping_clip_keeps_no_record_of_the_markers_it_passed() {
        let mut objects = played_with_marker_at(0.5, Cycle::Loop);
        for _ in 0..2_000 {
            objects.tick(0.1);
        }
        let state = &objects.states[&refr_entity_id("d")];

        assert!(
            state.reported.len() <= 1,
            "{} entries after 200 s of a 1 s loop",
            state.reported.len()
        );
    }

    #[test]
    fn a_motion_that_a_script_clip_replaced_settles_with_the_activator_and_the_state_it_headed_for()
    {
        let rig = rig(&[("Open", Cycle::Clamp), ("Idle", Cycle::Clamp)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("d", &rig, true)]);
        let entity = refr_entity_id("d");

        objects.toggle(entity, Some("player".to_owned())).unwrap();
        tick_for(&mut objects, 3);
        objects.play_named(entity, "Idle").unwrap();
        tick_for(&mut objects, 15);

        assert_eq!(
            objects.take_settled(),
            [Settled {
                key: "d".to_owned(),
                state: DoorState::Open,
                cause: Some("player".to_owned())
            }]
        );
    }

    #[test]
    fn a_script_clip_replaced_by_a_script_clip_passes_only_the_markers_of_the_second() {
        let rig = rig_with_markers(&[("A", Cycle::Clamp)], &[(0.5, "mark")]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("d", &rig, true)]);
        let entity = refr_entity_id("d");
        objects.play_named(entity, "A").unwrap();
        tick_for(&mut objects, 3);

        objects.play_named(entity, "A").unwrap();
        tick_for(&mut objects, 7);

        assert_eq!(marker_names_taken_from(&mut objects), ["mark"]);
    }

    #[test]
    fn a_played_clip_finds_its_marker_whatever_blanks_the_model_puts_around_it() {
        let rig = rig_with_markers(&[("Play", Cycle::Clamp)], &[(0.5, " TransitionComplete ")]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("d", &rig, true)]);

        let played = objects.play_named(refr_entity_id("d"), "Play").unwrap();

        assert!(played.has_marker("TransitionComplete"));
    }

    #[test]
    fn an_activation_during_a_script_clip_on_an_open_object_settles_only_the_close() {
        let rig = rig(&[("Open", Cycle::Clamp), ("Idle", Cycle::Clamp)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("d", &rig, true)]);
        let entity = refr_entity_id("d");
        objects.toggle(entity, None).unwrap();
        tick_for(&mut objects, 15);
        objects.take_settled();
        objects.play_named(entity, "Idle").unwrap();
        tick_for(&mut objects, 3);

        objects.toggle(entity, None).unwrap();
        tick_for(&mut objects, 15);

        let states: Vec<_> = objects
            .take_settled()
            .into_iter()
            .map(|s| s.state)
            .collect();
        assert_eq!(states, [DoorState::Closed]);
    }
    fn two_objects_that_passed_a_marker() -> AnimatedObjects {
        let rig = rig_with_markers(&[("Open", Cycle::Clamp)], &[(0.5, "mark")]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("a", &rig, true), placed("b", &rig, true)]);
        for key in ["a", "b"] {
            objects.play_named(refr_entity_id(key), "Open").unwrap();
        }
        tick_for(&mut objects, 15);
        assert!(!objects.markers.is_empty(), "the clip passed no marker");
        objects
    }

    #[test]
    fn clearing_the_objects_drops_the_markers_not_yet_taken() {
        let mut objects = two_objects_that_passed_a_marker();

        objects.apply_events(vec![AnimatedObjectEvent::Cleared]);

        assert_eq!(objects.take_markers(), []);
    }

    #[test]
    fn removing_an_object_drops_its_markers_not_yet_taken_and_keeps_the_others() {
        let mut objects = two_objects_that_passed_a_marker();

        objects.apply_events(vec![AnimatedObjectEvent::Removed(refr_entity_id("a"))]);

        let keys: Vec<_> = objects
            .take_markers()
            .into_iter()
            .map(|marker| marker.key)
            .collect();
        assert!(
            !keys.is_empty() && keys.iter().all(|key| key == "b"),
            "{keys:?}"
        );
    }

    #[test]
    fn clearing_the_objects_drops_the_settled_events_not_yet_taken() {
        let rig = rig(&[("Open", Cycle::Clamp)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("d", &rig, true)]);
        objects
            .toggle(refr_entity_id("d"), Some("player".to_owned()))
            .unwrap();
        tick_for(&mut objects, 15);

        objects.apply_events(vec![AnimatedObjectEvent::Cleared]);

        assert_eq!(objects.take_settled(), []);
    }

    #[test]
    fn removing_an_object_drops_its_settled_event_not_yet_taken() {
        let rig = rig(&[("Open", Cycle::Clamp)]);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed("d", &rig, true)]);
        let entity = refr_entity_id("d");
        objects.toggle(entity, Some("player".to_owned())).unwrap();
        tick_for(&mut objects, 15);

        objects.apply_events(vec![AnimatedObjectEvent::Removed(entity)]);

        assert_eq!(objects.take_settled(), []);
    }

    pub(crate) mod graphs {
        use super::*;
        use crate::anim::object_graph::ObjectGraphs;
        use crate::anim::object_graph::test_support::{
            CHIME_MODEL_KEY, CHIME_PROJECT, POD_MODEL_KEY, POD_PROJECT, UNLISTED_PROJECT,
            chime_sequences, pod_index, pod_rig, rig_of, write_chime_unit, write_pod_unit,
        };
        use crate::audio::test_support::SharedBuffer;

        pub(crate) const POD: &str = "pod";

        pub(crate) fn pod_objects(projects: &[&str]) -> (tempfile::TempDir, AnimatedObjects) {
            pod_objects_for(POD, projects)
        }

        /// The pod model placed as the reference `key`, engaged to its graph when `projects`
        /// allow it.
        pub(crate) fn pod_objects_for(
            key: &str,
            projects: &[&str],
        ) -> (tempfile::TempDir, AnimatedObjects) {
            let root = tempfile::tempdir().unwrap();
            write_pod_unit(root.path());
            let graphs = ObjectGraphs::new(root.path().to_str().unwrap());
            let mut objects = AnimatedObjects::with_graphs(graphs);
            let project = pod_index(projects)
                .engaged_project(POD_MODEL_KEY)
                .map(str::to_owned);
            objects.apply_events(vec![placed_pod(key, project)]);
            (root, objects)
        }

        /// The invented chime model placed as the reference `key`; with `project` (an index path
        /// `folder/name.hkx`) it runs the graph written as that project's unit.
        pub(crate) fn chime_objects(
            key: &str,
            project: Option<&str>,
        ) -> (tempfile::TempDir, AnimatedObjects) {
            let root = tempfile::tempdir().unwrap();
            if let Some((folder, _)) = project.and_then(|project| project.rsplit_once('/')) {
                write_chime_unit(root.path(), folder);
            }
            let graphs = ObjectGraphs::new(root.path().to_str().unwrap());
            let mut objects = AnimatedObjects::with_graphs(graphs);
            objects.apply_events(vec![AnimatedObjectEvent::Added(AnimatedRefr {
                entity: refr_entity_id(key),
                model_path: CHIME_MODEL_KEY.to_owned(),
                form_key: key.to_owned(),
                world: Mat4::IDENTITY,
                rig: rig_of(chime_sequences()),
                activatable: true,
                kind: ActivatorKind::Other,
                graph_project: project.map(str::to_owned),
            })]);
            (root, objects)
        }
        pub(crate) fn placed_pod(key: &str, graph_project: Option<String>) -> AnimatedObjectEvent {
            placed_pod_as(key, graph_project, ActivatorKind::Other)
        }

        pub(crate) fn placed_pod_as(
            key: &str,
            graph_project: Option<String>,
            kind: ActivatorKind,
        ) -> AnimatedObjectEvent {
            placed_pod_on(key, graph_project, kind, pod_rig())
        }

        /// The pod model placed on `rig`, whose sequences the pod's graph plays.
        pub(crate) fn placed_pod_on(
            key: &str,
            graph_project: Option<String>,
            kind: ActivatorKind,
            rig: Arc<AnimationRig>,
        ) -> AnimatedObjectEvent {
            AnimatedObjectEvent::Added(AnimatedRefr {
                entity: refr_entity_id(key),
                model_path: POD_MODEL_KEY.to_owned(),
                form_key: key.to_owned(),
                world: Mat4::IDENTITY,
                rig,
                activatable: true,
                kind,
                graph_project,
            })
        }

        fn names(objects: &mut AnimatedObjects) -> Vec<String> {
            objects
                .take_markers()
                .into_iter()
                .map(|marker| marker.name)
                .collect()
        }

        #[test]
        fn an_object_of_a_graph_names_its_project() {
            let (_root, objects) = chime_objects(POD, Some(CHIME_PROJECT));

            assert_eq!(
                objects.graph_project(refr_entity_id(POD)),
                Some(CHIME_PROJECT)
            );
        }

        #[test]
        fn an_object_without_a_graph_or_not_resident_names_no_project() {
            let (_root, unlisted) = chime_objects(POD, None);
            let (_root, listed) = chime_objects(POD, Some(CHIME_PROJECT));

            assert_eq!(unlisted.graph_project(refr_entity_id(POD)), None);
            assert_eq!(listed.graph_project(refr_entity_id("elsewhere")), None);
        }

        #[test]
        fn the_events_of_the_graph_are_found_as_a_script_names_them() {
            let (_root, objects) = chime_objects(POD, Some(CHIME_PROJECT));
            let has = |name: &str| objects.has_graph_event(refr_entity_id(POD), name);

            assert!(has("Ring"));
            assert!(has("ring"), "ASCII case does not matter");
            assert!(!has(" Ring"), "blanks do");
            assert!(!has("ChimeKey"), "a text key of a clip is no event");
            assert!(!has("Nope"));
        }

        #[test]
        fn an_object_without_a_graph_or_not_resident_has_no_event() {
            let (_root, unlisted) = chime_objects(POD, None);
            let (_root, listed) = chime_objects(POD, Some(CHIME_PROJECT));

            assert!(!unlisted.has_graph_event(refr_entity_id(POD), "Ring"));
            assert!(!listed.has_graph_event(refr_entity_id("elsewhere"), "Ring"));
        }

        #[test]
        fn an_object_of_an_allowed_graph_shows_its_start_state_at_load_and_is_ticked() {
            let (_root, mut objects) = pod_objects(&[POD_PROJECT]);

            assert!(
                (x_of(&objects, POD) - 1.0).abs() < 1e-4,
                "the rest pose is -5"
            );
            objects.tick(0.0);
            assert!(objects.has_updates(), "the pose reaches the rows");
        }

        #[test]
        fn an_object_whose_graph_is_not_allowed_keeps_its_rest_pose_and_the_clip_path() {
            let (_root, mut objects) = pod_objects(&[UNLISTED_PROJECT]);

            assert!((x_of(&objects, POD) - crate::anim::behavior::tests::REST_X).abs() < 1e-4);
            assert_eq!(
                objects.send_event(refr_entity_id(POD), "Stage2"),
                GraphReply::NoGraph
            );
        }

        #[test]
        fn player_activation_of_an_object_with_a_graph_is_refused() {
            let (_root, mut objects) = pod_objects(&[POD_PROJECT]);

            let refusal = objects.toggle(refr_entity_id(POD), None);

            assert!(matches!(refusal, Err(ActivationError::OwnedByGraph { .. })));
            assert!((x_of(&objects, POD) - 1.0).abs() < 1e-4, "nothing moved");
        }

        #[test]
        fn an_event_plays_the_transition_and_its_text_key_ends_it() {
            let (_root, mut objects) = pod_objects(&[POD_PROJECT]);
            let entity = refr_entity_id(POD);
            objects.tick(0.2);

            let reply = objects.send_event(entity, "Stage2");

            assert_eq!(
                reply,
                GraphReply::Accepted {
                    time_left: Some(2.0)
                }
            );
            objects.tick(1.0);
            assert!((x_of(&objects, POD) - 2.0).abs() < 1e-4);
            assert!(!names(&mut objects).contains(&"TransitionComplete".to_owned()));
            objects.tick(1.0);
            assert!(
                (x_of(&objects, POD) - 3.0).abs() < 1e-4,
                "the looping Stage2"
            );
            assert_eq!(names(&mut objects), ["TransitionComplete", "Entered"]);
        }

        #[test]
        fn the_markers_of_a_graph_carry_the_object_and_the_sound_key_comes_with_the_event() {
            let (_root, mut objects) = pod_objects(&[POD_PROJECT]);
            objects.send_event(refr_entity_id(POD), "Stage2");

            assert_eq!(
                objects.take_markers(),
                [MarkerReached {
                    key: POD.to_owned(),
                    name: "SoundPlay.FixtureOpen".to_owned()
                }]
            );
        }

        #[test]
        fn an_event_the_graph_does_not_take_is_ignored_with_no_clip_played_by_that_name() {
            let (_root, mut objects) = pod_objects(&[POD_PROJECT]);
            let entity = refr_entity_id(POD);

            let unknown = objects.send_event(entity, "Stage2 ");
            let wrong_state = objects.send_event(entity, "Stage1");

            assert!(matches!(
                unknown,
                GraphReply::Ignored(IgnoredEvent::UnknownEvent { .. })
            ));
            assert!(matches!(
                wrong_state,
                GraphReply::Ignored(IgnoredEvent::NotAcceptedInState { .. })
            ));
            assert!((x_of(&objects, POD) - 1.0).abs() < 1e-4);
            assert_eq!(objects.take_markers(), Vec::<MarkerReached>::new());
        }

        #[test]
        fn an_ignored_event_is_warned_about_with_the_object_graph_state_and_event() {
            let (_root, mut objects) = pod_objects(&[POD_PROJECT]);
            let log = SharedBuffer::default();
            let guard = log.capture("trace");

            objects.send_event(refr_entity_id(POD), "Stage1");
            objects.send_event(refr_entity_id(POD), "Dance");
            drop(guard);

            let log = log.drain();
            let warnings: Vec<&str> = log.lines().filter(|line| line.contains("WARN")).collect();
            assert_eq!(warnings.len(), 2, "{log}");
            for (warning, event) in warnings.iter().zip(["Stage1", "Dance"]) {
                assert!(
                    warning.contains(&format!("anim: {POD} in graph "))
                        && warning.contains(&format!(
                            "Behavior.hkx, state stage1State, ignored the event '{event}'"
                        )),
                    "{warning}"
                );
            }
        }

        #[test]
        fn an_event_with_surrounding_blanks_is_ignored_and_the_warning_names_the_near_match() {
            let (_root, mut objects) = pod_objects(&[POD_PROJECT]);
            let log = SharedBuffer::default();
            let guard = log.capture("warn");

            let reply = objects.send_event(refr_entity_id(POD), "stage2 ");
            drop(guard);

            assert!(
                matches!(
                    reply,
                    GraphReply::Ignored(IgnoredEvent::UnknownEvent { .. })
                ),
                "{reply:?}"
            );
            let log = log.drain();
            assert!(
                log.contains("ignored the event 'stage2 '")
                    && log.contains("(the graph has 'Stage2', without the blanks)"),
                "{log}"
            );
        }

        #[test]
        fn a_script_event_in_another_case_moves_the_graph() {
            let (_root, mut objects) = pod_objects(&[POD_PROJECT]);

            let reply = objects.send_event(refr_entity_id(POD), "stage2");

            assert_eq!(
                reply,
                GraphReply::Accepted {
                    time_left: Some(2.0)
                }
            );
        }

        #[test]
        fn an_event_for_an_object_that_is_not_resident_has_no_graph() {
            let (_root, mut objects) = pod_objects(&[POD_PROJECT]);

            assert_eq!(
                objects.send_event(refr_entity_id("elsewhere"), "Stage2"),
                GraphReply::NoGraph
            );
        }

        #[test]
        fn a_still_pose_leaves_the_active_set_until_the_next_event() {
            let (_root, mut objects) = pod_objects(&[POD_PROJECT]);
            tick_for(&mut objects, 3);
            objects.tick(0.1);
            assert!(
                !objects.has_updates(),
                "Stage1 ended; the pose is held for free"
            );

            objects.send_event(refr_entity_id(POD), "Stage2");
            objects.tick(0.1);

            assert!(objects.has_updates());
        }

        #[test]
        fn markers_not_yet_taken_go_with_a_removed_object_and_with_a_cleared_world() {
            let (_root, mut objects) = pod_objects(&[POD_PROJECT]);
            objects.apply_events(vec![placed_pod("other", Some(POD_PROJECT.to_owned()))]);
            objects.send_event(refr_entity_id(POD), "Stage2");
            objects.send_event(refr_entity_id("other"), "Stage2");

            objects.apply_events(vec![AnimatedObjectEvent::Removed(refr_entity_id(POD))]);

            let kept = objects.take_markers();
            assert_eq!(kept.len(), 1);
            assert_eq!(kept[0].key, "other");

            objects.send_event(refr_entity_id("other"), "Stage1");
            objects.tick(5.0);
            objects.apply_events(vec![AnimatedObjectEvent::Cleared]);
            assert_eq!(objects.take_markers(), Vec::<MarkerReached>::new());
        }

        #[test]
        fn a_clip_played_by_name_is_refused_on_an_object_a_graph_owns_and_nothing_plays() {
            let (_root, mut objects) = pod_objects(&[POD_PROJECT]);

            let refusal = objects.play_named(refr_entity_id(POD), "Stage2Transition");

            assert!(matches!(refusal, Err(ActivationError::OwnedByGraph { .. })));
            objects.tick(1.0);
            assert!(
                (x_of(&objects, POD) - 1.0).abs() < 1e-4,
                "the pose did not move"
            );
            assert_eq!(objects.take_markers(), Vec::<MarkerReached>::new());
            assert!(
                objects.held.is_empty(),
                "no clip is remembered for a reload"
            );
        }

        #[test]
        fn an_object_placed_anew_without_a_removal_loses_the_markers_its_scripts_never_took() {
            let (_root, mut objects) = pod_objects(&[POD_PROJECT]);
            let entity = refr_entity_id(POD);
            objects.send_event(entity, "Stage2");
            objects.apply_events(vec![placed_pod("other", Some(POD_PROJECT.to_owned()))]);
            objects.send_event(refr_entity_id("other"), "Stage2");

            objects.apply_events(vec![placed_pod(POD, Some(POD_PROJECT.to_owned()))]);

            let kept = objects.take_markers();
            assert_eq!(kept.len(), 1, "{kept:?}");
            assert_eq!(kept[0].key, "other");
        }

        #[test]
        fn a_clip_cannot_be_started_on_an_object_a_graph_owns() {
            let (_root, mut objects) = pod_objects(&[POD_PROJECT]);
            let state = objects.states.get_mut(&refr_entity_id(POD)).unwrap();

            assert!(matches!(
                state.start(0, false),
                Err(ActivationError::OwnedByGraph { .. })
            ));
        }

        /// An object whose graph poses more joints than its model has, so that its events fail.
        pub(crate) fn objects_with_a_failing_graph(
            key: &str,
        ) -> (tempfile::TempDir, AnimatedObjects) {
            let (root, mut objects) = pod_objects_for(POD, &[POD_PROJECT]);
            let entity = refr_entity_id(key);
            objects.apply_events(vec![placed(key, &rig(&[("Open", Cycle::Clamp)]), true)]);
            let mut graph = objects
                .graphs
                .engage(POD_PROJECT, POD_MODEL_KEY, &pod_rig(), key)
                .unwrap();
            graph.tick(0.0).unwrap();
            objects.states.get_mut(&entity).unwrap().animator = Animator::Graph {
                project: POD_PROJECT.to_owned(),
                graph: Box::new(graph),
            };
            (root, objects)
        }

        /// Pod objects `keys` whose allow-listed graph has no converted unit; what was logged at
        /// error level while they were placed.
        pub(crate) fn pods_without_their_unit(keys: &[&str]) -> (AnimatedObjects, String) {
            let root = tempfile::tempdir().unwrap();
            let mut objects =
                AnimatedObjects::with_graphs(ObjectGraphs::new(root.path().to_str().unwrap()));
            let log = SharedBuffer::default();
            let guard = log.capture("error");
            objects.apply_events(
                keys.iter()
                    .map(|key| placed_pod(key, Some(POD_PROJECT.to_owned())))
                    .collect(),
            );
            drop(guard);
            (objects, log.drain())
        }

        /// Makes the next pose of the graph of `key` fail: the model loses a joint the graph poses.
        pub(crate) fn break_the_pose_of(objects: &mut AnimatedObjects, key: &str) {
            let state = objects.states.get_mut(&refr_entity_id(key)).unwrap();
            state.local_pose.pop();
        }

        /// [`objects_with_a_failing_graph`] whose object is ticked, so that its next tick fails.
        pub(crate) fn objects_whose_graph_stops(key: &str) -> (tempfile::TempDir, AnimatedObjects) {
            let (root, mut objects) = objects_with_a_failing_graph(key);
            objects.active.insert(refr_entity_id(key));
            (root, objects)
        }

        #[test]
        fn a_graph_whose_tick_fails_is_lost_unavailable_and_no_longer_ticked() {
            let (_root, mut objects) = objects_whose_graph_stops("narrow");
            let entity = refr_entity_id("narrow");

            objects.tick(0.1);

            let lost = objects.take_lost();
            assert_eq!(lost.len(), 1, "{lost:?}");
            assert_eq!(lost[0].key, "narrow");
            assert!(
                lost[0]
                    .reason
                    .starts_with(&format!("its behavior graph {POD_PROJECT} stopped: ")),
                "{lost:?}"
            );
            assert!(matches!(
                objects.play_named(entity, "Open"),
                Err(ActivationError::GraphUnavailable { .. })
            ));
            objects.tick(0.1);
            assert!(!objects.has_updates());
            assert_eq!(objects.take_lost(), []);
        }

        #[test]
        fn a_graph_that_fails_to_take_an_event_is_lost_and_unavailable() {
            let (_root, mut objects) = objects_with_a_failing_graph("narrow");
            let entity = refr_entity_id("narrow");

            objects.send_event(entity, "Stage2");

            let lost = objects.take_lost();
            assert_eq!(lost.len(), 1, "{lost:?}");
            assert!(
                lost[0].reason.starts_with(&format!(
                    "its behavior graph {POD_PROJECT} could not take the event 'Stage2': "
                )),
                "{lost:?}"
            );
            assert!(matches!(
                objects.send_event(entity, "Stage2"),
                GraphReply::Failed(reason) if reason.contains("is unavailable")
            ));
            assert_eq!(objects.take_lost(), [], "lost once");
        }

        #[test]
        fn an_object_placed_anew_over_its_state_is_lost_and_a_first_placement_is_not() {
            let (_root, mut objects) = pod_objects(&[POD_PROJECT]);
            assert_eq!(objects.take_lost(), [], "the first placement");

            objects.apply_events(vec![placed_pod(POD, Some(POD_PROJECT.to_owned()))]);

            assert_eq!(
                objects.take_lost(),
                [AnimationLost {
                    key: POD.to_owned(),
                    reason: format!(
                        "it was placed anew, and its behavior graph {POD_PROJECT} starts over"
                    ),
                    kind: LostKind::Graph,
                }]
            );
        }

        #[test]
        fn an_object_without_a_graph_placed_anew_loses_its_clip() {
            let (_root, mut objects) = pod_objects(&[]);

            objects.apply_events(vec![placed_pod(POD, None)]);

            assert_eq!(
                objects.take_lost(),
                [AnimationLost {
                    key: POD.to_owned(),
                    reason: "it was placed anew and starts over".to_owned(),
                    kind: LostKind::Clip,
                }]
            );
        }

        #[test]
        fn a_removed_object_takes_the_loss_no_script_has_heard_of_with_it() {
            let (_root, mut objects) = objects_with_a_failing_graph("narrow");
            objects.apply_events(vec![placed_pod("other", Some(POD_PROJECT.to_owned()))]);
            objects.send_event(refr_entity_id("narrow"), "Stage2");
            objects.apply_events(vec![placed_pod("other", Some(POD_PROJECT.to_owned()))]);

            objects.apply_events(vec![AnimatedObjectEvent::Removed(refr_entity_id("narrow"))]);

            let kept: Vec<String> = objects
                .take_lost()
                .into_iter()
                .map(|lost| lost.key)
                .collect();
            assert_eq!(kept, ["other"]);
        }

        #[test]
        fn an_event_whose_pose_fails_hands_the_scripts_nothing_it_raised() {
            let (_root, mut objects) = objects_with_a_failing_graph("narrow");

            let reply = objects.send_event(refr_entity_id("narrow"), "Stage2");

            assert!(
                matches!(&reply, GraphReply::Failed(reason) if reason.starts_with(&format!(
                    "its behavior graph {POD_PROJECT} could not take the event 'Stage2': its behavior graph posed "
                ))),
                "{reply:?}"
            );
            assert_eq!(
                objects.take_markers(),
                [],
                "SoundPlay.FixtureOpen was raised"
            );
        }

        #[test]
        fn a_tick_whose_pose_fails_hands_the_scripts_nothing_it_raised() {
            let (_root, mut objects) = pod_objects(&[POD_PROJECT]);
            objects.send_event(refr_entity_id(POD), "Stage2");
            tick_for(&mut objects, 19);
            objects.take_markers();
            break_the_pose_of(&mut objects, POD);

            objects.tick(0.5);

            assert_eq!(objects.take_markers(), [], "TransitionComplete was crossed");
            assert_eq!(objects.take_lost().len(), 1);
        }

        #[test]
        fn an_object_whose_event_failed_is_no_longer_ticked() {
            let (_root, mut objects) = objects_whose_graph_stops("narrow");

            objects.send_event(refr_entity_id("narrow"), "Stage2");
            objects.tick(0.1);

            assert!(!objects.updated.contains(&refr_entity_id("narrow")));
        }

        #[test]
        fn a_graph_cannot_raise_a_name_that_is_none_of_its_events_and_text_keys() {
            let (_root, mut objects) = pod_objects(&[POD_PROJECT]);
            objects.apply_events(vec![placed_pod("clips", None)]);
            let pod = refr_entity_id(POD);

            for raisable in ["Entered", "soundplay.fixtureopen", " TransitionComplete "] {
                assert_eq!(objects.cannot_raise(pod, raisable), None, "{raisable}");
            }
            assert_eq!(
                objects.cannot_raise(pod, "Stage3"),
                Some(format!(
                    "its behavior graph {POD_PROJECT} has no event or text key \"Stage3\""
                ))
            );
            assert_eq!(
                objects.cannot_raise(refr_entity_id("clips"), "Stage3"),
                None
            );
            assert_eq!(
                objects.cannot_raise(refr_entity_id("elsewhere"), "Stage3"),
                None
            );
        }

        #[test]
        fn a_cleared_world_forgets_the_objects_lost_before() {
            let (_root, mut objects) = pod_objects(&[POD_PROJECT]);
            objects.apply_events(vec![placed_pod(POD, Some(POD_PROJECT.to_owned()))]);

            objects.apply_events(vec![AnimatedObjectEvent::Cleared]);

            assert_eq!(objects.take_lost(), []);
        }

        #[test]
        fn a_clip_name_the_model_lacks_is_refused_as_owned_by_the_graph() {
            let (_root, mut objects) = pod_objects(&[POD_PROJECT]);

            let refusal = objects.play_named(refr_entity_id(POD), "NoSuchClip");

            assert!(
                matches!(refusal, Err(ActivationError::OwnedByGraph { .. })),
                "{refusal:?}"
            );
        }

        #[test]
        fn every_object_whose_graph_is_unavailable_logs_it_with_the_graph_and_the_reason() {
            let (_, log) = pods_without_their_unit(&["one", "two"]);

            for key in ["one", "two"] {
                assert!(
                    log.lines().any(|line| line.contains("ERROR")
                        && line.contains(&format!("anim: {key} runs no graph"))
                        && line.contains(POD_PROJECT)
                        && line.contains("cannot be loaded")),
                    "{key}: {log}"
                );
            }
        }

        #[test]
        fn an_object_whose_graph_is_unavailable_refuses_clips_by_name_and_activation_naming_the_graph()
         {
            let (mut objects, _) = pods_without_their_unit(&[POD]);
            let entity = refr_entity_id(POD);
            let is_the_refusal = |error: &ActivationError| {
                matches!(error, ActivationError::GraphUnavailable { reference, graph, reason }
                    if reference == POD && graph == POD_PROJECT && reason.contains("cannot be loaded"))
            };

            let by_name = objects.play_named(entity, "Stage2Transition").unwrap_err();
            let activation = objects.toggle(entity, None).unwrap_err();
            tick_for(&mut objects, 30);

            assert!(is_the_refusal(&by_name), "{by_name}");
            assert!(is_the_refusal(&activation), "{activation}");
            assert!(
                (x_of(&objects, POD) - crate::anim::behavior::tests::REST_X).abs() < 1e-4,
                "nothing moved it"
            );
            assert!(!objects.has_updates());
            assert!(objects.held.is_empty());
        }

        #[test]
        fn a_clip_cannot_be_started_on_an_object_whose_graph_is_unavailable() {
            let (mut objects, _) = pods_without_their_unit(&[POD]);
            let state = objects.states.get_mut(&refr_entity_id(POD)).unwrap();

            assert!(matches!(
                state.start(0, false),
                Err(ActivationError::GraphUnavailable { .. })
            ));
        }

        #[test]
        fn an_event_for_an_object_whose_graph_is_unavailable_fails_with_the_reason() {
            let (mut objects, _) = pods_without_their_unit(&[POD]);

            let reply = objects.send_event(refr_entity_id(POD), "Stage2");

            assert!(
                matches!(&reply, GraphReply::Failed(reason)
                    if reason.contains(POD_PROJECT) && reason.contains("cannot be loaded")),
                "{reply:?}"
            );
        }

        #[test]
        fn an_object_whose_graph_is_unavailable_reports_no_graph_state_path() {
            let (objects, _) = pods_without_their_unit(&[POD]);

            assert_eq!(objects.graph_state_path(refr_entity_id(POD)), None);
        }

        #[test]
        fn an_object_without_a_graph_in_the_index_keeps_playing_clips_by_name() {
            let (_root, mut objects) = pod_objects(&[]);

            let played = objects.play_named(refr_entity_id(POD), "Stage2Transition");

            assert!(played.is_ok(), "{played:?}");
        }

        #[test]
        fn a_graph_whose_pose_does_not_fit_the_model_fails_the_event_instead_of_ignoring_it() {
            let (_root, mut objects) = objects_with_a_failing_graph("narrow");

            let reply = objects.send_event(refr_entity_id("narrow"), "Stage2");

            assert!(matches!(reply, GraphReply::Failed(_)), "{reply:?}");
        }

        #[test]
        fn unloading_drops_the_graph_and_a_reload_starts_at_the_start_state() {
            let (_root, mut objects) = pod_objects(&[POD_PROJECT]);
            let entity = refr_entity_id(POD);
            objects.send_event(entity, "Stage2");
            objects.tick(1.0);

            objects.apply_events(vec![AnimatedObjectEvent::Removed(entity)]);
            assert_eq!(objects.send_event(entity, "Stage2"), GraphReply::NoGraph);
            objects.apply_events(vec![placed_pod(POD, Some(POD_PROJECT.to_owned()))]);

            assert!((x_of(&objects, POD) - 1.0).abs() < 1e-4);
            assert_eq!(
                objects.send_event(entity, "Stage2"),
                GraphReply::Accepted {
                    time_left: Some(2.0)
                }
            );
        }
    }
}
