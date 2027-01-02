//! The player's furniture slot checked end to end against a converted installation: the furniture
//! catalog's keywords select the furniture graphs of the player's race, the real `PlayerAnimation`
//! plays their clips once through the swap slot, reports their end and gives the slot back. Run with
//! `OPENFO4_INSTALL_DIR=<install> cargo test --lib real_install_furniture_slot -- --ignored --nocapture`.

use std::hint::black_box;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::actor::{ActorEvent, FurniturePhase, TRANSITION_TIMEOUT_SECONDS, forces_first_person};
use super::behavior::Issue;
use super::behavior::format::{
    BehaviorFile, BlendingTransitionEffectFields, ClipGeneratorFields, RawNode, StateInfoFields,
    StateMachineFields,
};
use super::behavior::{BehaviorResolver, compile_with_identity};
use super::character_assets::FIRST_PERSON_ASSETS_DIR;
use super::clip_library::ClipLibrary;
use super::real_install_furniture_activate::{
    DATA_PRECISION_SECONDS, FRAME_SECONDS, FurnitureClip, LENGTH_PRECISION_SECONDS, PIPBOY_PICKUP,
    VAULT_CONSOLE,
};
use super::real_install_self_animation::{
    Install, TICK_SECONDS, animated_player, player_with, state_names, unknown_bones,
    unresolved_clips,
};
use super::skeleton::Skeleton;
use super::subgraphs::{BehaviorFiles, Perspective, Situation, Subgraph};
use super::test_converted::ConvertedClip;
use crate::assets::furniture_catalog::{FurnitureDefinition, NotBuilt, load_furniture_catalog};
use crate::assets::{AssetRootEnv, resolve_asset_root};
use crate::audio::test_support::SharedBuffer;
use crate::sim::pipboy::{PipBoyAction, PipBoyPresence};
use crate::sim::test_world::{SPAWN_AT, spawned_at};
use crate::sim::{FIXED_DT, SimCommand, SimWorld};
use serde::de::DeserializeOwned;

/// The furniture base forms these tests measure, and the rows of the player race's subgraph data
/// that its keywords select: the Pip-Boy pickup, the vault console and the cryo pod.
pub(super) const PICKUP_FURNITURE: &str = "072E01:Fallout4.esm";
pub(super) const CONSOLE_FURNITURE: &str = "050377:Fallout4.esm";
pub(super) const POD_FURNITURE: &str = "02522D:Fallout4.esm";
const PICKUP_ROW: u32 = 2571;
const POD_ROW: u32 = 2572;
const CONSOLE_ROW: u32 = 2573;
const SINGLE_ANIMATION_GRAPH: &str = "singleanimfurniture";
const POD_GRAPH: &str = "furniturebehavior";
const GRAPH_POD_SEAT_STATE: &str = "Idle_Sitting";
/// `FurnitureBehavior`'s wildcard into its seated state, the state, and the looping clip generator
/// of `DialogueBehavior` that the state reaches through the graph's one behavior reference.
const POD_ENTRY_EVENT: &str = "g_IdleSitInstant";
const POD_SEAT_CLIP: &str = "PoseA_Idle1";
const POD_SEAT_ANIMATION: &str = r"Animations\PoseA_Idle1.hkt";
const SEAT_CHECKS_SECONDS: [f32; 3] = [5.0, 10.0, 30.0];
/// The clip name the single-animation furniture graph plays; the row's animation path replaces its
/// folder.
const ACTIVATE_CLIP: &str = r"Animations\Furniture\DoctorUseSyringe\Activate.hkt";

const SETTLE_SECONDS: f32 = 1.0;
const HOLD_SECONDS: f32 = 5.0;
const AFTER_END_SECONDS: f32 = 30.0;
const LEAVE_SECONDS: f32 = 3.0;

pub(super) fn keywords_of(install: &Install, furniture: &str) -> Vec<String> {
    load_furniture_catalog(install.db())
        .expect("furniture catalog")
        .get(furniture)
        .unwrap_or_else(|error| panic!("{error}"))
        .keywords
        .clone()
}

fn selected(install: &Install, furniture: &str) -> Subgraph {
    let keywords = keywords_of(install, furniture);
    install
        .selector()
        .select(
            Perspective::First,
            Situation::Furniture {
                keywords: &keywords,
            },
            &[],
        )
        .unwrap_or_else(|| panic!("{furniture}: no first-person furniture subgraph applies"))
        .clone()
}

/// One animation step of the player in the furniture's clip.
struct Frame {
    phase: FurniturePhase,
    /// The furniture clip's time at the end of the step.
    clip_time: f32,
    /// The raw names the step raised, in order.
    names: Vec<String>,
}

/// A spawned player with the real animation, settled, with the furniture entered.
struct Visit {
    sim: SimWorld,
    frames: Vec<Frame>,
}

impl Visit {
    fn new(install: &Install, furniture: &str) -> Self {
        let mut sim = spawned_at(animated_player(install), SPAWN_AT);
        for _ in 0..(SETTLE_SECONDS / FIXED_DT) as usize {
            sim.tick(FIXED_DT);
        }
        sim.drain_player_raised_names();
        sim.drain_player_anim_events();
        sim.begin_furniture_animation(&keywords_of(install, furniture));
        Self {
            sim,
            frames: Vec::new(),
        }
    }

