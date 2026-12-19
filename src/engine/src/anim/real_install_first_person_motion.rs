//! How the carried weapon moves in the first-person view while the player stands, moves, sneaks,
//! jumps, turns and looks around, checked against a converted installation. The sim runs at drawn
//! frame times that vary around 60 Hz, as a real frame loop does. Run with
//! `OPENFO4_INSTALL_DIR=<install> cargo test --lib real_install_first_person_motion -- --ignored --nocapture`;
//! `OPENFO4_MOTION_CSV=<file>` also writes every drawn frame of the whole script.

use std::fmt::Write as _;

use glam::{Mat4, Quat, Vec2, Vec3};

use super::pose::local_to_model;
use super::real_install_self_animation::{
    Install, TEN_MM, assert_gun_ready, player_with_dev_equip, player_with_pipboy_equip_holding,
    state_names,
};
use super::skeleton::Skeleton;
use crate::sim::commands::PlayerInput;
use crate::sim::test_world::add_flat_cells_around;
use crate::sim::{SimCommand, SimWorld};

const CAMERA_JOINT: &str = "Camera";
const WEAPON_JOINT: &str = "WEAPON";
/// Graph variables recorded with every frame for the CSV.
const WATCHED: [&str; 4] = [
    "fControllerXRaw",
    "TurnDeltaSmoothedDamped",
    "fControllerYRaw",
    "PitchDeltaSmoothedDamped",
];
const NOMINAL_FRAME_SECONDS: f32 = 1.0 / 60.0;
/// Drawn frames take up to this share longer or shorter than the nominal frame.
const FRAME_JITTER: f32 = 0.2;
/// A brisk mouse turn, radians per second.
const TURN_RATE: f32 = 1.5;
/// A brisk mouse look up or down, radians per second.
const PITCH_RATE: f32 = 0.8;
/// Cells of flat ground around the start, enough for every run of the script.
const TRAVEL_CELLS: i32 = 2;
const FORWARD: Vec2 = Vec2::new(0.0, 1.0);

// States and clips of the 10mm's graph (`GunBehavior`) each situation runs through.
const IDLE_STATE: &str = "Idles";
const LOCOMOTION_STATE: &str = "LocomotionBlend";
const SPRINT_STATE: &str = "Sprint";
const SNEAK_STATE: &str = "Sneaking";
const SNEAK_OFFSET_CLIP: &str = "SneakOffset";
const JUMP_START_CLIP: &str = "WPNJumpStartAdd";
const JUMP_FALL_CLIP: &str = "WPNJumpFallAdd";
const JUMP_LAND_CLIP: &str = "WPNJumpLandAdd";
const TURN_LEFT_CLIP: &str = "WPNTurnLeftReadyAdd01";
const TURN_RIGHT_CLIP: &str = "WPNTurnRightReadyAdd01";
const TURN_LEFT_JIGGLE_CLIP: &str = "WPNTurnLeftJiggleAdd00";
const TURN_RIGHT_JIGGLE_CLIP: &str = "WPNTurnRightJiggleAdd00";
const PITCH_UP_CLIP: &str = "WPNPitchUpReadyAdd01";
const PITCH_DOWN_CLIP: &str = "WPNPitchDownReadyAdd01";

/// One stretch of the script: what the player does, for how long, and the states and clips of the
/// weapon's graph that must run at some frame of it.
#[derive(Clone, Copy)]
struct Phase {
    name: &'static str,
    seconds: f32,
    input: PlayerInput,
    /// Radians per second the view turns (yaw) and tilts (pitch) by.
    look_rate: Vec2,
    expected: &'static [&'static str],
}

fn phase(name: &'static str, seconds: f32, input: PlayerInput) -> Phase {
    Phase {
        name,
        seconds,
        input,
        look_rate: Vec2::ZERO,
        expected: &[],
    }
}

impl Phase {
    fn turning(self, look_rate: Vec2) -> Self {
        Self { look_rate, ..self }
    }

    fn expecting(self, expected: &'static [&'static str]) -> Self {
        Self { expected, ..self }
    }
}

fn still() -> PlayerInput {
    PlayerInput::default()
}

