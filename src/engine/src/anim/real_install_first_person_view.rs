//! The first-person view follows the animated `Camera` bone in every clip, not only while the
//! Pip-Boy is up, checked on the real graphs and clip packs of a converted installation:
//! `OPENFO4_INSTALL_DIR=<install> cargo test --lib real_install_first_person_view -- --ignored --nocapture`.

use glam::{Mat4, Quat, Vec3};

use super::binding::ClipBinding;
use super::clip::Clip;
use super::pose::local_to_model;
use super::real_install_self_animation::{Install, TEN_MM, animated_player, player_with_dev_equip};
use super::sampler::{ClipCursors, sample};
use super::skeleton::{Skeleton, Trs};
use crate::rendering::first_person::body::{BodyView, FollowedView, followed_view};
use crate::sim::pipboy::PipBoyPresence;
use crate::sim::test_world::{SPAWN_AT, spawned_at};
use crate::sim::{FIXED_DT, SimCommand, SimWorld, look_direction};

const CAMERA_JOINT: &str = "Camera";
const DRAW_CLIP: &str = r"Animations\44Pistol\WPNEquip.hkt";
const HOLSTER_CLIP: &str = r"Animations\44Pistol\WPNUnEquip.hkt";
const DRAW_CLIP_NAME: &str = "WPNEquip";
const HOLSTER_CLIP_NAME: &str = "WPNUnEquip";
/// The comparison captures' window and the field of view the world is drawn with in them.
const CAPTURE_HEIGHT_PX: f32 = 900.0;
const CAPTURE_VERTICAL_FOV_DEGREES: f32 = 50.534;
/// Degrees the view may differ from the clip's `Camera` bone: the graph adds idle, jiggle and
/// sway clips to the draw's pose that the clip alone does not have.
const FORWARD_KINEMATICS_TOLERANCE_DEGREES: f32 = 0.05;
/// Pixels the view's peaks may differ from the original's (twice the 2.71 px rms of the fit of
/// the camera bone to the whole view's motion), measured on the 10mm draw and holster in the
/// comparison captures (`self-animation_comparison-suite-b.md`, S11 and S12): the
/// view moves -20.4 and +19.3 px sideways and -16.5 and +17.4 px vertically in the draw, and dips
/// 19.2 px (1.15 degrees) in the holster.
const CAPTURE_PEAK_TOLERANCE_PX: f32 = 5.0;
const DRAW_PEAKS_PX: PeaksPx = PeaksPx {
    sideways: (-20.4, 19.3),
    vertical: (-16.5, 17.4),
};
const HOLSTER_DIP_PX: f32 = 19.2;
const YAW: f32 = 0.8;
const PITCH: f32 = 0.4;
/// Clip times the draw's view is compared with the clip at, once the 0.2 s blend of the weapon
/// graph's entry transition (`weapEquip` in `GunBehavior`) has ended.
const DRAW_CLIP_TIMES: [f32; 5] = [0.25, 0.3, 0.5, 0.7, 0.9];
/// Clip times the holster's view is compared with the clip at, once its 0.25 s blend has ended.
const HOLSTER_CLIP_TIMES: [f32; 4] = [0.3, 0.45, 0.6, 0.75];

struct PeaksPx {
    sideways: (f32, f32),
    vertical: (f32, f32),
}

struct CameraRig {
    skeleton: Skeleton,
    joint: usize,
    rest: Mat4,
}

impl CameraRig {
    fn new(install: &Install) -> Self {
        let skeleton = install.skeleton();
        let joint = usize::from(skeleton.index_of(CAMERA_JOINT).expect("Camera joint"));
        let rest = crate::anim::character_assets::rest_model_pose(&skeleton)
            .expect("rest pose of the skeleton")[joint];
        Self {
            skeleton,
            joint,
            rest,
        }
    }

    fn bone(&self, local: &[Trs]) -> Mat4 {
        let mut model = vec![Mat4::IDENTITY; self.skeleton.len()];
        local_to_model(&self.skeleton, local, &mut model).expect("pose of the skeleton");
        model[self.joint]
    }