    fn play(&mut self, seconds: f32) {
        for _ in 0..(seconds / FIXED_DT).round() as usize {
            self.sim.tick(FIXED_DT);
            let clips = self.sim.player_active_clip_states();
            let clip = clips
                .iter()
                .find(|clip| clip.single_play_left.is_some())
                .or(clips.first());
            self.frames.push(Frame {
                phase: self.sim.player_furniture_phase(),
                clip_time: clip.map_or(f32::NAN, |clip| clip.time),
                names: self.sim.drain_player_raised_names(),
            });
        }
    }

    fn play_until_ended(&mut self, clip: &FurnitureClip) {
        self.play(clip.length_seconds + 2.0);
        let last = self.frames.last().expect("frames");
        assert!(
            self.frames
                .iter()
                .any(|frame| frame.phase == FurniturePhase::Ended),
            "{}: the clip never reported its end: phases {:?}, last clip time {}, states {:?}, \
             clips {:?}",
            clip.name,
            self.phases(),
            last.clip_time,
            state_names(&self.sim),
            self.sim.player_active_clip_states()
        );
    }

    fn first_ended(&self, clip_length: f32) -> &Frame {
        let index = self
            .frames
            .iter()
            .position(|frame| frame.phase == FurniturePhase::Ended)
            .expect("an Ended frame");
        let ended = &self.frames[index];
        let previous = &self.frames[index - 1];
        assert_eq!(previous.phase, FurniturePhase::Playing);
        assert!(previous.clip_time < clip_length);
        assert!((ended.clip_time - clip_length).abs() < 1e-4);
        assert!(ended.clip_time - previous.clip_time <= FIXED_DT + 1e-4);
        ended
    }

    fn phases(&self) -> Vec<FurniturePhase> {
        let mut phases: Vec<FurniturePhase> = Vec::new();
        for frame in &self.frames {
            if phases.last() != Some(&frame.phase) {
                phases.push(frame.phase);
            }
        }
        phases
    }

    fn names(&self) -> Vec<&str> {
        self.frames
            .iter()
            .flat_map(|frame| frame.names.iter().map(String::as_str))
            .collect()
    }

    fn times_of(&self, name: &str) -> Vec<f32> {
        self.frames
            .iter()
            .flat_map(|frame| {
                frame
                    .names
                    .iter()
                    .filter(move |raised| raised.as_str() == name)
                    .map(|_| frame.clip_time)
            })
            .collect()
    }
}

fn assert_within_the_frame_after(times: &[f32], name: &str, data_time: f32) {
    assert_eq!(
        times.len(),
        1,
        "{name} at {data_time} s fires once: {times:?}"
    );
    let late = times[0] - data_time;
    assert!(
        (-DATA_PRECISION_SECONDS..=FRAME_SECONDS + DATA_PRECISION_SECONDS).contains(&late),
        "{name} fires in the frame ending {late} s after its time {data_time} s"
    );
}

#[test]
#[ignore = "needs the converted subgraph data in the install"]
fn the_catalog_keywords_select_the_furniture_rows() {
    let install = Install::open();
    for (furniture, row, graph) in [
        (PICKUP_FURNITURE, PICKUP_ROW, SINGLE_ANIMATION_GRAPH),
        (CONSOLE_FURNITURE, CONSOLE_ROW, SINGLE_ANIMATION_GRAPH),
        (POD_FURNITURE, POD_ROW, POD_GRAPH),
    ] {
        let keywords = keywords_of(&install, furniture);
        let subgraph = selected(&install, furniture);
        eprintln!("{furniture}: {subgraph:?}");
        assert_eq!(subgraph.ordinal, row, "{furniture}: row");
        assert!(
            subgraph.behavior_graph.to_lowercase().contains(graph),
            "{furniture}: graph {}",
            subgraph.behavior_graph
        );
        assert!(
            forces_first_person(&keywords),
            "{furniture}: no first-person keyword in {keywords:?}"
        );
        assert!(
            subgraph
                .target_keywords
                .iter()
                .all(|keyword| keywords.contains(keyword)),
            "{furniture}: the row's keywords {:?} are not all the furniture's {keywords:?}",
            subgraph.target_keywords
        );
    }
}

#[test]
#[ignore = "needs the converted subgraph data in the install"]
fn the_two_route_furnitures_have_no_third_person_row() {
    let install = Install::open();
    let selector = install.selector();
    for furniture in [PICKUP_FURNITURE, CONSOLE_FURNITURE] {
        let keywords = keywords_of(&install, furniture);
        assert!(
            selector
                .select(
                    Perspective::Third,
                    Situation::Furniture {
                        keywords: &keywords
                    },
                    &[]
                )
                .is_none(),
            "{furniture}: a third-person row applies"
        );
    }
}

#[test]
#[ignore = "needs the converted first-person graphs and clips in the install"]
fn the_clips_resolve_through_the_furniture_pack() {
    let install = Install::open();
    let catalog = install.catalog();
    for (furniture, clip) in [
        (PICKUP_FURNITURE, &PIPBOY_PICKUP),
        (CONSOLE_FURNITURE, &VAULT_CONSOLE),
    ] {
        let subgraph = selected(&install, furniture);
        assert_eq!(
            catalog.names().resolve(ACTIVATE_CLIP, &subgraph.anim_paths),
            Some(clip.name),
            "{furniture}: the row's animation paths {:?} must resolve the graph's clip into the \
             first-person furniture pack",
            subgraph.anim_paths
        );
        install
            .clip(clip.name)
            .unwrap_or_else(|error| panic!("{}: {error}", clip.name));
    }
}

