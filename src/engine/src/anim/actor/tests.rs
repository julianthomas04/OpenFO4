//! The animator against small graphs that speak the first-person interface: an unarmed graph, a
//! weapon graph and a Pip-Boy graph swapped into a root graph's swap node.

use glam::Vec3;
use serde_json::{Value as Json, json};

use super::LocomotionSignals;
use super::first_person::FIRST_PERSON_BINDINGS;
use super::{ActorAnimator, ActorCommand, ActorEvent, AnimatorAssets, AnimatorError, FootMark};
use crate::anim::behavior::tests::{
    Graph, REST_X, TestBehaviors, TestClips, clip_on, compiled, marker, transition,
    transition_with, trigger,
};
use crate::anim::behavior::{BoundClip, ClipSource};
use crate::anim::clip::{Clip, Cycle, Interpolation, Keys, NodeTrack};
use crate::anim::root_motion::RootMotion;
use crate::anim::subgraphs::{PathClipSource, Perspective, Role, Subgraph, SubgraphSelector};

mod furniture;
pub(crate) mod furniture_entry;

const DT: f32 = 1.0 / 60.0;
/// The longest a test waits for the graph to reach a state; every clip of the fixtures ends well
/// within it, so reaching it means the state is never reached.
const MAX_WAIT_SECONDS: f32 = 30.0;
const UNARMED: &str = r"Behaviors\Unarmed.hkx";
const GUN: &str = r"Behaviors\Gun.hkx";
const PIPBOY: &str = r"Behaviors\Pipboy.hkx";
const FURNITURE: &str = r"Behaviors\Furniture.hkx";

/// `Arm` x of each state's clip, so the pose tells which state plays.
const UNARMED_IDLE: f32 = 1.0;
const UNARMED_RUN: f32 = 2.0;
const GUN_EQUIP: f32 = 3.0;
const GUN_READY: f32 = 4.0;
const GUN_UNEQUIP: f32 = 5.0;
const PIPBOY_IDLE: f32 = 6.0;
const PIPBOY_UP: f32 = 7.0;
const PIPBOY_DOWN: f32 = 8.0;
const GUN_EQUIP_FAST: f32 = 9.0;
const FURNITURE_POSE: f32 = 10.0;
const FURNITURE_SEAT_POSE: f32 = 11.0;
const FURNITURE_EXIT_POSE: f32 = 12.0;
pub(crate) const FURNITURE_EXIT_SECONDS: f32 = 1.0;

/// The length of the furniture clip, and the seconds the furniture graph blends in over.
pub(crate) const FURNITURE_SECONDS: f32 = 1.0;
const FURNITURE_ENTRY_SECONDS: f32 = 0.5;
/// When the furniture clip raises its mid-clip graph event and annotation, in the same frame.
const FURNITURE_MIDPOINT: f32 = 0.5;

struct Clips(TestClips);

impl PathClipSource for Clips {
    fn clip(&mut self, raw_animation_name: &str, _anim_paths: &[String]) -> Option<BoundClip> {
        self.0.clip(raw_animation_name)
    }
}

fn arm_clip(name: &str, duration: f32, x: f32, markers: &[(f32, &str)]) -> Clip {
    let markers = markers
        .iter()
        .map(|&(time, text)| marker(time, text))
        .collect();
    clip_on(name, duration, &[("Arm", x)], markers)
}

fn held_track(joint: &str, translation: Vec3) -> NodeTrack {
    NodeTrack {
        node_name: joint.to_owned(),
        translation: Some(
            Keys::new(vec![0.0, 1.0], vec![translation; 2], Interpolation::Linear).unwrap(),
        ),
        rotation: None,
        scale: None,
    }
}

/// The unarmed idle: `Root` moved to (7, 3, 9), horizontally and up, and `Arm` at its idle x.
fn unarmed_idle_clip() -> Clip {
    let tracks = vec![
        held_track("Root", Vec3::new(7.0, 3.0, 9.0)),
        held_track("Arm", Vec3::new(UNARMED_IDLE, 0.0, 0.0)),
    ];
    Clip::new("UnarmedIdle".to_owned(), 1.0, Cycle::Loop, tracks, vec![]).unwrap()
}

/// How far the furniture clip's root motion table moves the body by its end, as (x, up, z).
pub(crate) const FURNITURE_TABLE_X: f32 = 2.0;
pub(crate) const FURNITURE_TABLE_UP: f32 = 0.5;
pub(crate) const FURNITURE_TABLE_Z: f32 = -3.0;

/// The furniture clip, annotated at its very start as the real ones are, and carrying a root motion
/// table that moves the body in a straight line over its whole length.
fn furniture_clip() -> Clip {
    furniture_clip_lasting(FURNITURE_SECONDS)
}

/// [`furniture_clip`] with a length of `seconds`.
fn furniture_clip_lasting(seconds: f32) -> Clip {
    furniture_clip_moving_by(
        seconds,
        RootMotion::new(
            seconds,
            &[
                0.0,
                0.0,
                0.0,
                0.0,
                FURNITURE_TABLE_X,
                FURNITURE_TABLE_UP,
                FURNITURE_TABLE_Z,
                0.0,
            ],
        )
        .unwrap(),
    )
}

/// The furniture clip of `seconds`, annotated as the real ones are, moving the body by `table`.
fn furniture_clip_moving_by(seconds: f32, table: RootMotion) -> Clip {
    arm_clip(
        "Furniture",
        seconds,
        FURNITURE_POSE,
        &[
            (0.00001, "CullBone.PipboyBone"),
            (FURNITURE_MIDPOINT, "pipboyIdleRoot"),
            (0.9, "ReevaluateGraphState"),
        ],
    )
    .with_root_motion(Some(table))
}

/// How long the body moves slowly in [`two_speed_table`]: the first half of the furniture clip.
pub(crate) const TWO_SPEED_TABLE_SLOW_SECONDS: f32 = FURNITURE_SECONDS / 2.0;

/// A table over the whole furniture clip that moves the body along x only: slowly (1 engine unit
/// per quarter of the clip) through the first half, quickly (12 per quarter) through the second.
pub(crate) fn two_speed_table() -> RootMotion {
    const X: [f32; 5] = [0.0, 1.0, 2.0, 14.0, 26.0];
    let step = FURNITURE_SECONDS / (X.len() - 1) as f32;
    let samples: Vec<f32> = X.iter().flat_map(|&x| [x, 0.0, 0.0, 0.0]).collect();
    RootMotion::new(step, &samples).unwrap()
}

/// An animator whose furniture graph plays its clip once, moving the body by [`two_speed_table`],
/// for tests of its callers.
pub(crate) fn two_speed_test_animator() -> ActorAnimator {
    let behaviors = TestBehaviors::default()
        .with(UNARMED, unarmed_graph(None))
        .with(FURNITURE, furniture_graph("singlePlay"));
    actor_playing(
        &[Role::Mt, Role::Furniture],
        behaviors,
        1,
        clips_with_furniture(furniture_clip_moving_by(
            FURNITURE_SECONDS,
            two_speed_table(),
        )),
    )
    .unwrap()
    .animator
}

fn clips() -> Clips {
    clips_with_furniture(furniture_clip())
}

fn clips_with_furniture(furniture: Clip) -> Clips {
    clips_with(
        furniture,
        arm_clip("Exit", FURNITURE_EXIT_SECONDS, FURNITURE_EXIT_POSE, &[]),
    )
}

fn clips_with(furniture: Clip, exit: Clip) -> Clips {
    Clips(
        TestClips::default()
            .with("UnarmedIdle.hkt", unarmed_idle_clip())
            .with(
                "UnarmedRun.hkt",
                arm_clip(
                    "UnarmedRun",
                    1.0,
                    UNARMED_RUN,
                    &[
                        (0.25, "FootLeft"),
                        (0.5, "SoundPlay.Step"),
                        (0.75, "FootRight"),
                    ],
                ),
            )
            .with(
                "GunEquip.hkt",
                arm_clip("GunEquip", 0.5, GUN_EQUIP, &[(0.00001, "EquipStart")]),
            )
            .with(
                "GunEquipFast.hkt",
                arm_clip("GunEquipFast", 0.4, GUN_EQUIP_FAST, &[]),
            )
            .with("GunReady.hkt", arm_clip("GunReady", 1.0, GUN_READY, &[]))
            .with(
                "GunUnequip.hkt",
                arm_clip("GunUnequip", 0.5, GUN_UNEQUIP, &[]),
            )
            .with("Furniture.hkt", furniture)
            .with("Seat.hkt", arm_clip("Seat", 1.0, FURNITURE_SEAT_POSE, &[]))
            .with("Exit.hkt", exit)
            .with("PipIdle.hkt", arm_clip("PipIdle", 1.0, PIPBOY_IDLE, &[]))
            .with("PipUp.hkt", arm_clip("PipUp", 0.3, PIPBOY_UP, &[]))
            .with(
                "PipDown.hkt",
                arm_clip(
                    "PipDown",
                    0.3,
                    PIPBOY_DOWN,
                    &[(0.2, "ReevaluateGraphState")],
                )
                .with_root_motion(Some(
                    RootMotion::new(0.3, &[0.0, 0.0, 0.0, 0.0, 5.0, 0.0, 7.0, 0.0]).unwrap(),
                )),
            ),
    )
}