fn running() -> PlayerInput {
    PlayerInput {
        move_dir: FORWARD,
        ..PlayerInput::default()
    }
}

fn sprinting() -> PlayerInput {
    PlayerInput {
        sprint: true,
        ..running()
    }
}

fn sneaking(input: PlayerInput) -> PlayerInput {
    PlayerInput {
        crouch: true,
        ..input
    }
}

fn jumping(input: PlayerInput) -> PlayerInput {
    PlayerInput {
        jump: true,
        ..input
    }
}

/// Every situation in turn, each followed by a pause long enough to settle.
fn whole_script() -> Vec<Phase> {
    let jump = &[JUMP_START_CLIP, JUMP_FALL_CLIP, JUMP_LAND_CLIP];
    vec![
        phase("idle", 3.0, still()).expecting(&[IDLE_STATE]),
        phase("run", 3.0, running()).expecting(&[LOCOMOTION_STATE]),
        phase("run-stop", 1.5, still()),
        phase("sprint", 3.0, sprinting()).expecting(&[SPRINT_STATE]),
        phase("sprint-stop", 1.5, still()),
        phase("sneak", 2.0, sneaking(still())).expecting(&[SNEAK_STATE, SNEAK_OFFSET_CLIP]),
        phase("sneak-walk", 3.0, sneaking(running())).expecting(&[
            SNEAK_STATE,
            SNEAK_OFFSET_CLIP,
            LOCOMOTION_STATE,
        ]),
        phase("sneak-stop", 1.0, sneaking(still())),
        phase("unsneak", 1.5, still()),
        phase("jump", 0.1, jumping(still())),
        phase("jump-air", 2.0, still()).expecting(jump),
        phase("run-jump-lead", 1.0, running()),
        phase("run-jump", 0.1, jumping(running())),
        phase("run-jump-air", 2.0, running()).expecting(jump),
        phase("run-jump-stop", 1.5, still()),
        phase("turn-left", 2.0, still())
            .turning(Vec2::new(-TURN_RATE, 0.0))
            .expecting(&[TURN_LEFT_CLIP]),
        phase("turn-stop", 1.5, still()),
        phase("turn-right", 2.0, still()).turning(Vec2::new(TURN_RATE, 0.0)),
        phase("turn-right-stop", 1.5, still()),
        phase("run-turn", 2.0, running())
            .turning(Vec2::new(-TURN_RATE, 0.0))
            .expecting(&[LOCOMOTION_STATE]),
        phase("run-turn-stop", 1.5, still()),
        phase("look-up", 1.0, still())
            .turning(Vec2::new(0.0, PITCH_RATE))
            .expecting(&[PITCH_UP_CLIP]),
        phase("look-up-hold", 1.0, still()),
        phase("look-down", 2.0, still())
            .turning(Vec2::new(0.0, -PITCH_RATE))
            .expecting(&[PITCH_DOWN_CLIP]),
        phase("look-down-hold", 1.0, still()),
    ]
}

/// Deterministic drawn frame times around [`NOMINAL_FRAME_SECONDS`].
struct FrameClock(u32);

impl FrameClock {
    fn next(&mut self) -> f32 {
        // Numerical Recipes' 32-bit linear congruential generator.
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let unit = (self.0 >> 8) as f32 / (1 << 24) as f32;
        NOMINAL_FRAME_SECONDS * (1.0 + FRAME_JITTER * (2.0 * unit - 1.0))
    }
}

/// One drawn frame as the player sees it.
struct Frame {
    phase: &'static str,
    /// Seconds into the phase.
    time: f32,
    states: Vec<String>,
    clips: Vec<String>,
    /// The WEAPON joint relative to the Camera joint, in the camera's frame (model space: the view
    /// turns and pitches the whole model about the Camera joint).
    weapon: Vec3,
    weapon_rotation: Quat,
    /// The [`WATCHED`] variables, NaN where the graph has none.
    variables: [f32; WATCHED.len()],
}

impl Frame {
    fn runs(&self, name: &str) -> bool {
        self.states
            .iter()
            .chain(&self.clips)
            .any(|item| item == name)
    }
}