#[test]
#[ignore = "needs the converted first-person graphs and clips in the install"]
fn the_pickup_clip_plays_once_through_the_real_player_path() {
    let install = Install::open();
    let mut visit = Visit::new(&install, PICKUP_FURNITURE);
    visit.play_until_ended(&PIPBOY_PICKUP);

    let ended = visit
        .first_ended(install.clip(PIPBOY_PICKUP.name).unwrap().duration())
        .clip_time;
    eprintln!("phases {:?}; the end at clip time {ended}", visit.phases());
    assert_eq!(
        visit.phases(),
        [FurniturePhase::Playing, FurniturePhase::Ended]
    );
    assert!(
        (ended - PIPBOY_PICKUP.length_seconds).abs() <= LENGTH_PRECISION_SECONDS,
        "ended at clip time {ended}, the clip is {} s",
        PIPBOY_PICKUP.length_seconds
    );

    visit.play(HOLD_SECONDS);
    let last = visit.frames.last().unwrap();
    assert_eq!(last.phase, FurniturePhase::Ended);
    assert!(
        (last.clip_time - ended).abs() < 1e-4,
        "the clip holds its end instead of wrapping: {} after {ended}",
        last.clip_time
    );
}

#[test]
#[ignore = "needs the converted first-person graphs and clips in the install"]
fn pipboy_idle_root_reaches_the_p1_buffer_once_in_the_frame_that_crosses_its_time() {
    let install = Install::open();
    let mut visit = Visit::new(&install, PICKUP_FURNITURE);
    visit.play_until_ended(&PIPBOY_PICKUP);

    let (_, idle_root_time) = PIPBOY_PICKUP
        .annotations
        .iter()
        .find(|(text, _)| *text == "pipboyIdleRoot")
        .unwrap();
    let frames: Vec<_> = visit
        .frames
        .iter()
        .enumerate()
        .filter(|(_, frame)| frame.names.iter().any(|name| name == "pipboyIdleRoot"))
        .map(|(index, _)| index + 1)
        .collect();
    assert_eq!(frames, [1103]);
    assert_within_the_frame_after(
        &visit.times_of("pipboyIdleRoot"),
        "pipboyIdleRoot",
        *idle_root_time,
    );

    let position = |name: &str| {
        visit
            .names()
            .iter()
            .position(|raised| *raised == name)
            .unwrap_or_else(|| panic!("{name} never raised: {:?}", visit.names()))
    };
    assert!(position("Off") < position("BootUp"));
    assert!(position("BootUp") < position("pipboyIdleRoot"));
}

/// The furniture's clip carries `idleChairSittingNoPerspectiveSwitch` and `idleChairGetUp` as
/// annotations at the end and its graph raises both again as triggers; scripts registered for them
/// hear both, so nothing de-duplicates them.
#[test]
#[ignore = "needs the converted first-person graphs and clips in the install"]
fn the_pickups_end_names_come_as_annotations_and_again_as_graph_events() {
    let install = Install::open();
    let mut visit = Visit::new(&install, PICKUP_FURNITURE);
    visit.play_until_ended(&PIPBOY_PICKUP);

    let times = |name| visit.times_of(name);
    eprintln!(
        "idleChairSittingNoPerspectiveSwitch {:?}, idleChairGetUp {:?}, ReevaluateGraphState {:?}",
        times("idleChairSittingNoPerspectiveSwitch"),
        times("idleChairGetUp"),
        times("ReevaluateGraphState")
    );
    for name in ["idleChairSittingNoPerspectiveSwitch", "idleChairGetUp"] {
        let raised = times(name);
        assert_eq!(
            raised.len(),
            2,
            "{name}: annotation and graph event: {raised:?}"
        );
        assert!(
            raised[0] < raised[1],
            "{name}: the annotation comes first: {raised:?}"
        );
    }
    let events = visit.sim.drain_player_anim_events();
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ActorEvent::PipboyLowered | ActorEvent::PipboyRaised)),
        "the furniture's end trigger must not move the Pip-Boy: {events:?}"
    );
}

#[test]
#[ignore = "needs the converted first-person graphs and clips in the install"]
fn each_pickup_annotation_fires_once_except_the_two_graph_event_names_which_fire_twice_and_no_name_follows_the_end()
 {
    let install = Install::open();
    let mut visit = Visit::new(&install, PICKUP_FURNITURE);
    visit.play_until_ended(&PIPBOY_PICKUP);

    let at_end = visit.names().len();
    let fired = |name: &str| {
        visit
            .names()
            .iter()
            .filter(|raised| **raised == name)
            .count()
    };
    let observed: Vec<(&str, usize)> = PIPBOY_PICKUP
        .annotations
        .iter()
        .map(|(name, _)| (*name, fired(name)))
        .collect();
    eprintln!("firings of the pickup's annotations in the first pass: {observed:?}");
    let also_graph_events = ["idleChairSittingNoPerspectiveSwitch", "idleChairGetUp"];
    for (name, _) in PIPBOY_PICKUP.annotations {
        let expected = if also_graph_events.contains(name) {
            2
        } else {
            1
        };
        assert_eq!(fired(name), expected, "{name}: {observed:?}");
    }
    assert_eq!(fired("SoundPlay.NPCHumanPipboyClampOn"), 1);

    visit.play(AFTER_END_SECONDS);
    assert_eq!(
        visit.names().len(),
        at_end,
        "names after the end: {:?}",
        &visit.names()[at_end..]
    );
}