/// Declares the draw handover variable first, as the real root graph does, so its initial value
/// is the root's.
fn root_graph() -> crate::anim::behavior::format::BehaviorFile {
    let mut graph = Graph::new("Behaviors/Root.hkx");
    graph.variable("iSyncWeaponDrawState", "int32", json!(0));
    let swap = graph.node("BSBehaviorGraphSwapGenerator", Some("Swap"), json!({}));
    graph.file(swap)
}

/// Seconds of the root transitions the entry events take in [`entered_root`], as in the
/// first-person graphs: `weapEquip` in `GunBehavior`, `g_archetypeBaseStateStart` in `MTBehavior`.
const WEAPON_ENTRY_SECONDS: f32 = 0.2;
const UNARMED_ENTRY_SECONDS: f32 = 0.5;

/// The zero-duration entry event of the furniture test graphs.
pub(crate) const FURNITURE_START_AT_ONCE: &str = "enterTheFixtureAtOnce";
const ENTRY_WILDCARD_FLAGS: [&str; 2] = [
    "isGlobalWildcard",
    "allowSelfTransitionByTransitionFromAnyState",
];

/// An entry wildcard into state 0 that blends over `seconds`; both flags, as the real graphs
/// carry them.
fn flagged_entry_wildcard(graph: &mut Graph, event: i32, seconds: f32) -> Json {
    let effect = graph.self_transition_effect(seconds, "smooth", "default", "blend");
    transition_with(event, 0, None, Some(effect), &ENTRY_WILDCARD_FLAGS)
}

/// With `entry_seconds`, puts `generator` in the one state of a root machine that `event` enters
/// again from itself with a smooth blend over that time, as the first-person graphs' roots do.
fn entered_root(graph: &mut Graph, generator: i32, event: i32, entry_seconds: Option<f32>) -> i32 {
    let Some(seconds) = entry_seconds else {
        return generator;
    };
    let wildcard = flagged_entry_wildcard(graph, event, seconds);
    let state = graph.state("Entered", 0, generator, vec![]);
    graph.machine("EntryRoot", &[state], 0, vec![wildcard])
}

/// The root of a furniture graph: `generator` in one state that `blending_event` enters again over
/// `FURNITURE_ENTRY_SECONDS` and `instant_event` enters again at once.
fn furniture_entered_root(
    graph: &mut Graph,
    generator: i32,
    blending_event: i32,
    instant_event: i32,
) -> i32 {
    let blending = flagged_entry_wildcard(graph, blending_event, FURNITURE_ENTRY_SECONDS);
    let at_once = flagged_entry_wildcard(graph, instant_event, 0.0);
    let state = graph.state("Entered", 0, generator, vec![]);
    graph.machine("EntryRoot", &[state], 0, vec![blending, at_once])
}

/// Idle and Run with foot marks, and a Jump state that `jumpStart` enters; numeric variables of
/// several types that the bindings write; the turn the bindings write into `fControllerXRaw` damped
/// into `TurnDeltaSmoothedDamped` with the gains of the 10mm graph's look damper; the pitch they
/// write into `fControllerYRaw`. See [`entered_root`] for `entry_seconds`.
fn unarmed_graph(entry_seconds: Option<f32>) -> crate::anim::behavior::format::BehaviorFile {
    let mut graph = Graph::new("Behaviors/Unarmed.hkx");
    let start = graph.event("moveStart");
    let stop = graph.event("moveStop");
    let base = graph.event("g_archetypeBaseStateStart");
    let jump = graph.event("jumpStart");
    graph.variable("FirstPersonSpeedSmoothed", "real", json!(0.0));
    graph.variable("IsSprinting", "bool", json!(false));
    graph.variable("iSyncSprintState", "int8", json!(0));
    graph.variable("iIsInSneak", "int32", json!(0));
    let turn = graph.variable("fControllerXRaw", "real", json!(0.0));
    let damped_turn = graph.variable("TurnDeltaSmoothedDamped", "real", json!(0.0));
    graph.variable("fControllerYRaw", "real", json!(0.0));
    let damping = graph.node(
        "hkbDampingModifier",
        Some("LookDamping"),
        json!({ "enable": true, "kP": 0.1, "kI": 0.005, "kD": -0.01, "enableScalarDamping": true, "enableVectorDamping": false, "rawValue": 0.0, "rawVector": [0, 0, 0, 0] }),
    );
    graph.bind(damping, "rawValue", turn);
    graph.bind(damping, "dampedValue", damped_turn);
    let idle_clip = graph.clip("Idle", "UnarmedIdle.hkt", "looping");
    let run_clip = graph.clip("Run", "UnarmedRun.hkt", "looping");
    let jump_clip = graph.clip("Jump", "UnarmedIdle.hkt", "looping");
    let idle = graph.state(
        "Idle",
        0,
        idle_clip,
        vec![transition(start, 1), transition(jump, 2)],
    );
    let run = graph.state(
        "Run",
        1,
        run_clip,
        vec![transition(stop, 0), transition(jump, 2)],
    );
    let jumping = graph.state("Jump", 2, jump_clip, vec![]);
    let machine = graph.machine("Unarmed", &[idle, run, jumping], 0, vec![]);
    let modified = graph.modifier_generator(damping, machine);
    let root = entered_root(&mut graph, modified, base, entry_seconds);
    graph.file(root)
}

/// How the weapon graph's draws reach its ready state.
#[derive(Clone, Copy)]
enum WeaponDraws {
    /// As the real gun graph: both draws raise `weaponDraw` as the weapon reaches the hand and
    /// again as they enter the ready state.
    Gun,
    /// As the real melee graph: only the ready state raises `weaponDraw`, as it is entered.
    Melee,
    /// The normal draw never reaches the ready state and raises nothing.
    NeverReady,
}

/// Starts in the state `iSyncWeaponDrawState` names: 0 plays the fast draw (then ready; the
/// variable's initial value, which a graph swapped in without anyone writing it starts in), 1
/// draws (then ready), 2 is ready at once. Only the ready state takes `unEquip`, which sheathes:
/// `weaponSheathe`, then `g_archetypeBaseStateStart`. See [`entered_root`] for `entry_seconds`.
fn gun_graph(
    draws: WeaponDraws,
    entry_seconds: Option<f32>,
) -> crate::anim::behavior::format::BehaviorFile {
    let mut graph = Graph::new("Behaviors/Gun.hkx");
    let draw = graph.event("weaponDraw");
    let equip_event = graph.event("weapEquip");
    let unequip = graph.event("unEquip");
    let sheathe = graph.event("weaponSheathe");
    let base = graph.event("g_archetypeBaseStateStart");
    let ready_now = graph.event("toReady");
    let sync = graph.variable("iSyncWeaponDrawState", "int32", json!(0));
    let (draw_triggers, fast_triggers) = match draws {
        WeaponDraws::Gun => (
            vec![
                trigger(0.1, draw, false),
                trigger(0.3, draw, false),
                trigger(0.4, ready_now, false),
            ],
            vec![
                trigger(0.1, draw, false),
                trigger(0.3, draw, false),
                trigger(0.3, ready_now, false),
            ],
        ),
        WeaponDraws::Melee => (
            vec![trigger(0.4, ready_now, false)],
            vec![trigger(0.05, ready_now, false)],
        ),
        WeaponDraws::NeverReady => (vec![], vec![trigger(0.3, ready_now, false)]),
    };
    let fast_clip =
        graph.clip_with_triggers("EquipFast", "GunEquipFast.hkt", "singlePlay", fast_triggers);
    let equip_clip = graph.clip_with_triggers("Equip", "GunEquip.hkt", "singlePlay", draw_triggers);
    let ready_clip = graph.clip("Ready", "GunReady.hkt", "looping");
    let unequip_clip = graph.clip_with_triggers(
        "Unequip",
        "GunUnequip.hkt",
        "singlePlay",
        vec![trigger(0.1, sheathe, false), trigger(0.4, base, false)],
    );
    let fast = graph.state("EquipFast", 0, fast_clip, vec![transition(ready_now, 2)]);
    let equip = graph.state("Equip", 1, equip_clip, vec![transition(ready_now, 2)]);
    let ready = graph.state("Ready", 2, ready_clip, vec![transition(unequip, 3)]);
    if matches!(draws, WeaponDraws::Melee) {
        graph.notify_on_enter(ready, draw);
    }
    let unequipping = graph.state("Unequip", 3, unequip_clip, vec![]);
    let machine = graph.machine("Gun", &[fast, equip, ready, unequipping], 1, vec![]);
    graph.bind(machine, "startStateId", sync);
    let root = entered_root(&mut graph, machine, equip_event, entry_seconds);
    graph.file(root)
}