    /// The view the renderer takes from the sim's player pose this tick, looking along the
    /// `YAW` and `pitch`.
    fn view_of(&self, sim: &SimWorld, pitch: f32) -> FollowedView {
        let mut local = Vec::new();
        let local = sim.player_pose(&mut local).expect("a pose");
        let view = BodyView {
            eye: sim.player_eye().expect("a placed player"),
            yaw: YAW,
            pitch,
            eye_drop: sim.player_eye_drop(),
        };
        followed_view(&view, self.rest, self.bone(local), 0.0).1
    }

    /// The `Camera` bone of `clip` alone at `time`, the others at rest.
    fn clip_bone(&self, clip: &Clip, time: f32) -> Mat4 {
        let binding = ClipBinding::resolve(clip, &self.skeleton).expect("the clip binds");
        let mut pose = self.skeleton.rest_pose().to_vec();
        sample(clip, &binding, &mut ClipCursors::new(clip), time, &mut pose)
            .expect("the clip samples");
        self.bone(&pose)
    }
}

#[derive(Clone, Copy, Debug)]
struct ViewTurn {
    pitch: f32,
    yaw: f32,
    angle: f32,
}

impl ViewTurn {
    fn of(forward: Vec3) -> Self {
        let look = look_direction(YAW, PITCH);
        let pitch = forward.y.asin() - look.y.asin();
        let yaw = -(forward.z.atan2(forward.x) - look.z.atan2(look.x));
        Self {
            pitch: pitch.to_degrees(),
            yaw: yaw.to_degrees(),
            angle: forward.dot(look).clamp(-1.0, 1.0).acos().to_degrees(),
        }
    }

    fn px(degrees: f32) -> f32 {
        CAPTURE_HEIGHT_PX / 2.0 / (CAPTURE_VERTICAL_FOV_DEGREES.to_radians() / 2.0).tan()
            * degrees.to_radians().tan()
    }
}

/// The deviation of `bone` from the rest pose's forward, in degrees: what the clip alone turns
/// the view by.
fn forward_turn_degrees(rig: &CameraRig, bone: Mat4) -> f32 {
    let (_, rotation, _) = bone.to_scale_rotation_translation();
    let (_, rest, _) = rig.rest.to_scale_rotation_translation();
    let turn: Quat = rotation * rest.inverse();
    (turn * Vec3::NEG_Z)
        .dot(Vec3::NEG_Z)
        .clamp(-1.0, 1.0)
        .acos()
        .to_degrees()
}

fn clip_time(sim: &SimWorld, name: &str) -> Option<f32> {
    sim.player_active_clip_states()
        .into_iter()
        .find(|clip| clip.name.as_deref() == Some(name))
        .map(|clip| clip.time)
}

/// A view and the time into `clip` it was taken at.
struct Sample {
    clip_time: f32,
    view: ViewTurn,
}

/// Ticks `sim` for `seconds`, taking the view at every tick the clip `name` plays.
fn view_during(sim: &mut SimWorld, rig: &CameraRig, name: &str, seconds: f32) -> Vec<Sample> {
    assert_eq!(
        sim.pipboy_presence(),
        PipBoyPresence::Down,
        "the Pip-Boy is down"
    );
    let mut samples = Vec::new();
    for _ in 0..(seconds / FIXED_DT).round() as usize {
        sim.tick(FIXED_DT);
        if let Some(time) = clip_time(sim, name) {
            samples.push(Sample {
                clip_time: time,
                view: ViewTurn::of(rig.view_of(sim, PITCH).pose.forward),
            });
        }
    }
    samples
}

fn tick(sim: &mut SimWorld, seconds: f32) {
    for _ in 0..(seconds / FIXED_DT).round() as usize {
        sim.tick(FIXED_DT);
    }
}

fn tap_ready(sim: &mut SimWorld) {
    sim.apply(SimCommand::ReadyWeapon { pressed: true });
    sim.apply(SimCommand::ReadyWeapon { pressed: false });
}

fn extremes(values: impl Iterator<Item = f32>) -> (f32, f32) {
    values.fold((f32::MAX, f32::MIN), |(min, max), value| {
        (min.min(value), max.max(value))
    })
}