#[test]
#[ignore = "needs the converted first-person graphs and clips in the install"]
fn the_console_clip_plays_once_and_ends_at_its_length() {
    let install = Install::open();
    let mut visit = Visit::new(&install, CONSOLE_FURNITURE);
    visit.play_until_ended(&VAULT_CONSOLE);

    assert_eq!(
        visit.phases(),
        [FurniturePhase::Playing, FurniturePhase::Ended]
    );
    let ended = visit
        .first_ended(install.clip(VAULT_CONSOLE.name).unwrap().duration())
        .clip_time;
    assert!(
        (ended - VAULT_CONSOLE.length_seconds).abs() <= LENGTH_PRECISION_SECONDS,
        "ended at clip time {ended}, the clip is {} s",
        VAULT_CONSOLE.length_seconds
    );
    for name in ["On", "Off", "Play01"] {
        let data_time = VAULT_CONSOLE
            .annotations
            .iter()
            .find(|(text, _)| *text == name)
            .unwrap()
            .1;
        assert_within_the_frame_after(&visit.times_of(name), name, data_time);
    }
    assert!(
        visit
            .names()
            .contains(&"Soundplay.NPCHumanGearDoorPanelActivate"),
        "the raw name keeps its case: {:?}",
        visit.names()
    );

    visit.play(HOLD_SECONDS);
    assert_eq!(visit.frames.last().unwrap().phase, FurniturePhase::Ended);
}

/// Where the seated player is after `seconds` more in the pod.
#[derive(Debug)]
struct SeatCheck {
    phase: FurniturePhase,
    in_seat_state: bool,
}

fn seat_check(visit: &mut Visit, seconds: f32) -> SeatCheck {
    visit.play(seconds);
    let states = state_names(&visit.sim);
    let clips = visit.sim.player_active_clip_states();
    eprintln!("states {states:?}; clips {clips:?}");
    SeatCheck {
        phase: visit.sim.player_furniture_phase(),
        in_seat_state: states.iter().any(|state| state == GRAPH_POD_SEAT_STATE),
    }
}

/// The checks at 5 s, 10 s and 30 s in the pod, and the warnings meanwhile.
fn seated_for_thirty_seconds(install: &Install) -> ([SeatCheck; 3], String) {
    let log = SharedBuffer::default();
    let mut visit = Visit::new(install, POD_FURNITURE);
    let guard = log.capture("warn");
    let checks = [
        seat_check(&mut visit, TRANSITION_TIMEOUT_SECONDS),
        seat_check(&mut visit, TRANSITION_TIMEOUT_SECONDS),
        seat_check(&mut visit, 4.0 * TRANSITION_TIMEOUT_SECONDS),
    ];
    drop(guard);
    let warnings = log.drain();
    eprintln!("warnings while seated:\n{warnings}");
    (checks, warnings)
}

#[test]
#[ignore = "needs the converted first-person graphs and clips in the install"]
fn the_pod_row_seats_the_player_in_idle_sitting_past_the_transition_timeout() {
    let install = Install::open();

    let (checks, warnings) = seated_for_thirty_seconds(&install);

    for check in &checks {
        assert_eq!(check.phase, FurniturePhase::Starting, "{checks:?}");
        assert!(check.in_seat_state, "{checks:?}");
    }
    assert_eq!(
        warnings
            .matches("played no single-play clip within")
            .count(),
        1,
        "{warnings}"
    );
}

const POD_REFERENCE: &str = "04A011:Fallout4.esm";
const SEATED_SECONDS: f32 = 30.0;
/// `FurnitureBehavior`'s event from `Idle_Sitting` to `Exit_To_Stand`, as the graph spells it.
const GRAPH_EXIT_REQUEST_EVENT: &str = "standStart";
const GRAPH_EXIT_STATE: &str = "Exit_To_Stand";
const GRAPH_EXIT_CLIP: &str = "ExitToStand";

/// The pod's own converted model, with the clips its toggle and its graph play.
const POD_MODEL_CLIPS: &str = "meshes/Furniture/CryoPod/CryoPod01.glb";
const POD_WAKE_CLIP: &str = "GameStartCryo";
const POD_OPEN_CLIP: &str = "ExitCryo";
const POD_EXIT_KEY: &str = "exitStop";
/// The event node 7 `DeactivateCameraOverideModifier` raises as the furniture graph is deactivated.
const GRAPH_DEACTIVATION_EVENT: &str = "CameraOverrideStop";
const LEAVE_FRAMES_AT_MOST: f32 = 2.0;

/// The pod's converted furniture graph, read as data: nothing here runs it.
fn graph_file(install: &Install) -> Arc<BehaviorFile> {
    let graph = selected(install, POD_FURNITURE).behavior_graph;
    behavior_files_as_the_game_opens_them()
        .load_behavior(&graph)
        .unwrap_or_else(|error| panic!("{graph}: {error}"))
}

fn fields_of<T: DeserializeOwned>(node: &RawNode) -> T {
    let fields = node
        .fields
        .clone()
        .unwrap_or_else(|| panic!("node {} ({}) carries no fields", node.id, node.class));
    serde_json::from_value(fields)
        .unwrap_or_else(|error| panic!("node {} ({}): {error}", node.id, node.class))
}