/// Idle until `g_pipboyOpen` raises it from any state. Like the real graph, it handles
/// `pipboyClose` only once the raise clip ended into the held state, and drops it before:
/// `pipboyOpened` comes with the end of the raise, `pipboyClose` lowers it, annotating
/// `ReevaluateGraphState` before the end.
fn pipboy_graph() -> crate::anim::behavior::format::BehaviorFile {
    let mut graph = Graph::new("Behaviors/Pipboy.hkx");
    let open = graph.event("g_pipboyOpen");
    let opened = graph.event("pipboyOpened");
    let close = graph.event("pipboyClose");
    let next = graph.event("_next");
    let idle_clip = graph.clip("Idle", "PipIdle.hkt", "looping");
    let up_clip = graph.clip_with_triggers(
        "Up",
        "PipUp.hkt",
        "singlePlay",
        vec![trigger(0.0, opened, true), trigger(0.0, next, true)],
    );
    let held_clip = graph.clip("Held", "PipUp.hkt", "looping");
    let down_clip = graph.clip("Down", "PipDown.hkt", "singlePlay");
    let idle = graph.state("Root", 0, idle_clip, vec![]);
    let up = graph.state("Up", 1, up_clip, vec![transition(next, 3)]);
    let down = graph.state("Down", 2, down_clip, vec![]);
    let held = graph.state("Held", 3, held_clip, vec![transition(close, 2)]);
    let machine = graph.machine(
        "Pipboy",
        &[idle, up, down, held],
        0,
        vec![transition(open, 1)],
    );
    graph.file(machine)
}

/// The blending entry event of the test furniture graphs.
pub(crate) const FURNITURE_START: &str = "activateStartFromStand";

/// As the real furniture graph: one state playing its clip once, which a blending and an instant
/// entry event enter again from itself. `mode` is the clip's playback mode.
fn furniture_graph(mode: &str) -> crate::anim::behavior::format::BehaviorFile {
    furniture_graph_entered_on(mode, FURNITURE_START, FURNITURE_START_AT_ONCE)
}

/// The event that takes [`seat_and_exit_graph`] from its seat to its exit.
pub(crate) const FURNITURE_EXIT_REQUEST: &str = "standStart";
/// The event [`seat_and_exit_graph`] raises as it is deactivated, as the cryo pod's furniture
/// graph raises `CameraOverrideStop`.
pub(crate) const FURNITURE_DEACTIVATION_EVENT: &str = "SeatDeactivated";

/// As the cryo pod's furniture graph: the start event enters a looping seat, the exit request
/// goes from it to an exit clip played in `exit_mode`, and a modifier raises an event on
/// deactivation. "singlePlay" ends; "looping" never does.
fn seat_and_exit_graph_with(exit_mode: &str) -> crate::anim::behavior::format::BehaviorFile {
    let mut graph = Graph::new("Behaviors/Furniture.hkx");
    let start = graph.event(FURNITURE_START);
    let at_once = graph.event(FURNITURE_START_AT_ONCE);
    let exit = graph.event(FURNITURE_EXIT_REQUEST);
    let deactivated = graph.event(FURNITURE_DEACTIVATION_EVENT);
    let seat_clip = graph.clip("Seat", "Seat.hkt", "looping");
    let exit_clip = graph.clip("Exit", "Exit.hkt", exit_mode);
    let seat = graph.state("Seat", 0, seat_clip, vec![transition(exit, 1)]);
    let leaving = graph.state("Exit", 1, exit_clip, vec![]);
    let machine = graph.machine("Seated", &[seat, leaving], 0, vec![]);
    let on_deactivate = graph.node(
        "BSEventOnDeactivateModifier",
        Some("OnDeactivate"),
        json!({ "enable": true, "event": { "id": deactivated, "payload": null } }),
    );
    let modified = graph.modifier_generator(on_deactivate, machine);
    let root = furniture_entered_root(&mut graph, modified, start, at_once);
    graph.file(root)
}

fn seat_and_exit_graph() -> crate::anim::behavior::format::BehaviorFile {
    seat_and_exit_graph_with("singlePlay")
}

fn actor_with_furniture_graph(furniture: crate::anim::behavior::format::BehaviorFile) -> Actor {
    let behaviors = TestBehaviors::default()
        .with(UNARMED, unarmed_graph(None))
        .with(FURNITURE, furniture);
    actor_of(&[Role::Mt, Role::Furniture], behaviors).unwrap()
}

/// An actor whose furniture graph plays a clip of `seconds` once.
fn actor_whose_furniture_clip_lasts(seconds: f32) -> Actor {
    let behaviors = TestBehaviors::default()
        .with(UNARMED, unarmed_graph(None))
        .with(FURNITURE, furniture_graph("singlePlay"));
    actor_playing(
        &[Role::Mt, Role::Furniture],
        behaviors,
        1,
        clips_with_furniture(furniture_clip_lasting(seconds)),
    )
    .unwrap()
}

fn seat_actor() -> Actor {
    actor_with_furniture_graph(seat_and_exit_graph())
}

/// An animator whose furniture graph seats in a loop until [`FURNITURE_EXIT_REQUEST`], for tests
/// of its callers.
pub(crate) fn seat_test_animator() -> ActorAnimator {
    seat_actor().animator
}

/// [`seat_test_animator`] whose exit clip carries the root motion table of [`furniture_clip`]
/// over its own length: the table moves a seated player only once the exit is requested.
pub(crate) fn seat_with_a_moving_exit_test_animator() -> ActorAnimator {
    let exit =
        arm_clip("Exit", FURNITURE_EXIT_SECONDS, FURNITURE_EXIT_POSE, &[]).with_root_motion(Some(
            RootMotion::new(
                FURNITURE_EXIT_SECONDS,
                &[
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    FURNITURE_TABLE_X,
                    FURNITURE_TABLE_UP,
                    FURNITURE_TABLE_Z,
                    0.0,
                ],
            )
            .unwrap(),
        ));
    let behaviors = TestBehaviors::default()
        .with(UNARMED, unarmed_graph(None))
        .with(FURNITURE, seat_and_exit_graph());
    actor_playing(
        &[Role::Mt, Role::Furniture],
        behaviors,
        1,
        clips_with(furniture_clip(), exit),
    )
    .unwrap()
    .animator
}

const CHIME_ENTRY: &str = "chimeEnter";
/// The length of the clip [`chime_furniture_graph`] plays.
pub(crate) const CHIME_SECONDS: f32 = 1.0;

/// The least the furniture entry rule admits: one state that a wildcard with both flags enters
/// again at once, playing a single-play clip. With `graph_event` the clip also raises that event
/// at that clip time.
fn chime_furniture_graph(
    graph_event: Option<(&str, f32)>,
) -> crate::anim::behavior::format::BehaviorFile {
    let mut graph = Graph::new("Behaviors/Chime.hkx");
    let enter = graph.event(CHIME_ENTRY);
    let clip = match graph_event {
        Some((event, time)) => {
            let event = graph.event(event);
            let triggers = vec![trigger(time, event, false)];
            graph.clip_with_triggers("Chime", "Chime.hkt", "singlePlay", triggers)
        }
        None => graph.clip("Chime", "Chime.hkt", "singlePlay"),
    };
    let wildcard = flagged_entry_wildcard(&mut graph, enter, 0.0);
    let state = graph.state("Chiming", 0, clip, vec![]);
    let root = graph.machine("ChimeRoot", &[state], 0, vec![wildcard]);
    graph.file(root)
}

/// An animator whose furniture graph plays one clip of [`CHIME_SECONDS`] once, carrying these
/// annotations (clip time, text) and nothing else.
pub(crate) fn chime_animator_raising(annotations: &[(f32, &str)]) -> ActorAnimator {
    chime_animator(chime_furniture_graph(None), annotations)
}

/// [`chime_animator_raising`] with one annotation, `text` at `seconds_in`, whose graph also raises
/// a graph event of that name at the same clip time.
pub(crate) fn chime_animator_raising_with_event(text: &str, seconds_in: f32) -> ActorAnimator {
    chime_animator(
        chime_furniture_graph(Some((text, seconds_in))),
        &[(seconds_in, text)],
    )
}