struct Joints {
    skeleton: Skeleton,
    camera: usize,
    weapon: usize,
}

impl Joints {
    fn new(install: &Install) -> Self {
        let skeleton = install.skeleton();
        let index = |name: &str| {
            usize::from(
                skeleton
                    .index_of(name)
                    .unwrap_or_else(|| panic!("no joint {name}")),
            )
        };
        let (camera, weapon) = (index(CAMERA_JOINT), index(WEAPON_JOINT));
        Self {
            skeleton,
            camera,
            weapon,
        }
    }

    fn weapon_in_view(&self, sim: &SimWorld) -> (Vec3, Quat) {
        let mut local = Vec::new();
        let local = sim.player_pose(&mut local).expect("a pose");
        let mut model = vec![Mat4::IDENTITY; self.skeleton.len()];
        local_to_model(&self.skeleton, local, &mut model).expect("pose of the skeleton");
        let (_, rotation, weapon) = model[self.weapon].to_scale_rotation_translation();
        (weapon - model[self.camera].w_axis.truncate(), rotation)
    }
}

/// Runs `script` on a player holding `weapon` ready and records every drawn frame.
fn record(install: &Install, weapon: &str, script: &[Phase]) -> Vec<Frame> {
    let joints = Joints::new(install);
    let dressed = player_with_dev_equip(install, weapon);
    assert_gun_ready("dev equip", &dressed);
    let mut sim = dressed.sim;
    add_flat_cells_around(&mut sim, TRAVEL_CELLS);
    let mut clock = FrameClock(0x5EED);
    let mut look = Vec2::ZERO;
    let mut frames = Vec::new();
    for phase in script {
        let mut time = 0.0;
        while time < phase.seconds {
            let dt = clock.next();
            time += dt;
            look += phase.look_rate * dt;
            sim.apply(SimCommand::SetPlayerInput(PlayerInput {
                yaw: look.x,
                pitch: look.y,
                ..phase.input
            }));
            sim.tick(dt);
            let (weapon, weapon_rotation) = joints.weapon_in_view(&sim);
            frames.push(Frame {
                phase: phase.name,
                time,
                states: state_names(&sim),
                clips: sim.player_active_clips(),
                weapon,
                weapon_rotation,
                variables: WATCHED.map(|name| sim.player_graph_variable(name).unwrap_or(f32::NAN)),
            });
        }
    }
    frames
}

fn frames_of<'a>(frames: &'a [Frame], phase: &str) -> impl Iterator<Item = &'a Frame> {
    frames.iter().filter(move |frame| frame.phase == phase)
}

/// The phase's expected states and clips that never ran.
fn missing(frames: &[Frame], phase: &Phase) -> Vec<&'static str> {
    phase
        .expected
        .iter()
        .copied()
        .filter(|name| !frames_of(frames, phase.name).any(|frame| frame.runs(name)))
        .collect()
}

/// How the weapon moved in the view during a phase.
struct Motion {
    /// Peak-to-peak range per camera axis (x right, y up, z back), engine units.
    range: Vec3,
    /// Largest angle the weapon turned away from its mean orientation, degrees.
    turn_degrees: f32,
    /// Oscillations per second of the vertical position about its mean.
    vertical_hz: f32,
}

fn motion(frames: &[&Frame]) -> Motion {
    let positions = frames.iter().map(|frame| frame.weapon);
    let min = positions.clone().fold(Vec3::INFINITY, Vec3::min);
    let max = positions.clone().fold(Vec3::NEG_INFINITY, Vec3::max);
    let mean_y = positions.clone().map(|p| p.y).sum::<f32>() / frames.len() as f32;
    let crossings = frames
        .windows(2)
        .filter(|pair| (pair[0].weapon.y - mean_y) * (pair[1].weapon.y - mean_y) < 0.0)
        .count();
    let seconds = frames.last().map_or(0.0, |last| last.time) - frames[0].time;
    let mean_rotation = frames
        .iter()
        .fold(Quat::from_xyzw(0.0, 0.0, 0.0, 0.0), |sum, frame| {
            let q = frame.weapon_rotation;
            sum + if q.dot(frames[0].weapon_rotation) < 0.0 {
                -q
            } else {
                q
            }
        })
        .normalize();
    let turn_degrees = frames
        .iter()
        .map(|frame| {
            frame
                .weapon_rotation
                .angle_between(mean_rotation)
                .to_degrees()
        })
        .fold(0.0, f32::max);
    Motion {
        range: max - min,
        turn_degrees,
        vertical_hz: if seconds > 0.0 {
            crossings as f32 / 2.0 / seconds
        } else {
            0.0
        },
    }
}