fn node_by_id(graph: &BehaviorFile, id: i32) -> &RawNode {
    graph
        .nodes
        .iter()
        .find(|node| node.id == id)
        .unwrap_or_else(|| panic!("the furniture graph: no node {id}"))
}

fn node_named<'a>(graph: &'a BehaviorFile, class: &str, name: &str) -> &'a RawNode {
    graph
        .nodes
        .iter()
        .find(|node| node.class == class && node.name.as_deref() == Some(name))
        .unwrap_or_else(|| panic!("the furniture graph: no {class} called {name}"))
}

/// The length of the converted clip the graph's exit generator plays for the pod.
fn exit_clip_seconds(install: &Install) -> f32 {
    let graph = graph_file(install);
    let generator: ClipGeneratorFields =
        fields_of(node_named(&graph, "hkbClipGenerator", GRAPH_EXIT_CLIP));
    let authored = generator
        .animation_name
        .expect("the exit generator names an animation");
    let subgraph = selected(install, POD_FURNITURE);
    let name = install
        .catalog()
        .names()
        .resolve(&authored, &subgraph.anim_paths)
        .unwrap_or_else(|| panic!("{authored} resolves to no clip"))
        .to_owned();
    let library = ClipLibrary::open(install.assets(), FIRST_PERSON_ASSETS_DIR)
        .expect("first-person clip index");
    let pack = library
        .packs()
        .iter()
        .find(|pack| pack.clips.contains(&name))
        .unwrap_or_else(|| panic!("{name} is in no pack of the clip index"));
    let path = format!(
        "{}/{FIRST_PERSON_ASSETS_DIR}/{}",
        install.assets(),
        pack.file
    );
    ConvertedClip::read(path, &name).duration()
}

/// The blend of the transition the exit request takes into the exit state.
fn exit_blend_seconds(install: &Install) -> f32 {
    let graph = graph_file(install);
    let request = graph
        .events
        .iter()
        .position(|event| event == GRAPH_EXIT_REQUEST_EVENT)
        .unwrap_or_else(|| panic!("the furniture graph: no event {GRAPH_EXIT_REQUEST_EVENT}"));
    let exit_state = node_named(&graph, "hkbStateMachineStateInfo", GRAPH_EXIT_STATE);
    let exit_state_id = fields_of::<StateInfoFields>(exit_state).state_id;
    let machine = graph
        .nodes
        .iter()
        .filter(|node| node.class == "hkbStateMachine")
        .map(fields_of::<StateMachineFields>)
        .find(|machine| machine.states.contains(&exit_state.id))
        .unwrap_or_else(|| panic!("the furniture graph: no machine holds {GRAPH_EXIT_STATE}"));
    let from_states = machine
        .states
        .iter()
        .flat_map(|&state| fields_of::<StateInfoFields>(node_by_id(&graph, state)).transitions);
    let durations: Vec<f32> = from_states
        .chain(machine.wildcard_transitions.iter().cloned())
        .filter(|transition| {
            usize::try_from(transition.event_id) == Ok(request)
                && transition.to_state_id == exit_state_id
        })
        .map(|transition| {
            let effect = transition
                .transition
                .expect("the exit transition has an effect");
            fields_of::<BlendingTransitionEffectFields>(node_by_id(&graph, effect)).duration
        })
        .collect();
    assert!(
        !durations.is_empty()
            && durations
                .iter()
                .all(|duration| duration.to_bits() == durations[0].to_bits()),
        "the furniture graph: the blends into {GRAPH_EXIT_STATE}: {durations:?}"
    );
    durations[0]
}

/// When the test registers after the exit request: one step past the exit key of the pod's toggle
/// clip, and one step past the exit key of the pod's graph, whose open follows its wake-up.
fn registration_seconds(install: &Install) -> [f32; 2] {
    let path = format!("{}/{POD_MODEL_CLIPS}", install.assets());
    let wake = ConvertedClip::read(&path, POD_WAKE_CLIP).duration();
    let exit_key = ConvertedClip::read(&path, POD_OPEN_CLIP).marker_time(POD_EXIT_KEY);
    [exit_key + FIXED_DT, wake + exit_key + FIXED_DT]
}

/// One animation step after the exit request.
struct ExitFrame {
    /// Seconds since the exit request at the end of the step.
    since_request: f32,
    phase: FurniturePhase,
    occupied: bool,
    in_exit_state: bool,
    /// The exit clip's local time and single-play time left, while it is active.
    exit_clip: Option<(f32, f32)>,
    names: Vec<String>,
}

/// The pod row seated for [`SEATED_SECONDS`] with the occupancy of the pod, then the exit request
/// as the occupant's activation sends it to the player; the unarmed states before the seat and
/// every step after the request.
struct PodExit {
    clip_seconds: f32,
    unarmed_states: Vec<String>,
    seated_states: Vec<String>,
    frames: Vec<ExitFrame>,
    states_after: Vec<String>,
}