fn chime_animator(
    furniture: crate::anim::behavior::format::BehaviorFile,
    annotations: &[(f32, &str)],
) -> ActorAnimator {
    let behaviors = TestBehaviors::default()
        .with(UNARMED, unarmed_graph(None))
        .with(FURNITURE, furniture);
    let Clips(base) = clips();
    let clip = arm_clip("Chime", CHIME_SECONDS, FURNITURE_POSE, annotations);
    actor_playing(
        &[Role::Mt, Role::Furniture],
        behaviors,
        1,
        Clips(base.with("Chime.hkt", clip)),
    )
    .unwrap()
    .animator
}

/// A seat whose exit state loops: the exit request is taken, nothing ends.
pub(crate) fn looping_exit_test_animator() -> ActorAnimator {
    actor_with_furniture_graph(seat_and_exit_graph_with("looping")).animator
}

/// A furniture graph the entry rule refuses (looping, no exit): the swap fails.
pub(crate) fn refused_furniture_test_animator() -> ActorAnimator {
    actor_with_furniture_graph(furniture_graph("looping")).animator
}

/// [`furniture_graph`] whose entry transitions take `blending` and `at_once` instead.
fn furniture_graph_entered_on(
    mode: &str,
    blending: &str,
    at_once: &str,
) -> crate::anim::behavior::format::BehaviorFile {
    let mut graph = Graph::new("Behaviors/Furniture.hkx");
    let blending = graph.event(blending);
    let at_once = graph.event(at_once);
    let no_perspective_switch = graph.event("idleChairSittingNoPerspectiveSwitch");
    let get_up = graph.event("idleChairGetUp");
    let clip = graph.clip_with_triggers(
        "Furniture",
        "Furniture.hkt",
        mode,
        vec![
            trigger(FURNITURE_MIDPOINT, no_perspective_switch, false),
            trigger(0.95, get_up, false),
        ],
    );
    let root = furniture_entered_root(&mut graph, clip, blending, at_once);
    graph.file(root)
}

fn subgraph(ordinal: u32, role: Role, graph: &str) -> Subgraph {
    Subgraph {
        ordinal,
        role,
        perspective: Perspective::First,
        behavior_graph: graph.to_owned(),
        actor_keywords: Vec::new(),
        target_keywords: Vec::new(),
        anim_paths: Vec::new(),
    }
}

/// A selector that finds the test graph of each of `roles`, and nothing else.
fn selector_of(roles: &[Role]) -> SubgraphSelector {
    let subgraphs = roles
        .iter()
        .enumerate()
        .map(|(ordinal, &role)| {
            let graph = match role {
                Role::Weapon => GUN,
                Role::Pipboy => PIPBOY,
                Role::Furniture => FURNITURE,
                _ => UNARMED,
            };
            subgraph(ordinal as u32, role, graph)
        })
        .collect();
    SubgraphSelector::new(subgraphs)
}

struct Actor {
    animator: ActorAnimator,
    events: Vec<ActorEvent>,
}

fn actor_with(roles: &[Role], draws: WeaponDraws) -> Result<Actor, AnimatorError> {
    let behaviors = TestBehaviors::default()
        .with(UNARMED, unarmed_graph(None))
        .with(GUN, gun_graph(draws, None))
        .with(PIPBOY, pipboy_graph())
        .with(FURNITURE, furniture_graph("singlePlay"));
    actor_of(roles, behaviors)
}

/// An actor whose unarmed and weapon graphs are entered by their entry events' root transitions.
fn actor_entered_by_transitions() -> Actor {
    let behaviors = TestBehaviors::default()
        .with(UNARMED, unarmed_graph(Some(UNARMED_ENTRY_SECONDS)))
        .with(GUN, gun_graph(WeaponDraws::Gun, Some(WEAPON_ENTRY_SECONDS)))
        .with(PIPBOY, pipboy_graph());
    actor_of(&[Role::Mt, Role::Weapon, Role::Pipboy], behaviors).unwrap()
}

fn actor_of(roles: &[Role], behaviors: TestBehaviors) -> Result<Actor, AnimatorError> {
    actor_seeded(roles, behaviors, 1)
}

fn actor_seeded(
    roles: &[Role],
    behaviors: TestBehaviors,
    seed: u64,
) -> Result<Actor, AnimatorError> {
    actor_playing(roles, behaviors, seed, clips())
}

fn actor_playing(
    roles: &[Role],
    behaviors: TestBehaviors,
    seed: u64,
    clips: Clips,
) -> Result<Actor, AnimatorError> {
    let animator = ActorAnimator::new(
        compiled(&root_graph(), &mut TestBehaviors::default()),
        AnimatorAssets {
            seed,
            selector: selector_of(roles),
            perspective: Perspective::First,
            actor_keywords: Vec::new(),
            behaviors: Box::new(behaviors),
            clips: Box::new(clips),
        },
        FIRST_PERSON_BINDINGS,
    )?;
    Ok(Actor {
        animator,
        events: Vec::new(),
    })
}

fn actor() -> Actor {
    actor_with(
        &[Role::Mt, Role::Weapon, Role::Pipboy, Role::Furniture],
        WeaponDraws::Gun,
    )
    .unwrap()
}

/// An animator of these test graphs (unarmed, weapon and Pip-Boy subgraphs), for tests of its
/// callers.
pub(crate) fn test_animator() -> ActorAnimator {
    actor().animator
}

impl Actor {
    /// Ticks for `seconds` with `commands` given on the first tick; returns the events.
    fn run(
        &mut self,
        seconds: f32,
        signals: LocomotionSignals,
        commands: &[ActorCommand],
    ) -> Vec<ActorEvent> {
        let ticks = (seconds / DT).round() as usize;
        let start = self.events.len();
        for tick in 0..ticks {
            let commands = if tick == 0 { commands } else { &[] };
            self.animator
                .tick(DT, &signals, commands, &mut self.events)
                .unwrap();
        }
        self.events[start..].to_vec()
    }

    fn idle(&mut self, seconds: f32, commands: &[ActorCommand]) -> Vec<ActorEvent> {
        self.run(seconds, standing(), commands)
    }

    fn arm_x(&self) -> f32 {
        self.animator.current_pose()[1].translation.x
    }

    /// Idles one tick at a time until `done` holds (checked before the first tick and after
    /// each); fails naming `what` once `MAX_WAIT_SECONDS` have passed without it.
    fn idle_until(&mut self, what: &str, mut done: impl FnMut(&Self) -> bool) {
        let ticks = (MAX_WAIT_SECONDS / DT) as u32;
        for _ in 0..ticks {
            if done(self) {
                return;
            }
            self.idle(DT, &[]);
        }
        assert!(
            done(self),
            "gave up waiting {MAX_WAIT_SECONDS} s for {what}"
        );
    }
}

/// The pose shows the state whose clip holds `Arm` at `x`.
fn assert_arm(actor: &Actor, x: f32) {
    assert!(
        (actor.arm_x() - x).abs() < 1e-5,
        "arm at {} vs {x}",
        actor.arm_x()
    );
}

fn standing() -> LocomotionSignals {
    LocomotionSignals {
        grounded: true,
        ..LocomotionSignals::default()
    }
}

fn running() -> LocomotionSignals {
    LocomotionSignals {
        speed: 30.0,
        ..standing()
    }
}

fn equip() -> ActorCommand {
    ActorCommand::Equip {
        keywords: Vec::new(),
    }
}

fn count(events: &[ActorEvent], wanted: &ActorEvent) -> usize {
    events.iter().filter(|event| *event == wanted).count()
}

#[test]
fn an_actor_starts_unarmed_and_running_plays_the_foot_marks_and_sounds_of_the_run() {
    let mut actor = actor();
    actor.idle(0.1, &[]);
    assert_arm(&actor, UNARMED_IDLE);

    let events = actor.run(2.0, running(), &[]);
    assert_arm(&actor, UNARMED_RUN);
    assert_eq!(count(&events, &ActorEvent::Foot(FootMark::Left)), 2);
    assert_eq!(count(&events, &ActorEvent::Foot(FootMark::Right)), 2);
    assert_eq!(count(&events, &ActorEvent::Sound("Step".to_owned())), 2);
}

#[test]
fn writes_reach_variables_of_every_numeric_type_the_graph_declares() {
    let mut actor = actor();
    let sneaking_sprint = LocomotionSignals {
        sprinting: true,
        sneaking: true,
        ..running()
    };
    actor.run(0.5, sneaking_sprint, &[]);
    assert_arm(&actor, UNARMED_RUN);
}

#[test]
fn non_finite_signals_and_time_steps_are_dropped_without_stopping_the_actor() {
    let mut actor = actor();
    actor.idle(0.1, &[]);
    let broken = LocomotionSignals {
        speed: f32::INFINITY,
        turn_rate: f32::NAN,
        turn_input: f32::INFINITY,
        pitch_input: f32::NEG_INFINITY,
        ..standing()
    };
    for dt in [DT, 0.0, f32::NAN] {
        actor
            .animator
            .tick(dt, &broken, &[], &mut actor.events)
            .unwrap();
    }
    assert_arm(&actor, UNARMED_IDLE);

    let events = actor.run(2.0, running(), &[]);
    assert_arm(&actor, UNARMED_RUN);
    assert_eq!(count(&events, &ActorEvent::Foot(FootMark::Left)), 2);
}