fn nearest(samples: &[Sample], time: f32) -> &Sample {
    samples
        .iter()
        .min_by(|a, b| {
            (a.clip_time - time)
                .abs()
                .total_cmp(&(b.clip_time - time).abs())
        })
        .expect("samples")
}

#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn the_view_follows_the_10mms_draw_clip_camera_bone_with_the_pipboy_down() {
    let install = Install::open();
    let rig = CameraRig::new(&install);
    let clip = install.weapon_clip(TEN_MM, DRAW_CLIP);
    let mut sim = player_with_dev_equip(&install, TEN_MM).sim;
    sim.apply(SimCommand::SetWeaponDrawn(false));
    tick(&mut sim, 2.0);

    tap_ready(&mut sim);
    let samples = view_during(&mut sim, &rig, DRAW_CLIP_NAME, 1.0);

    let mut largest_clip_turn = 0.0_f32;
    for time in DRAW_CLIP_TIMES {
        let at = nearest(&samples, time);
        let expected = forward_turn_degrees(&rig, rig.clip_bone(&clip, at.clip_time));
        largest_clip_turn = largest_clip_turn.max(expected);
        eprintln!(
            "draw clip {:.3} s: view {:.3} degrees from the look, clip's Camera bone {expected:.3}",
            at.clip_time, at.view.angle
        );
        assert!(
            (at.view.angle - expected).abs() <= FORWARD_KINEMATICS_TOLERANCE_DEGREES,
            "at {:.3} s the view is {:.3} degrees from the look, the clip's bone {expected:.3}",
            at.clip_time,
            at.view.angle
        );
    }
    assert!(
        largest_clip_turn > 0.8,
        "the draw clip's camera must move the view by degrees for this to mean anything: {largest_clip_turn}"
    );

    let sideways = extremes(samples.iter().map(|s| ViewTurn::px(s.view.yaw)));
    let vertical = extremes(samples.iter().map(|s| ViewTurn::px(s.view.pitch)));
    eprintln!("draw view peaks: sideways {sideways:?} px, vertical {vertical:?} px");
    for (name, got, measured) in [
        ("left", sideways.0, DRAW_PEAKS_PX.sideways.0),
        ("right", sideways.1, DRAW_PEAKS_PX.sideways.1),
        ("down", vertical.0, DRAW_PEAKS_PX.vertical.0),
        ("up", vertical.1, DRAW_PEAKS_PX.vertical.1),
    ] {
        assert!(
            (got.abs() - measured.abs()).abs() <= CAPTURE_PEAK_TOLERANCE_PX,
            "{name}: the view peaks at {got} px, the original's at {measured} px"
        );
    }
}

#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn the_view_dips_with_the_10mms_holster_clip_camera_bone_with_the_pipboy_down() {
    let install = Install::open();
    let rig = CameraRig::new(&install);
    let clip = install.weapon_clip(TEN_MM, HOLSTER_CLIP);
    let mut sim = player_with_dev_equip(&install, TEN_MM).sim;
    sim.apply(SimCommand::SetWeaponDrawn(false));
    let samples = view_during(&mut sim, &rig, HOLSTER_CLIP_NAME, 1.5);

    let mut largest_clip_turn = 0.0_f32;
    for time in HOLSTER_CLIP_TIMES {
        let at = nearest(&samples, time);
        let expected = forward_turn_degrees(&rig, rig.clip_bone(&clip, at.clip_time));
        largest_clip_turn = largest_clip_turn.max(expected);
        assert!(
            (at.view.angle - expected).abs() <= FORWARD_KINEMATICS_TOLERANCE_DEGREES,
            "at {:.3} s the view is {:.3} degrees from the look, the clip's bone {expected:.3}",
            at.clip_time,
            at.view.angle
        );
    }
    assert!(largest_clip_turn > 0.8, "{largest_clip_turn}");
    let dip = extremes(samples.iter().map(|s| ViewTurn::px(s.view.pitch))).0;
    eprintln!("holster view dip: {dip} px");
    assert!(
        (dip.abs() - HOLSTER_DIP_PX).abs() <= CAPTURE_PEAK_TOLERANCE_PX,
        "the view dips {dip} px, the original's {HOLSTER_DIP_PX} px"
    );
}