fn pod_exit(install: &Install) -> PodExit {
    let mut visit = Visit::new(install, POD_FURNITURE);
    let unarmed_states = state_names(&visit.sim);
    visit.sim.apply(SimCommand::SitInFurniture {
        reference: POD_REFERENCE.to_owned(),
    });
    visit.play(SEATED_SECONDS);
    let seated_states = state_names(&visit.sim);
    eprintln!(
        "seated: phase {:?}; states {seated_states:?}; clips {:?}; {GRAPH_DEACTIVATION_EVENT} raised \
         {} times before the request",
        visit.sim.player_furniture_phase(),
        visit.sim.player_active_clip_states(),
        visit.times_of(GRAPH_DEACTIVATION_EVENT).len()
    );

    visit.sim.send_furniture_event(GRAPH_EXIT_REQUEST_EVENT);
    visit.sim.apply(SimCommand::BeginFurnitureExit);
    let clip_seconds = exit_clip_seconds(install);
    let steps = ((clip_seconds + LEAVE_SECONDS) / FIXED_DT).round() as usize;
    let frames = (1..=steps)
        .map(|step| {
            visit.sim.tick(FIXED_DT);
            let exit_clip = visit
                .sim
                .player_active_clip_states()
                .into_iter()
                .find(|clip| clip.name.as_deref() == Some(GRAPH_EXIT_CLIP))
                .and_then(|clip| clip.single_play_left.map(|left| (clip.time, left)));
            ExitFrame {
                since_request: step as f32 * FIXED_DT,
                phase: visit.sim.player_furniture_phase(),
                occupied: visit.sim.player_furniture().is_some(),
                in_exit_state: state_names(&visit.sim)
                    .iter()
                    .any(|state| state == GRAPH_EXIT_STATE),
                exit_clip,
                names: visit.sim.drain_player_raised_names(),
            }
        })
        .collect();
    PodExit {
        clip_seconds,
        unarmed_states,
        seated_states,
        frames,
        states_after: state_names(&visit.sim),
    }
}

impl PodExit {
    fn leave(&self) -> usize {
        self.frames
            .iter()
            .position(|frame| !frame.occupied)
            .expect("the player never left the pod")
    }

    fn raised_at(&self, name: &str) -> Vec<usize> {
        self.frames
            .iter()
            .enumerate()
            .flat_map(|(at, frame)| {
                frame
                    .names
                    .iter()
                    .filter(move |raised| raised.as_str() == name)
                    .map(move |_| at)
            })
            .collect()
    }

    fn report(&self) {
        let leave = self.leave();
        eprintln!(
            "leave at {} s after the request (phase {:?}); {GRAPH_DEACTIVATION_EVENT} at {:?} s; \
             idleChairGetUp at {:?} s; ReevaluateGraphState at {:?} s",
            self.frames[leave].since_request,
            self.frames[leave].phase,
            self.seconds_of(GRAPH_DEACTIVATION_EVENT),
            self.seconds_of("idleChairGetUp"),
            self.seconds_of("ReevaluateGraphState"),
        );
    }

    fn seconds_of(&self, name: &str) -> Vec<f32> {
        self.raised_at(name)
            .into_iter()
            .map(|at| self.frames[at].since_request)
            .collect()
    }
}

#[test]
#[ignore = "needs the converted first-person graphs and clips in the install"]
fn the_pod_exit_request_plays_exit_to_stand_once_and_the_leave_at_its_end_raises_camera_override_stop_once_after_either_registration_point()
 {
    let install = Install::open();

    let exit = pod_exit(&install);
    exit.report();

    assert!(
        exit.seated_states
            .iter()
            .any(|state| state == GRAPH_POD_SEAT_STATE),
        "{:?}",
        exit.seated_states
    );
    assert!(exit.frames.iter().any(|frame| frame.in_exit_state));
    let clip: Vec<(f32, f32)> = exit
        .frames
        .iter()
        .filter_map(|frame| frame.exit_clip)
        .collect();
    let (first_time, first_left) = clip[0];
    assert!(
        (first_time + first_left - exit.clip_seconds).abs() <= LENGTH_PRECISION_SECONDS,
        "{first_time} + {first_left}"
    );
    assert!(
        clip.windows(2).all(|pair| pair[1].0 >= pair[0].0),
        "the exit clip played more than once"
    );

    let leave = exit.leave();
    assert_eq!(exit.frames[leave].phase, FurniturePhase::Ended);
    let late = exit.frames[leave].since_request - exit.clip_seconds;
    assert!(
        (-DATA_PRECISION_SECONDS..=LEAVE_FRAMES_AT_MOST * FIXED_DT + DATA_PRECISION_SECONDS)
            .contains(&late),
        "left {late} s after the exit clip's length"
    );

    let blend_over = exit_blend_seconds(&install) + FIXED_DT;
    for registered in registration_seconds(&install) {
        let heard: Vec<usize> = exit
            .raised_at(GRAPH_DEACTIVATION_EVENT)
            .into_iter()
            .filter(|&at| exit.frames[at].since_request > registered)
            .collect();
        assert_eq!(heard, [leave + 1], "registered at {registered} s");
    }
    assert!(
        exit.raised_at(GRAPH_DEACTIVATION_EVENT)
            .iter()
            .all(|&at| exit.frames[at].since_request <= blend_over || at > leave),
        "raised between the blend's end and the leave"
    );

    let last = exit.frames.last().unwrap();
    assert_eq!(last.phase, FurniturePhase::Inactive);
    assert_eq!(exit.states_after, exit.unarmed_states);
}