/// The pose never carries horizontal root motion, whatever the clip's own root joint does: the
/// actor's collision body leads. A furniture clip's table moves the body outside the pose (see
/// `the_furniture_clip_moves_the_actor_by_its_table_only_while_the_furniture_holds_the_slot`).
#[test]
fn the_pose_keeps_the_horizontal_rest_of_its_root_joint_and_animates_it_vertically() {
    let mut actor = actor();
    actor.idle(0.1, &[]);
    let root = actor.animator.current_pose()[0].translation;
    assert!(
        root.abs_diff_eq(Vec3::new(REST_X, 3.0, 0.0), 1e-5),
        "{root}"
    );
}

#[test]
fn an_equipped_weapon_is_drawn_by_its_graph_and_sheathed_back_to_unarmed() {
    let mut actor = actor();
    actor.idle(0.1, &[]);

    let drawing = actor.idle(0.05, &[equip()]);
    assert_eq!(drawing, [ActorEvent::DrawStarted]);
    assert_arm(&actor, GUN_EQUIP);
    let drawn = actor.idle(1.0, &[]);
    assert_eq!(drawn, [ActorEvent::WeaponShown, ActorEvent::EquipComplete]);
    assert_arm(&actor, GUN_READY);

    let sheathed = actor.idle(1.0, &[ActorCommand::Sheathe]);
    assert_eq!(
        sheathed,
        [ActorEvent::HolsterStarted, ActorEvent::WeaponHidden]
    );
    assert_arm(&actor, UNARMED_IDLE);
}

#[test]
fn equipping_another_weapon_sheathes_the_drawn_one_first() {
    let mut actor = actor();
    actor.idle(1.0, &[equip()]);
    let events = actor.idle(2.0, &[equip()]);
    assert_eq!(
        events,
        [
            ActorEvent::HolsterStarted,
            ActorEvent::WeaponHidden,
            ActorEvent::DrawStarted,
            ActorEvent::WeaponShown,
            ActorEvent::EquipComplete
        ],
        "the new weapon's draw starts only once the old one is holstered"
    );
    assert_arm(&actor, GUN_READY);
}

/// Raises the Pip-Boy over a drawn weapon, closes it and ticks until the weapon's graph has
/// replaced the Pip-Boy's; it blends in while the lowering clip plays out.
fn drawn_weapon_with_pipboy_left() -> Actor {
    drawn_weapon_with_pipboy_left_of(WeaponDraws::Gun)
}

fn drawn_weapon_with_pipboy_left_of(draws: WeaponDraws) -> Actor {
    let mut actor = actor_with(&[Role::Mt, Role::Weapon, Role::Pipboy], draws).unwrap();
    actor.idle(1.0, &[equip()]);
    actor.idle(1.0, &[ActorCommand::PipboyOpen]);
    let before = actor.events.len();
    actor.idle(DT, &[ActorCommand::PipboyClose]);
    actor.idle_until("the weapon to be shown", |a| {
        a.events[before..].contains(&ActorEvent::WeaponShown)
    });
    actor
}

#[test]
fn the_pipboy_replaces_a_drawn_weapon_and_gives_it_back_drawn() {
    let mut actor = actor();
    actor.idle(1.0, &[equip()]);

    let raised = actor.idle(1.0, &[ActorCommand::PipboyOpen]);
    assert_eq!(raised, [ActorEvent::WeaponHidden, ActorEvent::PipboyRaised]);

    let lowered = actor.idle(0.1, &[ActorCommand::PipboyClose]);
    assert!(
        lowered.is_empty(),
        "lowering takes until the annotation: {lowered:?}"
    );
    assert_arm(&actor, PIPBOY_DOWN);
    let back = actor.idle(1.0, &[]);
    assert_eq!(back, [ActorEvent::WeaponShown, ActorEvent::PipboyLowered]);
    assert_arm(&actor, GUN_READY);
}

/// Vanilla's gun graph starts in the state `iSyncWeaponDrawState` picks, and the Pip-Boy graph
/// does not carry that variable, so after the Pip-Boy the weapon is redrawn by the graph's
/// initial state, the fast draw (capture `self-animation_pipboy-comparison-4c29365.md`, S23: the
/// drawn 10mm is gone in one frame and redrawn from below over 0.4 s).
#[test]
fn the_weapon_comes_back_from_the_pipboy_by_the_graphs_fast_draw_with_no_pose_at_ready_before() {
    let mut actor = drawn_weapon_with_pipboy_left();

    let mut arms = Vec::new();
    for _ in 0..40 {
        actor.idle(DT, &[]);
        arms.push(actor.arm_x());
    }
    let ready_from = arms
        .iter()
        .position(|&x| (x - GUN_READY).abs() < 1e-5)
        .expect("the weapon reaches its ready state");
    assert!(
        ready_from > 15,
        "the fast draw plays {ready_from} ticks before the ready state"
    );
    assert!(
        arms[..ready_from]
            .iter()
            .all(|&x| x >= GUN_EQUIP_FAST.min(PIPBOY_DOWN) - 1e-5
                && x <= GUN_EQUIP_FAST.max(PIPBOY_DOWN) + 1e-5),
        "poses before the ready state, the fast draw blending in: {arms:?}"
    );
    assert_close(arms[ready_from - 1], GUN_EQUIP_FAST);
}

/// The real gun graph's `WPNEquipFast` has no `unEquip` transition, so a holster asked for during
/// the fast draw is dropped by the graph; it has to wait for the draw's end, as after a normal
/// draw.
#[test]
fn a_holster_asked_for_during_the_fast_draw_after_the_pipboy_waits_and_then_plays() {
    for seconds_after_swap in [0.1, 0.25] {
        let mut actor = drawn_weapon_with_pipboy_left();
        actor.idle(seconds_after_swap, &[]);
        actor.idle(DT, &[ActorCommand::Sheathe]);
        assert_arm(&actor, GUN_EQUIP_FAST);

        let events = actor.idle(2.0, &[]);
        assert_eq!(
            events,
            [ActorEvent::HolsterStarted, ActorEvent::WeaponHidden],
            "holster {seconds_after_swap} s after the swap"
        );
        assert_arm(&actor, UNARMED_IDLE);
        assert_eq!(
            count(&actor.events, &ActorEvent::HolsterStarted),
            1,
            "holster {seconds_after_swap} s after the swap"
        );
    }
}

/// The real melee graph raises `weaponDraw` only as it enters its ready state, once per draw: the
/// draw ends there, not after the 5 s the loadout waits for a graph that never answers.
#[test]
fn a_draw_ends_when_the_graph_reaches_the_state_it_holsters_from_whatever_events_it_raised() {
    let mut actor =
        actor_with(&[Role::Mt, Role::Weapon, Role::Pipboy], WeaponDraws::Melee).unwrap();
    let events = actor.idle(1.0, &[equip()]);
    assert_eq!(
        events,
        [
            ActorEvent::DrawStarted,
            ActorEvent::WeaponShown,
            ActorEvent::EquipComplete
        ]
    );
    assert_arm(&actor, GUN_READY);
}

/// The melee graph's fast draw reaches its ready state within a few ticks of the swap and raises
/// a single `weaponDraw`; a holster asked for right after it plays at once.
#[test]
fn a_holster_asked_for_once_a_melee_graphs_fast_draw_is_ready_plays_without_the_timeout() {
    let mut actor = drawn_weapon_with_pipboy_left_of(WeaponDraws::Melee);
    actor.idle(0.1, &[]);
    assert_arm(&actor, GUN_READY);

    let events = actor.idle(1.0, &[ActorCommand::Sheathe]);
    assert_eq!(
        events,
        [ActorEvent::HolsterStarted, ActorEvent::WeaponHidden]
    );
    assert_arm(&actor, UNARMED_IDLE);
}

/// The holster plays as a normal one, not in the 5 s the loadout waits for a graph that never
/// answers.
#[test]
fn the_holster_after_the_fast_draw_plays_the_unequip_clip_at_once() {
    let mut actor = drawn_weapon_with_pipboy_left();
    actor.idle(0.1, &[]);
    actor.idle(DT, &[ActorCommand::Sheathe]);
    actor.idle(0.5, &[]);
    assert_arm(&actor, GUN_UNEQUIP);
}