fn print_motion_table(frames: &[Frame], script: &[Phase]) {
    eprintln!("phase            frames  range x  range y  range z  turn deg  vertical Hz");
    for phase in script {
        let of_phase: Vec<&Frame> = frames_of(frames, phase.name).collect();
        let m = motion(&of_phase);
        eprintln!(
            "{:<16} {:>6}  {:>7.3}  {:>7.3}  {:>7.3}  {:>8.2}  {:>11.2}",
            phase.name,
            of_phase.len(),
            m.range.x,
            m.range.y,
            m.range.z,
            m.turn_degrees,
            m.vertical_hz
        );
    }
}

fn write_csv(frames: &[Frame]) {
    let Ok(path) = std::env::var("OPENFO4_MOTION_CSV") else {
        return;
    };
    let mut text = format!(
        "phase,time,x,y,z,qx,qy,qz,qw,{},states,clips\n",
        WATCHED.join(",")
    );
    for frame in frames {
        let (w, q) = (frame.weapon, frame.weapon_rotation);
        writeln!(
            text,
            "{},{:.4},{:.5},{:.5},{:.5},{:.5},{:.5},{:.5},{:.5},{},{},{}",
            frame.phase,
            frame.time,
            w.x,
            w.y,
            w.z,
            q.x,
            q.y,
            q.z,
            q.w,
            frame.variables.map(|value| format!("{value:.3}")).join(","),
            frame.states.join("/"),
            frame.clips.join("|")
        )
        .expect("writing to a String cannot fail");
    }
    std::fs::write(&path, text).unwrap_or_else(|error| panic!("{path}: {error}"));
}

#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn every_situation_runs_its_states_and_clips_of_the_carried_weapon() {
    let install = Install::open();
    let script = whole_script();
    let frames = record(&install, TEN_MM, &script);
    write_csv(&frames);
    print_motion_table(&frames, &script);
    let failures: Vec<String> = script
        .iter()
        .filter_map(|phase| {
            let missing = missing(&frames, phase);
            (!missing.is_empty()).then(|| format!("{}: never ran {missing:?}", phase.name))
        })
        .collect();
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn turning_offsets_the_weapon_towards_the_side_turned_to() {
    let install = Install::open();
    for (side, rate, offset) in [
        ("left", -TURN_RATE, TURN_LEFT_CLIP),
        ("right", TURN_RATE, TURN_RIGHT_CLIP),
    ] {
        let turn = phase("turn", 2.0, still()).turning(Vec2::new(rate, 0.0));
        let frames = record(&install, TEN_MM, &[turn]);
        let late = &frames[frames.len() / 2..];
        assert!(
            late.iter().all(|frame| frame.runs(offset)),
            "turning {side} does not keep the weapon offset with {offset}"
        );
    }
}

#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn turning_jiggles_the_weapon_of_the_side_turned_to() {
    let install = Install::open();
    for (side, rate, jiggle, other_jiggle) in [
        (
            "left",
            -TURN_RATE,
            TURN_LEFT_JIGGLE_CLIP,
            TURN_RIGHT_JIGGLE_CLIP,
        ),
        (
            "right",
            TURN_RATE,
            TURN_RIGHT_JIGGLE_CLIP,
            TURN_LEFT_JIGGLE_CLIP,
        ),
    ] {
        let turn = phase("turn", 4.0, still()).turning(Vec2::new(rate, 0.0));
        let frames = record(&install, TEN_MM, &[turn]);
        assert!(
            frames.iter().any(|frame| frame.runs(jiggle)),
            "turning {side} never jiggled the weapon with {jiggle}"
        );
        assert!(
            !frames.iter().any(|frame| frame.runs(other_jiggle)),
            "turning {side} jiggled the weapon with {other_jiggle}"
        );
    }
}