#[test]
#[ignore = "needs the converted first-person graphs and clips in the install"]
fn the_pod_graphs_deactivate_modifier_is_active_at_the_leave_so_its_event_comes_in_the_next_step() {
    let install = Install::open();

    let exit = pod_exit(&install);
    exit.report();

    let leave = exit.leave();
    assert_eq!(
        exit.raised_at(GRAPH_DEACTIVATION_EVENT)
            .into_iter()
            .filter(|&at| at > leave)
            .collect::<Vec<_>>(),
        [leave + 1]
    );
}

#[test]
#[ignore = "needs the converted first-person graphs and clips in the install"]
fn leaving_restores_the_unarmed_graph_and_the_pipboy_works_again() {
    let install = Install::open();
    let mut visit = Visit::new(&install, CONSOLE_FURNITURE);
    let unarmed_states = state_names(&visit.sim);
    visit.play_until_ended(&VAULT_CONSOLE);
    assert_ne!(state_names(&visit.sim), unarmed_states);

    visit.sim.end_furniture_animation();
    visit.play(LEAVE_SECONDS);
    assert_eq!(visit.sim.player_furniture_phase(), FurniturePhase::Inactive);
    assert_eq!(state_names(&visit.sim), unarmed_states);

    visit.sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
    visit.play(LEAVE_SECONDS);
    assert_eq!(visit.sim.pipboy_presence(), PipBoyPresence::Up);
}

/// The first-person unit and the unit that holds the furniture graphs, opened together as the game does
/// (`anim/actor/first_person.rs:25-28` and `:192-195`).
const FIRST_PERSON_UNIT: &str = r"Actors\Character\_1stPerson";
const SHARED_UNIT: &str = r"Actors\Character";

/// The compiles timed per graph after the warm-up. Odd, so the median is one of the samples.
const COMPILE_REPETITIONS: usize = 31;

/// The furniture these tests measure, by the name the output line carries: the cryo pod
/// (`FurnitureBehavior`), the vault console and the Pip-Boy pickup (both `SingleAnimFurniture`).
const ROUTE_FURNITURE: [(&str, &str); 3] = [
    ("pod", POD_FURNITURE),
    ("console", CONSOLE_FURNITURE),
    ("pipboy", PICKUP_FURNITURE),
];

/// The behavior files of the first-person unit with the shared unit included, as the animator's
/// resolver holds them: the compile of a furniture graph resolves its references through them.
fn behavior_files_as_the_game_opens_them() -> BehaviorFiles {
    let assets = resolve_asset_root(
        &AssetRootEnv::from_process(),
        Path::new(env!("CARGO_MANIFEST_DIR")),
    )
    .expect("set OPENFO4_INSTALL_DIR to a converted installation");
    let mut files = BehaviorFiles::open(
        assets.to_str().expect("UTF-8 install path"),
        FIRST_PERSON_UNIT,
    )
    .expect("first-person behavior files");
    files
        .include_shared_behaviors(SHARED_UNIT)
        .expect("the shared behavior files that hold the furniture graphs");
    files
}

/// The wall time of the compile `entry_of` does of `file`: no character, no project, the animator's
/// skeleton and resolver. The compiled graph is dropped after the clock stops.
fn compile_time_of(
    graph: &str,
    file: &BehaviorFile,
    skeleton: &Skeleton,
    files: &mut BehaviorFiles,
) -> Duration {
    let started = Instant::now();
    let identity = files.identity(None, graph);
    let compiled = compile_with_identity(file, identity, None, None, skeleton, files);
    let elapsed = started.elapsed();
    black_box(compiled)
        .unwrap_or_else(|error| panic!("{graph}: the entry rule's compile fails: {error}"));
    elapsed
}

/// One parseable line: `key=value` fields separated by spaces, all times in whole microseconds.
fn compile_time_line(
    route: &str,
    graph: &str,
    warm_up: Duration,
    samples: &mut [Duration],
) -> String {
    samples.sort();
    let micros = |time: Duration| time.as_micros();
    let (min, max) = (samples[0], samples[samples.len() - 1]);
    format!(
        "compile_time route={route} graph={graph:?} n={} min_us={} median_us={} max_us={} spread_us={} warmup_us={}",
        samples.len(),
        micros(min),
        micros(samples[samples.len() / 2]),
        micros(max),
        micros(max.saturating_sub(min)),
        micros(warm_up),
    )
}

/// Reports, never asserts, the time of the graph compile the entry rule does at each furniture entry.
/// Run with `OPENFO4_INSTALL_DIR=<install> cargo test --lib real_install_the_entry_rule_compile_time -- --ignored --nocapture`.
#[test]
#[ignore = "needs the converted first-person graphs and clips in the install"]
fn real_install_the_entry_rule_compile_time_of_the_route_furniture_graphs() {
    let install = Install::open();
    let skeleton = install.skeleton();
    let mut files = behavior_files_as_the_game_opens_them();

    for (route, furniture) in ROUTE_FURNITURE {
        let graph = selected(&install, furniture).behavior_graph;
        let file: Arc<BehaviorFile> = files.behavior(None, &graph).unwrap_or_else(|| {
            panic!("{furniture}: the graph {graph} is not among the behavior files")
        });

        let warm_up = compile_time_of(&graph, &file, &skeleton, &mut files);
        let mut samples: Vec<Duration> = (0..COMPILE_REPETITIONS)
            .map(|_| compile_time_of(&graph, &file, &skeleton, &mut files))
            .collect();

        eprintln!(
            "{}",
            compile_time_line(route, &graph, warm_up, &mut samples)
        );
    }
}