/// A Pip-Boy opened during the fast draw hides the weapon again and ends the draw; the next
/// lowering redraws it by the fast draw, and a holster asked for then waits again.
#[test]
fn a_pipboy_opened_during_the_fast_draw_hides_the_weapon_and_redraws_it_after_the_lower() {
    let mut actor = drawn_weapon_with_pipboy_left();
    actor.idle(0.1, &[]);
    let raised = actor.idle(DT, &[ActorCommand::PipboyOpen]);
    assert_eq!(raised, [ActorEvent::WeaponHidden]);
    actor.idle(1.0, &[]);
    assert_arm(&actor, PIPBOY_UP);

    let before = actor.events.len();
    actor.idle(DT, &[ActorCommand::PipboyClose]);
    actor.idle_until("the Pip-Boy to be lowered", |a| {
        a.events[before..].contains(&ActorEvent::PipboyLowered)
    });
    actor.idle(0.1, &[]);
    actor.idle(DT, &[ActorCommand::Sheathe]);
    assert_arm(&actor, GUN_EQUIP_FAST);
    let events = actor.idle(2.0, &[]);
    assert_eq!(
        events,
        [ActorEvent::HolsterStarted, ActorEvent::WeaponHidden]
    );
    assert_arm(&actor, UNARMED_IDLE);
}

#[test]
fn the_fast_draw_after_the_pipboy_repeats_and_a_normal_draw_still_draws_normally() {
    let mut actor = drawn_weapon_with_pipboy_left();
    actor.idle(1.0, &[]);
    actor.idle(1.0, &[ActorCommand::PipboyOpen]);
    actor.idle(DT, &[ActorCommand::PipboyClose]);
    actor.idle_until("the Pip-Boy to be lowered twice", |a| {
        a.events
            .iter()
            .filter(|e| **e == ActorEvent::PipboyLowered)
            .count()
            >= 2
    });
    actor.idle(DT, &[]);
    assert_arm(&actor, GUN_EQUIP_FAST);
    actor.idle(1.0, &[]);

    actor.idle(1.0, &[ActorCommand::Sheathe]);
    actor.idle(DT, &[ActorCommand::Draw]);
    actor.idle(DT, &[]);
    assert_arm(&actor, GUN_EQUIP);
}

/// The Pip-Boy graph does not declare the look damper's output, so a turn's damped value is not
/// carried through the Pip-Boy: the graph that returns starts it from its initial 0 instead of
/// decaying the value frozen when the Pip-Boy went in (suite C, S20: the returned weapon drifted
/// 24 px while `TurnDeltaSmoothedDamped` held 100.33).
#[test]
fn a_turn_damped_before_the_pipboy_is_not_carried_through_it() {
    let mut actor = actor();
    let turning = LocomotionSignals {
        turn_input: 1.0,
        ..standing()
    };
    actor.run(0.4, turning, &[]);
    let damped = |actor: &Actor| actor.animator.variable("TurnDeltaSmoothedDamped").unwrap();
    assert!(damped(&actor) > 50.0, "{}", damped(&actor));

    actor.idle(1.5, &[ActorCommand::PipboyOpen]);
    actor.idle(DT, &[ActorCommand::PipboyClose]);
    actor.idle_until("the Pip-Boy to be lowered", |a| {
        a.events.contains(&ActorEvent::PipboyLowered)
    });
    actor.idle(DT, &[]);
    assert_arm(&actor, UNARMED_IDLE);
    assert_eq!(damped(&actor), 0.0);
}

/// Vanilla ignores a Pip-Boy press while the arm raises or lowers; it does not hold it back
/// (capture `game-harness_selfanim-pipboy-timing-capture.md`: segments 04-07, a second Tab 0.25 s
/// into the raise leaves the arm up; segments 08-11, a Tab 0.15 s and 0.3 s into the lower is lost).
#[test]
fn a_close_given_while_the_pipboy_still_rises_is_ignored_and_the_arm_stays_up() {
    let mut actor = actor();
    actor.idle(0.5, &[]);
    actor.idle(0.1, &[ActorCommand::PipboyOpen]);
    let closing = actor.idle(0.05, &[ActorCommand::PipboyClose]);
    assert!(closing.is_empty(), "the arm is still rising: {closing:?}");

    let events = actor.idle(6.0, &[]);
    assert_eq!(events, [ActorEvent::PipboyRaised], "no lowering follows");
    assert_arm(&actor, PIPBOY_UP);
}

#[test]
fn a_close_given_once_the_pipboy_is_raised_lowers_it() {
    let mut actor = actor();
    actor.idle(0.1, &[ActorCommand::PipboyOpen]);
    actor.idle(0.05, &[ActorCommand::PipboyClose]);
    actor.idle(1.5, &[]);

    let events = actor.idle(1.5, &[ActorCommand::PipboyClose]);
    assert_eq!(events, [ActorEvent::PipboyLowered]);
    assert_arm(&actor, UNARMED_IDLE);
}

/// The Pip-Boy graph starts in its raised idle; `g_pipboyOpen` must reach it as it starts, as the
/// real graph's instant wildcard into `pipboyUp` does in vanilla, where no frame shows the arm
/// raised before the raise (capture `game-harness_selfanim-pipboy-timing-capture.md`, segments
/// 01-03: nothing first-person in sight before +0.51 s).
#[test]
fn the_pipboy_graph_never_shows_its_raised_idle_before_the_raise() {
    let mut actor = actor();
    actor.idle(0.5, &[]);
    actor.idle(DT, &[ActorCommand::PipboyOpen]);
    for _ in 0..3 {
        assert_arm(&actor, PIPBOY_UP);
        actor.idle(DT, &[]);
    }
}

/// The Pip-Boy graph asks to leave (`ReevaluateGraphState`, 0.3 s before the end of the real
/// `pipboyDown`) while its lowering clip still plays; vanilla's view follows that clip's camera
/// bone to its end, overshoot included (capture `game-harness_selfanim-pipboy-timing-capture.md`,
/// segments 01-03), so the arm counts as down only once the clip has played out.
#[test]
fn the_pipboy_counts_as_lowered_once_its_lowering_clip_has_played_out_after_the_graph_asks_to_leave()
 {
    let mut actor = actor();
    actor.idle(1.5, &[ActorCommand::PipboyOpen]);

    let asked_to_leave = actor.idle(0.25, &[ActorCommand::PipboyClose]);
    assert!(asked_to_leave.is_empty(), "{asked_to_leave:?}");
    assert!(
        actor.arm_x() < PIPBOY_DOWN && actor.arm_x() > UNARMED_IDLE,
        "the Pip-Boy pose still shows in the blend: arm at {}",
        actor.arm_x()
    );

    let played_out = actor.idle(0.1, &[]);
    assert_eq!(played_out, [ActorEvent::PipboyLowered]);
    assert_arm(&actor, UNARMED_IDLE);
}

/// The Pip-Boy graph gives up the slot when it asks to leave, before the arm counts as down; the
/// player's movement keys come back at that moment (`self-animation_pipboy-research-4.md`,
/// section 2).
#[test]
fn the_pipboy_holds_the_slot_from_the_open_until_its_graph_asks_to_leave() {
    // When the test graph's lowering clip raises `ReevaluateGraphState`.
    const ASKS_TO_LEAVE_AFTER: f32 = 0.2;
    let mut actor = actor();
    assert!(!actor.animator.pipboy_holds_slot(), "unarmed at the start");
    actor.idle(DT, &[ActorCommand::PipboyOpen]);
    assert!(actor.animator.pipboy_holds_slot(), "from the open");
    actor.idle(1.5, &[]);
    assert!(actor.animator.pipboy_holds_slot(), "while raised");

    actor.idle(DT, &[ActorCommand::PipboyClose]);
    let mut lowering_for = DT;
    while actor.animator.pipboy_holds_slot() {
        actor.idle(DT, &[]);
        lowering_for += DT;
        assert!(lowering_for < 2.0, "the Pip-Boy never gives up the slot");
    }
    assert!(
        (ASKS_TO_LEAVE_AFTER - DT / 2.0..=ASKS_TO_LEAVE_AFTER + DT / 2.0).contains(&lowering_for),
        "gave up the slot {lowering_for} s into the lowering"
    );
    assert!(
        !actor.events.contains(&ActorEvent::PipboyLowered),
        "the lowering clip still plays out"
    );
}

