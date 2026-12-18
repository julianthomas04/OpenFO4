//! The `Camera Control` channel the first-person pose carries while the player sprints, on the
//! real graphs and clips of a converted installation: its held value per weapon, asserted against
//! the clips, and the blend with which the graph enters and leaves the sprint state, printed for
//! inspection. Run with
//! `OPENFO4_INSTALL_DIR=<install> cargo test --lib real_install_camera_control -- --ignored --nocapture`.

use glam::Vec2;

use super::real_install_self_animation::{
    Install, TEN_MM, animated_player, player_with_dev_equip, state_names,
};
use crate::anim::skeleton::Skeleton;
use crate::sim::commands::PlayerInput;
use crate::sim::test_world::{SPAWN_AT, spawned_at};
use crate::sim::{FIXED_DT, SimCommand, SimWorld};

const HUNTING_RIFLE: &str = "04F46A:Fallout4.esm";
/// The sprint state of the armed graphs and of the unarmed one.
const SPRINT_STATES: [&str; 2] = ["Sprint", "MTSprintState"];
const CHANNEL_JOINT: &str = "Camera Control";
/// Clip values of the channel while sprinting, read from the clips (`Pistol/WPNSprint` 0.9514,
/// `HuntingRifle/WPNSprint` 0.9518).
const HELD_TOLERANCE: f32 = 0.002;
const RUN_UP_SECONDS: f32 = 3.0;
const SPRINT_SECONDS: f32 = 2.0;
const STILL_SECONDS: f32 = 2.0;

fn sprinting() -> PlayerInput {
    PlayerInput {
        sprint: true,
        move_dir: Vec2::Y,
        ..PlayerInput::default()
    }
}

fn running() -> PlayerInput {
    PlayerInput {
        move_dir: Vec2::Y,
        ..PlayerInput::default()
    }
}

/// One tick of the sprint script.
struct Sample {
    time: f32,
    channel: f32,
    sprint_state: bool,
}

struct Channel {
    skeleton: Skeleton,
    joint: usize,
}

impl Channel {
    fn new(install: &Install) -> Self {
        let skeleton = install.skeleton();
        let joint = usize::from(
            skeleton
                .index_of(CHANNEL_JOINT)
                .expect("Camera Control joint"),
        );
        Self { skeleton, joint }
    }

    fn read(&self, sim: &SimWorld) -> f32 {
        let mut local = Vec::new();
        let pose = sim.player_pose(&mut local).expect("a pose");
        assert_eq!(pose.len(), self.skeleton.len());
        pose[self.joint].translation.y
    }
}

/// Holds `input` for `seconds`, appending a sample per tick; `time` counts from the start of the
/// script, which is the tick before the first input.
fn hold(
    sim: &mut SimWorld,
    channel: &Channel,
    input: PlayerInput,
    seconds: f32,
    samples: &mut Vec<Sample>,
) {
    sim.apply(SimCommand::SetPlayerInput(input));
    for _ in 0..(seconds / FIXED_DT).round() as usize {
        sim.tick(FIXED_DT);
        let time = samples.last().map_or(FIXED_DT, |last| last.time + FIXED_DT);
        samples.push(Sample {
            time,
            channel: channel.read(sim),
            sprint_state: state_names(sim)
                .iter()
                .any(|state| SPRINT_STATES.contains(&state.as_str())),
        });
    }
}

/// Still, then run, sprint with `release` (what is held after the sprint), and still again.
/// Returns the samples and the times the sprint keys went down and `release` was applied.
fn script(mut sim: SimWorld, channel: &Channel, release: PlayerInput) -> (Vec<Sample>, f32, f32) {
    let mut samples = Vec::new();
    hold(&mut sim, channel, running(), RUN_UP_SECONDS, &mut samples);
    let pressed = samples.last().map_or(0.0, |last| last.time);
    hold(&mut sim, channel, sprinting(), SPRINT_SECONDS, &mut samples);
    let released = samples.last().map_or(0.0, |last| last.time);
    hold(&mut sim, channel, release, STILL_SECONDS, &mut samples);
    (samples, pressed, released)
}

fn held_value(samples: &[Sample], from: f32, to: f32) -> f32 {
    let held: Vec<f32> = samples
        .iter()
        .filter(|sample| sample.time > from && sample.time <= to)
        .map(|sample| sample.channel)
        .collect();
    held.iter().sum::<f32>() / held.len() as f32
}

/// Seconds after `from` until the channel first leaves `fraction` of the way between `start` and
/// `end`, `fraction` in 0..1.
fn seconds_to(samples: &[Sample], from: f32, start: f32, end: f32, fraction: f32) -> f32 {
    let level = start + (end - start) * fraction;
    samples
        .iter()
        .filter(|sample| sample.time > from)
        .find(|sample| (sample.channel - level) * (end - start).signum() >= 0.0)
        .map_or(f32::NAN, |sample| sample.time - from)
}

fn report(what: &str, samples: &[Sample], pressed: f32, released: f32) {
    let rest = held_value(samples, 0.0, pressed);
    let held = held_value(samples, released - 0.5, released);
    eprintln!("{what}: rest {rest:.4}, held {held:.4}");
    for sample in samples
        .iter()
        .filter(|s| (s.time - pressed).abs() < 0.5 || (s.time - released).abs() < 0.5)
    {
        eprintln!(
            "    t {:+.3}/{:+.3} ch {:.4} {}",
            sample.time - pressed,
            sample.time - released,
            sample.channel,
            sample.sprint_state
        );
    }
    for fraction in [0.01, 0.25, 0.5, 0.75, 0.99] {
        eprintln!(
            "  in {fraction:.2}: {:.3} s after the press; out {fraction:.2}: {:.3} s after the release",
            seconds_to(samples, pressed, rest, held, fraction),
            seconds_to(samples, released, held, rest, fraction),
        );
    }
}

fn weapon_script(
    install: &Install,
    weapon: Option<&str>,
    release: PlayerInput,
) -> (Vec<Sample>, f32, f32) {
    let channel = Channel::new(install);
    let mut sim = if let Some(weapon) = weapon {
        player_with_dev_equip(install, weapon).sim
    } else {
        let mut sim = spawned_at(animated_player(install), SPAWN_AT);
        for _ in 0..(6.0 / FIXED_DT) as usize {
            sim.tick(FIXED_DT);
        }
        sim
    };
    crate::sim::test_world::add_flat_cells_around(&mut sim, 2);
    script(sim, &channel, release)
}

#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn the_sprint_channel_of_each_weapon_holds_the_clips_value_while_the_graph_sprints() {
    let install = Install::open();
    for (what, weapon, expected) in [
        ("10mm", Some(TEN_MM), 0.9514),
        ("hunting rifle", Some(HUNTING_RIFLE), 0.9518),
        ("unarmed", None, f32::NAN),
    ] {
        let (samples, pressed, released) = weapon_script(&install, weapon, running());
        report(what, &samples, pressed, released);
        assert!(
            samples.iter().any(|sample| sample.sprint_state),
            "{what}: the graph never entered a sprint state {SPRINT_STATES:?}"
        );
        if expected.is_finite() {
            let held = held_value(&samples, released - 0.5, released);
            assert!(
                (held - expected).abs() < HELD_TOLERANCE,
                "{what}: held {held}, clip {expected}"
            );
        }
    }
}