/// Focal length in pixels of the 1600x900 comparison captures at the 80 degree first-person
/// field of view.
fn capture_focal_px() -> f32 {
    800.0 / 40.0_f32.to_radians().tan()
}

/// Where a point relative to the Camera joint lands on the capture, in pixels right and down from
/// the centre.
fn on_capture(in_view: Vec3) -> Vec2 {
    let focal = capture_focal_px();
    Vec2::new(in_view.x, -in_view.y) * focal / -in_view.z
}

/// One drawn frame of a look from rest.
struct LookFrame {
    /// The WEAPON joint relative to the Camera joint.
    weapon: Vec3,
    variables: [f32; WATCHED.len()],
    graph_events: Vec<String>,
}

/// `frames` drawn frames of `frame_seconds` in each of which the view turns by `frame_turn`
/// (radians, yaw right and pitch up), from a player holding the 10mm ready.
fn look_from_rest(
    install: &Install,
    frame_turn: Vec2,
    frame_seconds: f32,
    frames: usize,
) -> Vec<LookFrame> {
    let joints = Joints::new(install);
    let dressed = player_with_dev_equip(install, TEN_MM);
    assert_gun_ready("dev equip", &dressed);
    let mut sim = dressed.sim;
    let mut look = Vec2::ZERO;
    (0..frames)
        .map(|_| {
            look += frame_turn;
            sim.apply(SimCommand::SetPlayerInput(PlayerInput {
                yaw: look.x,
                pitch: look.y,
                ..still()
            }));
            sim.tick(frame_seconds);
            LookFrame {
                weapon: joints.weapon_in_view(&sim).0,
                variables: WATCHED.map(|name| sim.player_graph_variable(name).unwrap_or(f32::NAN)),
                graph_events: sim.player_graph_events(),
            }
        })
        .collect()
}