/// The graph is re-picked on `ReevaluateGraphState`, which every clip that raises it places
/// shortly before its end (`pipboyDown` 0.3 s, staggers 0.333 s and 0.5 s, `drinkEnd` 0.228 s):
/// the replacing graph starts there and blends in over the time the lowering clip has left, while
/// that clip plays on, so the pose (and the view on its Camera bone) never jumps. The linear
/// weight is an assumption; the data gives no curve.
#[test]
fn the_graph_that_replaces_the_pipboy_blends_in_linearly_over_the_rest_of_the_lowering_clip() {
    let mut actor = actor();
    actor.idle(1.5, &[ActorCommand::PipboyOpen]);
    actor.idle(DT, &[ActorCommand::PipboyClose]);
    let mut arms = Vec::new();
    actor.idle_until("the Pip-Boy to be lowered", |a| {
        arms.push(a.arm_x());
        a.events.contains(&ActorEvent::PipboyLowered)
    });

    let blend_from = arms
        .iter()
        .rposition(|&x| (x - PIPBOY_DOWN).abs() < 1e-5)
        .expect("the lowering clip plays before the blend");
    let blend = &arms[blend_from..];
    assert_close(*blend.last().unwrap(), UNARMED_IDLE);
    let steps: Vec<f32> = blend.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert!(steps.len() >= 4, "the blend lasts {} ticks", steps.len());
    let step = steps[0];
    assert!(step < 0.0 && step > -2.0, "first step {step}: {arms:?}");
    for later in &steps[1..steps.len() - 1] {
        assert!((later - step).abs() < 1e-3, "steps {steps:?}");
    }
    let last = steps[steps.len() - 1];
    assert!(last < 0.0 && last >= step - 1e-3, "steps {steps:?}");
}

fn assert_close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 1e-4, "{actual} vs {expected}");
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// The arm x of each tick for `seconds`, `commands` given on the first.
fn arm_series(actor: &mut Actor, seconds: f32, commands: &[ActorCommand]) -> Vec<f32> {
    let ticks = (seconds / DT).round() as usize;
    (0..ticks)
        .map(|tick| {
            actor.idle(DT, if tick == 0 { commands } else { &[] });
            actor.arm_x()
        })
        .collect()
}

/// The weapon graph comes in as the transition `weapEquip` takes at its root says: the unarmed
/// pose stays in the swap's tick, then fades into the draw on the effect's smooth curve over its
/// duration, as vanilla's view eases into the draw over about 0.2 s.
#[test]
fn a_draw_fades_from_the_unarmed_pose_into_the_weapon_graph_as_its_entry_transition_says() {
    let mut actor = actor_entered_by_transitions();
    actor.idle(0.1, &[]);

    let arms = arm_series(&mut actor, 0.3, &[equip()]);
    let blend_ticks = (WEAPON_ENTRY_SECONDS / DT).round() as usize;
    assert_close(arms[0], UNARMED_IDLE);
    for (tick, &arm) in arms.iter().enumerate().take(blend_ticks + 1).skip(1) {
        let weight = smooth(tick as f32 / blend_ticks as f32);
        assert_close(arm, UNARMED_IDLE + (GUN_EQUIP - UNARMED_IDLE) * weight);
    }
    assert_close(*arms.last().unwrap(), GUN_EQUIP);
}

/// At the end of a holster the unarmed graph comes in as the transition
/// `g_archetypeBaseStateStart` takes at its root says, while the unequip clip plays on.
#[test]
fn a_holster_ends_by_fading_into_the_unarmed_graph_as_its_entry_transition_says() {
    let mut actor = actor_entered_by_transitions();
    actor.idle(1.0, &[equip()]);

    let arms = arm_series(&mut actor, 1.5, &[ActorCommand::Sheathe]);
    let swapped = arms
        .iter()
        .rposition(|&x| (x - GUN_UNEQUIP).abs() < 1e-5)
        .expect("the unequip clip plays before the swap");
    let blend_ticks = (UNARMED_ENTRY_SECONDS / DT).round() as usize;
    for (tick, &arm) in arms[swapped..].iter().enumerate().take(blend_ticks + 1) {
        let weight = smooth(tick as f32 / blend_ticks as f32);
        assert_close(arm, GUN_UNEQUIP + (UNARMED_IDLE - GUN_UNEQUIP) * weight);
    }
    assert_close(*arms.last().unwrap(), UNARMED_IDLE);
}

#[test]
fn an_open_given_while_the_pipboy_lowers_is_ignored_and_the_arm_goes_down() {
    let mut actor = actor();
    actor.idle(1.5, &[ActorCommand::PipboyOpen]);
    let lowering = actor.idle(0.05, &[ActorCommand::PipboyClose]);
    assert!(lowering.is_empty(), "{lowering:?}");
    let reopening = actor.idle(0.05, &[ActorCommand::PipboyOpen]);
    assert!(
        reopening.is_empty(),
        "the arm is still lowering: {reopening:?}"
    );

    let events = actor.idle(6.0, &[]);
    assert_eq!(events, [ActorEvent::PipboyLowered]);
    assert_arm(&actor, UNARMED_IDLE);
}

#[test]
fn an_open_given_once_the_pipboy_is_lowered_raises_it_again() {
    let mut actor = actor();
    actor.idle(1.5, &[ActorCommand::PipboyOpen]);
    actor.idle(3.0, &[ActorCommand::PipboyClose]);

    let events = actor.idle(2.0, &[ActorCommand::PipboyOpen]);
    assert_eq!(events, [ActorEvent::PipboyRaised]);
    assert_arm(&actor, PIPBOY_UP);
}

#[test]
fn a_weapon_equipped_while_the_pipboy_is_up_is_drawn_once_it_is_lowered() {
    let mut actor = actor();
    actor.idle(1.0, &[ActorCommand::PipboyOpen]);
    let while_up = actor.idle(0.5, &[equip()]);
    assert!(while_up.is_empty(), "{while_up:?}");
    assert_arm(&actor, PIPBOY_UP);

    let events = actor.idle(2.0, &[ActorCommand::PipboyClose]);
    assert_eq!(
        events,
        [
            ActorEvent::DrawStarted,
            ActorEvent::WeaponShown,
            ActorEvent::PipboyLowered,
            ActorEvent::EquipComplete
        ]
    );
    assert_arm(&actor, GUN_READY);
}

#[test]
fn a_weapon_swapped_behind_the_pipboy_is_holstered_and_the_new_one_drawn_as_it_lowers() {
    let mut actor = actor();
    actor.idle(1.0, &[equip()]);
    actor.idle(1.0, &[ActorCommand::PipboyOpen]);
    actor.idle(0.5, &[equip()]);

    let events = actor.idle(2.0, &[ActorCommand::PipboyClose]);
    assert_eq!(
        events,
        [
            ActorEvent::HolsterStarted,
            ActorEvent::DrawStarted,
            ActorEvent::WeaponShown,
            ActorEvent::PipboyLowered,
            ActorEvent::EquipComplete
        ]
    );
}

#[test]
fn a_weapon_swapped_during_the_draw_is_holstered_when_the_draw_ends_and_the_new_one_drawn() {
    let mut actor = actor();
    let started = actor.idle(0.05, &[equip()]);
    assert_eq!(started, [ActorEvent::DrawStarted]);
    let swapped = actor.idle(0.02, &[equip()]);
    assert!(
        swapped.is_empty(),
        "the draw is not interrupted: {swapped:?}"
    );

    let events = actor.idle(6.0, &[]);
    assert_eq!(
        events,
        [
            ActorEvent::WeaponShown,
            ActorEvent::EquipComplete,
            ActorEvent::HolsterStarted,
            ActorEvent::WeaponHidden,
            ActorEvent::DrawStarted,
            ActorEvent::WeaponShown
        ]
    );
    assert_arm(&actor, GUN_READY);
}

#[test]
fn a_draw_the_graph_never_finishes_completes_after_the_timeout() {
    let mut actor = actor_with(&[Role::Mt, Role::Weapon], WeaponDraws::NeverReady).unwrap();
    let before_timeout = actor.idle(4.0, &[equip()]);
    assert_eq!(before_timeout, [ActorEvent::DrawStarted]);
    let events = actor.idle(2.0, &[]);
    assert_eq!(events, [ActorEvent::WeaponShown, ActorEvent::EquipComplete]);
}

#[test]
fn a_weapon_without_a_subgraph_leaves_the_actor_unarmed() {
    let mut actor = actor_with(&[Role::Mt, Role::Pipboy], WeaponDraws::Gun).unwrap();
    let events = actor.idle(1.0, &[equip()]);
    assert_eq!(events, [ActorEvent::DrawStarted]);
    assert_arm(&actor, UNARMED_IDLE);
}

#[test]
fn without_a_pipboy_subgraph_the_pipboy_raises_and_lowers_at_once() {
    let mut actor = actor_with(&[Role::Mt], WeaponDraws::Gun).unwrap();
    assert_eq!(
        actor.idle(DT, &[ActorCommand::PipboyOpen]),
        [ActorEvent::PipboyRaised]
    );
    assert_eq!(
        actor.idle(DT, &[ActorCommand::PipboyClose]),
        [ActorEvent::PipboyLowered]
    );
    assert_arm(&actor, UNARMED_IDLE);
}

#[test]
fn an_actor_without_an_unarmed_subgraph_cannot_start() {
    assert!(matches!(
        actor_with(&[Role::Weapon], WeaponDraws::Gun),
        Err(AnimatorError::NoSubgraph { .. })
    ));
}

