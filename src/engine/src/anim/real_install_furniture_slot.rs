//! The player's furniture slot checked end to end against a converted installation: the furniture
//! catalog's keywords select the furniture graphs of the player's race, the real `PlayerAnimation`
//! plays their clips once through the swap slot, reports their end and gives the slot back. Run with
//! `OPENFO4_INSTALL_DIR=<install> cargo test --lib real_install_furniture_slot -- --ignored --nocapture`.

use super::actor::{ActorEvent, FurniturePhase, forces_first_person};
use super::real_install_furniture_activate::{
    DATA_PRECISION_SECONDS, FRAME_SECONDS, FurnitureClip, LENGTH_PRECISION_SECONDS, PIPBOY_PICKUP,
    VAULT_CONSOLE,
};
use super::real_install_self_animation::{Install, animated_player, state_names};
use super::subgraphs::{Perspective, Situation, Subgraph};
use crate::assets::furniture_catalog::load_furniture_catalog;
use crate::sim::pipboy::{PipBoyAction, PipBoyPresence};
use crate::sim::test_world::{SPAWN_AT, spawned_at};
use crate::sim::{FIXED_DT, SimCommand, SimWorld};

/// The furniture base forms the quest's route uses, and the rows of the player race's subgraph data
/// that its keywords select: the Pip-Boy pickup, the vault console and the cryo pod.
const PICKUP_FURNITURE: &str = "072E01:Fallout4.esm";
const CONSOLE_FURNITURE: &str = "050377:Fallout4.esm";
const POD_FURNITURE: &str = "02522D:Fallout4.esm";
const PICKUP_ROW: u32 = 2571;
const POD_ROW: u32 = 2572;
const CONSOLE_ROW: u32 = 2573;
const SINGLE_ANIMATION_GRAPH: &str = "singleanimfurniture";
const POD_GRAPH: &str = "furniturebehavior";
/// The clip name the single-animation furniture graph plays; the row's animation path replaces its
/// folder.
const ACTIVATE_CLIP: &str = r"Animations\Furniture\DoctorUseSyringe\Activate.hkt";

const SETTLE_SECONDS: f32 = 1.0;
const HOLD_SECONDS: f32 = 5.0;
const AFTER_END_SECONDS: f32 = 30.0;
const LEAVE_SECONDS: f32 = 3.0;

fn keywords_of(install: &Install, furniture: &str) -> Vec<String> {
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
fn each_pickup_annotation_fires_once_the_clamp_sound_too_and_no_name_follows_the_end() {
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