/// Asks the pre-move check of each route furniture on the real graphs and clips, as
/// `ActivatedFurniture::seat_of` does once it has the seat: `SimWorld::furniture_entry` with the
/// furniture's keywords. Prints one line per furniture and fails when any is refused.
#[test]
#[ignore = "needs the converted first-person graphs and clips in the install"]
fn real_install_the_pre_move_check_admits_the_three_route_furniture() {
    let install = Install::open();
    let mut sim = spawned_at(animated_player(&install), SPAWN_AT);
    let mut refused = Vec::new();

    for (route, furniture) in ROUTE_FURNITURE {
        match sim.furniture_entry(&keywords_of(&install, furniture)) {
            Ok(entry) => eprintln!(
                "pre_move_check route={route} furniture={furniture:?} admitted=true event={:?} entered_clip={:?}",
                &*entry.event,
                entry.entered_clip.as_deref()
            ),
            Err(refusal) => {
                eprintln!(
                    "pre_move_check route={route} furniture={furniture:?} admitted=false refusal={:?}",
                    refusal.to_string()
                );
                refused.push(format!("{route} ({furniture}): {refusal}"));
            }
        }
    }

    assert!(
        refused.is_empty(),
        "the pre-move check refuses route furniture: {refused:?}"
    );
}

/// Every furniture base that carries the force keyword, one line each: its marker count, whether the
/// seating rule admits it and what the pre-move check says of its keywords on the real graphs and
/// clips. Reports the entries, never asserts them: a base whose entry does not derive is refused at
/// the seat with a warning. Fails only when the rule leaves out one of the three route bases. Run with
/// `OPENFO4_INSTALL_DIR=<install> cargo test --lib real_install_the_force_keyword_bases -- --ignored --nocapture`.
#[test]
#[ignore = "needs the converted first-person graphs and clips in the install"]
fn real_install_the_force_keyword_bases_with_their_marker_counts_and_entry_results() {
    let install = Install::open();
    let catalog = load_furniture_catalog(install.db()).expect("furniture catalog");
    let mut sim = spawned_at(animated_player(&install), SPAWN_AT);
    let mut bases: Vec<&FurnitureDefinition> = catalog
        .definitions()
        .filter(|definition| definition.seating != Err(NotBuilt::NoForceKeyword))
        .collect();
    bases.sort_by(|left, right| left.form_key.cmp(&right.form_key));

    for definition in &bases {
        let entry = match sim.furniture_entry(&definition.keywords) {
            Ok(entry) => format!(
                "entry=admitted event={:?} entered_clip={:?}",
                &*entry.event,
                entry.entered_clip.as_deref()
            ),
            Err(refusal) => format!("entry=refused refusal={:?}", refusal.to_string()),
        };
        eprintln!(
            "seating_base base={:?} editor_id={:?} markers={} seats={} {entry}",
            definition.form_key,
            definition.editor_id,
            definition.markers.len(),
            definition.seating.is_ok()
        );
    }
    eprintln!("seating_bases count={}", bases.len());

    let left_out: Vec<String> = ROUTE_FURNITURE
        .iter()
        .filter(|(_, furniture)| !catalog.seats_player(furniture))
        .map(|(route, furniture)| format!("{route} ({furniture})"))
        .collect();
    assert!(
        left_out.is_empty(),
        "the seating rule leaves out route furniture: {left_out:?}"
    );
}

#[test]
#[ignore = "needs the converted first-person graphs and clips in the install"]
fn the_pod_rows_seat_loops_the_dialogue_graphs_idle_on_the_first_person_skeleton() {
    let install = Install::open();
    let subgraph = selected(&install, POD_FURNITURE);
    assert_eq!(subgraph.ordinal, POD_ROW);
    let mut player = player_with(&install, &subgraph);
    let report = &player.swap_report;
    let unresolved_behaviors: Vec<_> = report
        .entries()
        .iter()
        .filter(|entry| matches!(entry.issue, Issue::UnresolvedBehavior { .. }))
        .map(ToString::to_string)
        .collect();
    assert!(unresolved_behaviors.is_empty(), "{unresolved_behaviors:?}");
    assert_eq!(unknown_bones(report), Vec::<String>::new());
    let unresolved = unresolved_clips(report);
    eprintln!("clips of the pod's graphs that resolve to nothing: {unresolved:?}");
    assert!(
        !unresolved
            .iter()
            .any(|animation| animation.starts_with(POD_SEAT_ANIMATION)),
        "{unresolved:?}"
    );

    let mut output = player.tick(&[], &[POD_ENTRY_EVENT]);
    let mut seconds = TICK_SECONDS;
    for check in SEAT_CHECKS_SECONDS {
        while seconds < check {
            output = player.tick(&[], &[]);
            seconds += TICK_SECONDS;
        }
        let clips = player.instance.active_clip_states();
        eprintln!(
            "after {seconds} s: states {:?}; clips {clips:?}",
            output.active_state_path
        );
        assert!(
            output
                .active_state_path
                .iter()
                .any(|state| &**state == GRAPH_POD_SEAT_STATE),
            "after {seconds} s: {:?}",
            output.active_state_path
        );
        assert!(
            clips.iter().any(|clip| {
                clip.name.as_deref() == Some(POD_SEAT_CLIP) && clip.single_play_left.is_none()
            }),
            "after {seconds} s: {clips:?}"
        );
    }
}