/// A draw asked for while the graph that replaced the Pip-Boy still blends in chains a new blend
/// over the running one, as a state machine's transition interrupted by another fades the running
/// cross-fade out (`maxSimultaneousTransitions` 32 at every first-person root): the Pip-Boy pose
/// keeps fading on its own clock and the weapon graph comes in over both, so no frame jumps.
#[test]
fn a_draw_during_the_blend_after_the_pipboy_chains_a_blend_instead_of_dropping_the_pipboy_pose() {
    let mut actor = actor_entered_by_transitions();
    actor.idle(1.0, &[equip()]);
    actor.idle(1.5, &[ActorCommand::Sheathe]);
    assert_arm(&actor, UNARMED_IDLE);
    actor.idle(1.5, &[ActorCommand::PipboyOpen]);
    actor.idle(DT, &[ActorCommand::PipboyClose]);
    actor.idle_until("the arm to leave the Pip-Boy's down pose", |a| {
        (a.arm_x() - PIPBOY_DOWN).abs() >= 1e-5
    });
    let mut arms = arm_series(&mut actor, 2.0 * DT, &[]);
    let pipboy_step = arms[1] - arms[0];
    assert!(
        arms[1] > UNARMED_IDLE + 1.0,
        "the draw comes inside the Pip-Boy blend: {arms:?}"
    );
    arms.extend(arm_series(&mut actor, 0.4, &[ActorCommand::Draw]));
    assert!(actor.events.contains(&ActorEvent::DrawStarted));

    assert!(
        (arms[2] - arms[1] - pipboy_step).abs() < 1e-4,
        "in the draw's tick the Pip-Boy blend goes on as before: {arms:?}"
    );
    let largest = arms
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max);
    assert!(
        largest < 2.0 * pipboy_step.abs(),
        "largest step {largest} against the Pip-Boy blend's {pipboy_step}: {arms:?}"
    );
    assert_close(*arms.last().unwrap(), GUN_EQUIP);
}

/// While the unarmed graph blends out under a draw (and, in the swap's own tick, while the old
/// pose still shows alone), the draw ends by the weapon graph in the slot reaching its ready
/// state: not before the draw clip gets there, and not never. The same holds for a draw chained
/// over the blend after the Pip-Boy.
#[test]
fn a_blended_draw_ends_when_the_weapon_graph_in_the_slot_is_ready() {
    let mut actor = actor_entered_by_transitions();
    actor.idle(0.1, &[]);
    let drawing = actor.idle(0.35, &[equip()]);
    assert!(
        !drawing.contains(&ActorEvent::EquipComplete),
        "the draw clip is not ready before 0.4 s: {drawing:?}"
    );
    let drawn = actor.idle(0.3, &[]);
    assert_eq!(count(&drawn, &ActorEvent::EquipComplete), 1, "{drawn:?}");
    assert_arm(&actor, GUN_READY);

    actor.idle(1.5, &[ActorCommand::Sheathe]);
    actor.idle(1.5, &[ActorCommand::PipboyOpen]);
    actor.idle(DT, &[ActorCommand::PipboyClose]);
    actor.idle_until("the arm to leave the Pip-Boy's down pose", |a| {
        (a.arm_x() - PIPBOY_DOWN).abs() >= 1e-5
    });
    actor.idle(0.3, &[ActorCommand::Draw]);
    let early = actor.idle(DT, &[ActorCommand::Sheathe]);
    assert!(
        !early.contains(&ActorEvent::HolsterStarted),
        "a holster waits for the chained draw to end: {early:?}"
    );
    let ended = actor.idle(0.3, &[]);
    assert!(
        ended.contains(&ActorEvent::HolsterStarted),
        "the chained draw ends once the weapon graph is ready: {ended:?}"
    );
}

/// An unarmed graph whose random-start machine plays `UnarmedIdle` or `UnarmedRun`, one of them
/// drawn when the graph enters.
fn coin_flip_graph() -> crate::anim::behavior::format::BehaviorFile {
    let mut graph = Graph::new("Behaviors/Unarmed.hkx");
    let idle_clip = graph.clip("IdleClip", "UnarmedIdle.hkt", "looping");
    let run_clip = graph.clip("RunClip", "UnarmedRun.hkt", "looping");
    let idle = graph.state("Idle", 0, idle_clip, vec![]);
    let run = graph.state("Run", 1, run_clip, vec![]);
    let machine = graph.machine("CoinFlip", &[idle, run], 0, vec![]);
    graph.random_start_state(machine);
    graph.file(machine)
}

/// The `Arm` x of the unarmed graph's drawn start in an actor seeded with `seed`.
fn drawn_arm_x(seed: u64) -> f32 {
    let behaviors = TestBehaviors::default().with(UNARMED, coin_flip_graph());
    let mut actor = actor_seeded(&[Role::Mt], behaviors, seed).unwrap();
    actor.idle(DT, &[]);
    actor.arm_x()
}

#[test]
fn the_seed_of_the_assets_decides_the_graphs_random_start() {
    let seeds: Vec<u64> = (0..16).collect();
    let drawn: Vec<f32> = seeds.iter().map(|&seed| drawn_arm_x(seed)).collect();
    assert!(
        drawn.contains(&UNARMED_IDLE) && drawn.contains(&UNARMED_RUN),
        "{drawn:?}"
    );
    let again: Vec<f32> = seeds.iter().map(|&seed| drawn_arm_x(seed)).collect();
    assert_eq!(again, drawn, "equal seeds draw equal starts");
}

mod loadout_swaps {
    use super::super::loadout::{DrawSync, GraphState, Loadout, SlotAction, SwapFade, SwapRequest};
    use super::*;

    struct StubGraph;

    impl GraphState for StubGraph {
        fn single_play_left(&self) -> Option<f32> {
            None
        }

        fn in_state_left_on(&self, _name: &str) -> bool {
            true
        }
    }

    fn observe(loadout: &mut Loadout, raised: &[&str], events: &mut Vec<ActorEvent>) {
        loadout.observe(
            &FIRST_PERSON_BINDINGS,
            &raised.iter().copied(),
            &[],
            &StubGraph,
            DT,
            events,
        );
    }

    fn plan(loadout: &mut Loadout, events: &mut Vec<ActorEvent>) -> Option<SlotAction> {
        loadout.plan(&FIRST_PERSON_BINDINGS, events)
    }

    /// A drawn weapon with the Pip-Boy raised over it, then closed with `closing` asked for.
    fn pipboy_closed_with(closing: &[ActorCommand], events: &mut Vec<ActorEvent>) -> Loadout {
        let bindings = &FIRST_PERSON_BINDINGS;
        let mut loadout = Loadout::unarmed();
        loadout.command(&equip(), events);
        plan(&mut loadout, events);
        observe(&mut loadout, &[], events);
        loadout.command(&ActorCommand::PipboyOpen, events);
        plan(&mut loadout, events);
        observe(&mut loadout, &[bindings.pipboy.raised], events);
        loadout.command(&ActorCommand::PipboyClose, events);
        for command in closing {
            loadout.command(command, events);
        }
        plan(&mut loadout, events);
        observe(&mut loadout, &[bindings.pipboy.lowered], events);
        loadout
    }

    fn swap_back(closing: &[ActorCommand]) -> (SwapRequest, Vec<ActorEvent>) {
        let mut events = Vec::new();
        let mut loadout = pipboy_closed_with(closing, &mut events);
        events.clear();
        match plan(&mut loadout, &mut events) {
            Some(SlotAction::Swap(request)) => (request, events),
            other => panic!("the Pip-Boy graph was not replaced: {other:?}"),
        }
    }

    #[test]
    fn a_different_weapon_after_the_pipboy_starts_in_its_draw_state_without_an_equip_event() {
        let (request, events) = swap_back(&[equip()]);
        assert_eq!(request.then_send, None);
        assert!(matches!(request.fade, SwapFade::Linear(_)), "{request:?}");
        assert_eq!(
            request.draw_sync,
            DrawSync::Write(FIRST_PERSON_BINDINGS.weapon.draw_sync_normal)
        );
        assert_eq!(
            events,
            [ActorEvent::HolsterStarted, ActorEvent::DrawStarted]
        );
    }

    #[test]
    fn the_same_weapon_after_the_pipboy_starts_from_the_graphs_initial_draw_state() {
        let (request, events) = swap_back(&[]);
        assert_eq!(request.then_send, None);
        assert!(matches!(request.fade, SwapFade::Linear(_)), "{request:?}");
        assert_eq!(request.draw_sync, DrawSync::Initial);
        assert!(!events.contains(&ActorEvent::HolsterStarted), "{events:?}");
        assert!(!events.contains(&ActorEvent::DrawStarted), "{events:?}");
    }
}