/// The holster is entered from the ready state through `blend_0.25s`: while it runs, the pose is
/// the blend of the ready pose and the clip's, and the view takes that and not the clip's raw
/// camera.
#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn the_view_takes_the_blended_pose_while_the_holster_blends_in_and_not_the_clips_raw_camera() {
    const BLENDING_CLIP_TIME: f32 = 0.15;
    let install = Install::open();
    let rig = CameraRig::new(&install);
    let clip = install.weapon_clip(TEN_MM, HOLSTER_CLIP);
    let mut sim = player_with_dev_equip(&install, TEN_MM).sim;
    sim.apply(SimCommand::SetWeaponDrawn(false));
    let samples = view_during(&mut sim, &rig, HOLSTER_CLIP_NAME, 1.5);

    let at = nearest(&samples, BLENDING_CLIP_TIME);
    let raw = forward_turn_degrees(&rig, rig.clip_bone(&clip, at.clip_time));
    eprintln!(
        "holster clip {:.3} s: view {:.3} degrees from the look, the clip's raw camera {raw:.3}",
        at.clip_time, at.view.angle
    );
    assert!(raw > 0.1, "the clip has turned the camera by now: {raw}");
    assert!(
        at.view.angle > 0.0 && at.view.angle < raw * 0.9,
        "the view {} is not between the ready pose and the clip's {raw}",
        at.view.angle
    );
}

/// The sneak offset is a constant `Camera` translation that the sim's eye height already
/// carries from the first tick of the stance, while the graph blends it in over 0.25 s
/// (`sneakBlend`): the view's eye comes from the blended bone, easing from the old height to the
/// new instead of stepping or dropping twice.
#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn the_view_takes_the_blended_pose_of_the_sneak_transition_and_ends_at_the_sims_eye() {
    const MIN_EASING_TICKS: usize = 8;
    const MOST_STEP_SHARE: f32 = 0.2;
    const SETTLED_UNITS: f32 = 0.02;
    let install = Install::open();
    let rig = CameraRig::new(&install);
    let mut sim = spawned_at(animated_player(&install), SPAWN_AT);
    tick(&mut sim, 3.0);
    let drop = {
        sim.apply(SimCommand::SetPlayerInput(crouching(true)));
        sim.tick(FIXED_DT);
        sim.player_eye_drop()
    };
    assert!(drop > 1.0, "sneaking lowers the eye: {drop}");

    for (stance, input_crouching, from, to) in [
        ("sneaking", true, drop, 0.0),
        ("standing", false, -drop, 0.0),
    ] {
        if !input_crouching {
            tick(&mut sim, 2.0);
            sim.apply(SimCommand::SetPlayerInput(crouching(false)));
        }
        let mut offsets = Vec::new();
        for _ in 0..(1.5 / FIXED_DT) as usize {
            sim.tick(FIXED_DT);
            offsets.push(rig.view_of(&sim, 0.0).pose.eye.y - sim.player_eye().expect("eye").y);
        }
        let first = offsets[0];
        let step = offsets
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).abs())
            .fold(0.0, f32::max);
        let easing = offsets
            .iter()
            .filter(|offset| (offset.abs() > SETTLED_UNITS) && (offset.abs() < from.abs() * 0.95))
            .count();
        eprintln!(
            "{stance}: eye offset from the sim's {first:.3} to {:.3}, largest tick step {step:.3}, {easing} easing ticks",
            offsets.last().expect("ticks")
        );
        assert!(
            (first - from).abs() <= from.abs() * 0.3,
            "{stance}: the view starts where it was ({from}): {first}"
        );
        assert!(
            step <= from.abs() * MOST_STEP_SHARE,
            "{stance}: the view steps by {step} in one tick of a {from} change"
        );
        assert!(
            easing >= MIN_EASING_TICKS,
            "{stance}: only {easing} ticks between the heights"
        );
        assert!(
            (offsets.last().copied().expect("ticks") - to).abs() <= SETTLED_UNITS,
            "{stance}: the view ends at the sim's eye"
        );
    }
}

fn crouching(crouch: bool) -> crate::sim::commands::PlayerInput {
    crate::sim::commands::PlayerInput {
        crouch,
        ..Default::default()
    }
}