/// The turn and pitch clips are `ADDITIVE` and move only COM, whose rest rotation is 90 degrees
/// about z, so their shift lands where it does on screen only if it turns with the joint. The
/// expected offsets are the forward kinematics of the clips' end poses on the first-person rig
/// under that rule (`self-animation_turn-implementation-plan.md`, step 1); their directions match
/// vanilla's turns and pitches. 40 graph units are 8 mouse counts per drawn frame at
/// `fMouseHeadingNormalizeMax` 20.
#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn a_settled_look_offset_moves_the_10mm_where_its_turn_and_pitch_clips_put_it() {
    const SETTLE_FRAMES: usize = 150;
    const LOOK_UNITS: f32 = 40.0;
    const LOOK_COUNTS: f32 = 8.0;
    const TURN_DAMPED: usize = 1;
    const PITCH_DAMPED: usize = 3;
    let install = Install::open();
    let mouse_look = install.mouse_look();
    let turn = |counts_right_up: Vec2| mouse_look.view_turn_of_counts(counts_right_up);
    let settled = |frame_turn: Vec2| {
        look_from_rest(&install, frame_turn, NOMINAL_FRAME_SECONDS, SETTLE_FRAMES)
            .pop()
            .expect("frames")
    };
    let rest = on_capture(settled(Vec2::ZERO).weapon);
    let mut failures = Vec::new();
    for (name, frame_turn, damped, expected) in [
        (
            "turn right",
            turn(Vec2::new(LOOK_COUNTS, 0.0)),
            (TURN_DAMPED, LOOK_UNITS),
            Vec2::new(18.2, -6.5),
        ),
        (
            "turn left",
            turn(Vec2::new(-LOOK_COUNTS, 0.0)),
            (TURN_DAMPED, -LOOK_UNITS),
            Vec2::new(-8.0, -3.8),
        ),
        (
            "pitch up",
            turn(Vec2::new(0.0, LOOK_COUNTS)),
            (PITCH_DAMPED, LOOK_UNITS),
            Vec2::new(0.2, -7.6),
        ),
        (
            "pitch down",
            turn(Vec2::new(0.0, -LOOK_COUNTS)),
            (PITCH_DAMPED, -LOOK_UNITS),
            Vec2::new(-0.7, 1.3),
        ),
    ] {
        let last = settled(frame_turn);
        let (index, settled) = damped;
        assert!(
            (last.variables[index] - settled).abs() < 0.01 * LOOK_UNITS,
            "{name}: {} has not settled at {settled}: {:?}",
            WATCHED[index],
            last.variables
        );
        let offset = on_capture(last.weapon) - rest;
        let tolerance = (expected.abs() * 0.1).max(Vec2::splat(0.5));
        eprintln!("{name}: offset {offset} px, expected {expected} px");
        if (offset - expected).abs().cmpgt(tolerance).any() {
            failures.push(format!(
                "{name}: offset {offset} px, expected {expected} px within {tolerance}"
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The 10mm graph's own look damper on a turn of 2.5 degrees per drawn frame, 22 mouse counts,
/// clipped: vanilla's `TurnDeltaSmoothedDamped` overshot to 121.388 at the damper's 30th update
/// and stood at 99.830 at its 79th, logged from its graph in the running game (graph probe,
/// trial T270, `fControllerXRaw` 100 throughout).
#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn a_clipped_turn_damps_as_vanillas_logged_look_variables() {
    const RAW: usize = 0;
    const DAMPED: usize = 1;
    let install = Install::open();
    let variables: Vec<_> = look_from_rest(
        &install,
        Vec2::new(2.5_f32.to_radians(), 0.0),
        NOMINAL_FRAME_SECONDS,
        80,
    )
    .into_iter()
    .map(|frame| frame.variables)
    .collect();
    assert!(
        variables
            .iter()
            .all(|frame| (frame[RAW] - 100.0).abs() < 1e-3),
        "{variables:?}"
    );
    for (update, logged) in [(30, 121.388), (79, 99.830)] {
        let damped = variables[update - 1][DAMPED];
        assert!(
            (damped - logged).abs() < 1e-3,
            "update {update}: {damped}, logged {logged}"
        );
    }
}

/// The drawn frames (indices into `steps`, each the step into a frame) whose step is about 0
/// between two clear steps the same way: the weapon froze for a frame and then caught up.
fn frozen_frames(steps: &[Vec2]) -> Vec<usize> {
    /// A frozen step moves less than this share of the smaller step around it.
    const FROZEN_SHARE: f32 = 0.25;
    /// Steps around a frozen one move at least this far on the capture, pixels.
    const CLEAR_STEP_PX: f32 = 0.5;
    (1..steps.len().saturating_sub(1))
        .filter(|&k| {
            let (before, step, after) = (steps[k - 1], steps[k], steps[k + 1]);
            let smaller = before.length().min(after.length());
            before.dot(after) > 0.0
                && smaller >= CLEAR_STEP_PX
                && step.length() < FROZEN_SHARE * smaller
        })
        .collect()
}

/// At the start of a fast right turn vanilla's 10mm moves in every drawn frame, at 30 and 40 frames
/// per second and through `jiggleStop` (`turn_input` trials T180, T360, T180-30 and T360-30, no
/// stalled frame in the first 30). The engine froze it for
/// one frame whenever the graph raised an event: the event rounds took the look damper's output of
/// the same tick, a step early, so the next frame had no step left. The right look clip raises
/// `jiggleTurnRightEffect` in the third frame, and the right jiggle raises `jiggleStop` later.
#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn a_fast_right_turn_moves_the_10mm_in_every_frame_also_when_the_graph_raises_an_event() {
    const FRAME_SECONDS: f32 = 1.0 / 30.0;
    const FRAMES: usize = 30;
    /// More than `fMouseHeadingNormalizeMax` (20) counts per frame: `fControllerXRaw` 100 from
    /// the first frame on.
    const COUNTS: f32 = 30.0;
    const RAW: usize = 0;
    let install = Install::open();
    let frame_turn = install
        .mouse_look()
        .view_turn_of_counts(Vec2::new(COUNTS, 0.0));
    let frames = look_from_rest(&install, frame_turn, FRAME_SECONDS, FRAMES);
    assert!(
        frames
            .iter()
            .all(|frame| (frame.variables[RAW] - 100.0).abs() < 1e-3),
        "the turn does not saturate fControllerXRaw"
    );
    let raised_in = |event: &str| {
        frames
            .iter()
            .position(|frame| frame.graph_events.iter().any(|raised| raised == event))
            .unwrap_or_else(|| panic!("{event} is never raised"))
    };
    let event_frames = [
        ("jiggleTurnRightEffect", raised_in("jiggleTurnRightEffect")),
        ("jiggleStop", raised_in("jiggleStop")),
    ];
    let steps: Vec<Vec2> = frames
        .windows(2)
        .map(|pair| on_capture(pair[1].weapon) - on_capture(pair[0].weapon))
        .collect();
    let step_lengths: Vec<String> = steps
        .iter()
        .map(|step| format!("{:.2}", step.length()))
        .collect();
    eprintln!("events {event_frames:?}, steps px {step_lengths:?}");
    for (event, frame) in event_frames {
        assert!(
            (2..FRAMES - 2).contains(&frame),
            "{event} in frame {frame}, outside the steps checked around it"
        );
    }
    let frozen = frozen_frames(&steps);
    assert!(
        frozen.is_empty(),
        "the weapon froze in the steps {frozen:?} (events {event_frames:?}): {step_lengths:?}"
    );
}

#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn a_weapon_equipped_while_sneaking_is_held_in_the_sneak_stance() {
    let install = Install::open();
    let dressed = player_with_pipboy_equip_holding(&install, TEN_MM, sneaking(still()));
    assert_gun_ready("equip while sneaking", &dressed);
    let states = state_names(&dressed.sim);
    assert!(
        states.iter().any(|state| state == SNEAK_STATE),
        "the weapon equipped while sneaking is not held in {SNEAK_STATE}: {states:?}"
    );
}

/// The hunting rifle's jump clips are `ADDITIVE_DEPRECATED`. Vanilla's rifle stays in view through
/// a jump (suite-a, jump job seg03: at most 51 px from rest); with the clips' shifts added
/// unturned the rifle left the bottom of the capture before and after the landing. The point
/// followed is the one vanilla's tracker box centred on, fixed to the WEAPON joint.
#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn the_hunting_rifle_stays_in_view_through_a_jump_in_place() {
    const HUNTING_RIFLE: &str = "04F46A:Fallout4.esm";
    const CAPTURE_PX: Vec2 = Vec2::new(1600.0, 900.0);
    const TRACKED_PX: Vec2 = Vec2::new(1145.0, 740.0);
    let install = Install::open();
    let script = [
        phase("idle", 1.0, still()),
        phase("jump", 0.1, jumping(still())),
        phase("jump-air", 2.5, still()).expecting(&[JUMP_FALL_CLIP, JUMP_LAND_CLIP]),
    ];
    let frames = record(&install, HUNTING_RIFLE, &script);
    let missing = missing(&frames, &script[2]);
    assert!(missing.is_empty(), "the jump never ran {missing:?}");
    let rest = frames_of(&frames, "idle").last().expect("idle frames");
    let depth = -rest.weapon.z;
    let lateral = (TRACKED_PX - CAPTURE_PX / 2.0) * depth / capture_focal_px();
    let tracked = Vec3::new(lateral.x, -lateral.y, -depth);
    let on_weapon = rest.weapon_rotation.inverse() * (tracked - rest.weapon);
    let out_of_view: Vec<String> = frames
        .iter()
        .filter_map(|frame| {
            let centred = on_capture(frame.weapon + frame.weapon_rotation * on_weapon);
            let px = centred + CAPTURE_PX / 2.0;
            let shown = px.cmpge(Vec2::ZERO).all() && px.cmple(CAPTURE_PX).all();
            (!shown).then(|| format!("{} {:.3} s: {px}", frame.phase, frame.time))
        })
        .collect();
    assert!(out_of_view.is_empty(), "{out_of_view:#?}");
}
