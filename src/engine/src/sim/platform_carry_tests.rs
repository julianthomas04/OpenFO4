//! Characterisation of what a kinematic platform does to the player today: a real `SimWorld`, a
//! real `kinematic_position_based` deck driven through `set_kinematic_poses` once per render
//! frame, and the real player step at the fixed step. The tests pin the observed numbers; they do
//! not say what vanilla does.

use std::f32::consts::FRAC_PI_2;

use glam::{Quat, Vec2, Vec3};

use super::collision::{ColShape, PartShape};
use super::physics::test_support::animated_body_pose;
use super::player::{RADIUS, TOP_ABOVE_FEET};
use super::test_world::{Prop, hold, prop_box, prop_entity, tick, world_with};
use super::{CENTER_ABOVE_FEET, KinematicPose, PlayerInput, SimCommand, SimWorld};

const DECK_JOINT: u16 = 1;
const FRAME_RATES: [u32; 3] = [30, 60, 144];
const SETTLE_TICKS: u32 = 30;
const HOLD_AFTER_MOTION_SECONDS: f32 = 0.5;

/// The elevator's `stage3` peak, 256 game units per second.
const ELEVATOR_UP_SPEED: f32 = 25.6;
/// The elevator's `stage2` peak, 224 game units per second.
const ELEVATOR_DOWN_SPEED: f32 = 22.4;
/// The catwalk pieces' peak, 192 game units per second.
const CATWALK_SPEED: f32 = 19.2;
/// The catwalk ramp's tilt and the time it takes.
const RAMP_TILT_DEGREES: f32 = 8.0;
const RAMP_TILT_SECONDS: f32 = 1.13;
const CONSTANT_SPEED_SECONDS: f32 = 1.5;
/// The elevator's `stage3` clip length and travel; the profile is a cosine ease, a stand-in for
/// the eased keys (peak 23.7 against the clip's 25.6 engine units per second).
const EASED_SECONDS: f32 = 9.867;
const EASED_DISTANCE: f32 = 151.17;

const THICK_DECK_HALF_HEIGHT: f32 = 1.0;
/// The elevator's `Cylinder001` is about 0.3 engine units thick.
const THIN_DECK_HALF_HEIGHT: f32 = 0.15;
const DECK_HALF_EXTENT: f32 = 150.0;
const DECK_CENTRE_XZ: Vec2 = Vec2::new(200.0, -100.0);
const PLAYER_OFFSET_XZ: Vec2 = Vec2::new(30.0, -100.0);
const GROUND_TOP: f32 = 0.0;
const RISING_DECK_START_TOP: f32 = 5.0;
const LOWERING_DECK_START_TOP: f32 = 40.0;
const BURIED_DECK_START_TOP: f32 = -5.0;
const LEDGE_TOP: f32 = 60.0;
const LEDGE_RUN_UP: f32 = 1.0;
const CEILING_CLEARANCE_ABOVE_HEAD: f32 = 8.0;
const CEILING_UNDERSIDE: f32 =
    RISING_DECK_START_TOP + TOP_ABOVE_FEET + CEILING_CLEARANCE_ABOVE_HEAD;
/// Forward input along +z.
const WALK_YAW: f32 = FRAC_PI_2;
const CEILING_HALF_HEIGHT: f32 = 1.0;
const SHOVING_WALL_HALF: Vec3 = Vec3::new(3.0, 6.0, DECK_HALF_EXTENT);
const SHOVING_WALL_GAP: f32 = 5.0;
/// The player counts as shoved once it has moved this far along x.
const SHOVE_MOVED_AT_LEAST: f32 = 0.001;
/// A falling player counts as landed once its soles are this close to the deck surface.
const LANDING_REACH: f32 = 0.5;
const JUMP_HOLD_SECONDS: f32 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Motion {
    Up,
    Down,
    Sideways,
    Tilt,
    Eased,
}

impl Motion {
    fn seconds(self) -> f32 {
        match self {
            Self::Up | Self::Down | Self::Sideways => CONSTANT_SPEED_SECONDS,
            Self::Tilt => RAMP_TILT_SECONDS,
            Self::Eased => EASED_SECONDS,
        }
    }

    fn offset(self, seconds: f32) -> Vec3 {
        let t = seconds.clamp(0.0, self.seconds());
        match self {
            Self::Up => Vec3::Y * ELEVATOR_UP_SPEED * t,
            Self::Down => -Vec3::Y * ELEVATOR_DOWN_SPEED * t,
            Self::Sideways => Vec3::X * CATWALK_SPEED * t,
            Self::Tilt => Vec3::ZERO,
            Self::Eased => {
                let eased = (1.0 - (std::f32::consts::PI * t / EASED_SECONDS).cos()) / 2.0;
                Vec3::Y * EASED_DISTANCE * eased
            }
        }
    }

    fn rotation(self, seconds: f32) -> Quat {
        match self {
            Self::Tilt => {
                let progress = (seconds / RAMP_TILT_SECONDS).clamp(0.0, 1.0);
                Quat::from_rotation_z(RAMP_TILT_DEGREES.to_radians() * progress)
            }
            _ => Quat::IDENTITY,
        }
    }

    fn start_top(self) -> f32 {
        match self {
            Self::Down => LOWERING_DECK_START_TOP,
            _ => RISING_DECK_START_TOP,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Layout {
    /// The player starts on the deck.
    OnDeck,
    /// The deck starts below the ground and rises through the floor under the player.
    FromBelow,
    /// The player walks off a ledge onto the deck.
    Ledge,
    /// A static ceiling over the deck.
    Ceiling,
    /// A tall wall of a deck moves into the player standing on the ground.
    SideShove,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Behaviour {
    Standing,
    Walking,
    Jumping,
}

#[derive(Clone, Copy, Debug)]
struct Scenario {
    motion: Motion,
    layout: Layout,
    behaviour: Behaviour,
    deck_half_height: f32,
    fps: u32,
}

impl Scenario {
    fn new(motion: Motion, layout: Layout, behaviour: Behaviour, fps: u32) -> Self {
        Self {
            motion,
            layout,
            behaviour,
            deck_half_height: THICK_DECK_HALF_HEIGHT,
            fps,
        }
    }

    fn thin(self) -> Self {
        Self {
            deck_half_height: THIN_DECK_HALF_HEIGHT,
            ..self
        }
    }

    fn deck_half(self) -> Vec3 {
        match self.layout {
            Layout::SideShove => SHOVING_WALL_HALF,
            _ => Vec3::new(DECK_HALF_EXTENT, self.deck_half_height, DECK_HALF_EXTENT),
        }
    }

    fn deck_start_centre(self) -> Vec3 {
        match self.layout {
            Layout::SideShove => Vec3::new(
                self.player_xz().x - RADIUS - SHOVING_WALL_GAP - SHOVING_WALL_HALF.x,
                SHOVING_WALL_HALF.y,
                DECK_CENTRE_XZ.y,
            ),
            Layout::FromBelow => Vec3::new(
                DECK_CENTRE_XZ.x,
                BURIED_DECK_START_TOP - self.deck_half_height,
                DECK_CENTRE_XZ.y,
            ),
            _ => Vec3::new(
                DECK_CENTRE_XZ.x,
                self.motion.start_top() - self.deck_half_height,
                DECK_CENTRE_XZ.y,
            ),
        }
    }

    fn player_xz(self) -> Vec2 {
        match self.layout {
            Layout::Ledge => Vec2::new(
                DECK_CENTRE_XZ.x,
                DECK_CENTRE_XZ.y - DECK_HALF_EXTENT - LEDGE_RUN_UP,
            ),
            Layout::SideShove => DECK_CENTRE_XZ + Vec2::new(30.0, 0.0),
            _ => DECK_CENTRE_XZ + PLAYER_OFFSET_XZ * Vec2::new(1.0, 0.0),
        }
    }

    fn deck_pose(self, seconds: f32) -> (Vec3, Quat) {
        (
            self.deck_start_centre() + self.motion.offset(seconds),
            self.motion.rotation(seconds),
        )
    }

    fn props(self) -> Vec<Prop> {
        let deck = Prop {
            shape: PartShape {
                shape: ColShape::Box {
                    center: Vec3::ZERO,
                    rotation: Quat::IDENTITY,
                    half_extents: self.deck_half(),
                },
                node: None,
                joint: Some(DECK_JOINT),
                material: 0,
            },
            ..prop_box(
                "meshes\\deck.glb",
                self.deck_start_centre(),
                self.deck_half(),
            )
        };
        let mut props = vec![deck];
        match self.layout {
            Layout::Ledge => {
                let half = Vec3::new(DECK_HALF_EXTENT, LEDGE_TOP / 2.0, DECK_HALF_EXTENT / 2.0);
                let at = Vec3::new(
                    DECK_CENTRE_XZ.x,
                    LEDGE_TOP / 2.0,
                    DECK_CENTRE_XZ.y - DECK_HALF_EXTENT - half.z,
                );
                props.push(prop_box("meshes\\ledge.glb", at, half));
            }
            Layout::Ceiling => {
                let half = Vec3::new(DECK_HALF_EXTENT, CEILING_HALF_HEIGHT, DECK_HALF_EXTENT);
                let at = Vec3::new(
                    DECK_CENTRE_XZ.x,
                    CEILING_UNDERSIDE + CEILING_HALF_HEIGHT,
                    DECK_CENTRE_XZ.y,
                );
                props.push(prop_box("meshes\\ceiling.glb", at, half));
            }
            Layout::OnDeck | Layout::FromBelow | Layout::SideShove => {}
        }
        props
    }

    fn spawn_point(self) -> Vec3 {
        let xz = self.player_xz();
        let above = match self.layout {
            Layout::Ledge => LEDGE_TOP,
            Layout::FromBelow | Layout::SideShove => GROUND_TOP,
            Layout::OnDeck | Layout::Ceiling => self.motion.start_top(),
        };
        Vec3::new(xz.x, above + 2.0, xz.y)
    }

    fn input_at(self, seconds: f32) -> PlayerInput {
        let walking = self.behaviour == Behaviour::Walking || self.layout == Layout::Ledge;
        let mid = self.motion.seconds() / 2.0;
        PlayerInput {
            move_dir: if walking { Vec2::Y } else { Vec2::ZERO },
            yaw: WALK_YAW,
            jump: self.behaviour == Behaviour::Jumping
                && (mid..mid + JUMP_HOLD_SECONDS).contains(&seconds),
            ..PlayerInput::default()
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Sample {
    seconds: f32,
    steps: u32,
    centre: Vec3,
    grounded: bool,
    deck_centre: Vec3,
    deck_rotation: Quat,
}

impl Sample {
    fn soles(&self) -> f32 {
        self.centre.y - CENTER_ABOVE_FEET
    }

    fn head(&self) -> f32 {
        self.centre.y + TOP_ABOVE_FEET - CENTER_ABOVE_FEET
    }

    /// Height of the deck's top surface above the player's column.
    fn surface_under(&self, half: Vec3) -> f32 {
        let normal = self.deck_rotation * Vec3::Y;
        let on_surface = self.deck_centre + normal * half.y;
        on_surface.y
            - (normal.x * (self.centre.x - on_surface.x)
                + normal.z * (self.centre.z - on_surface.z))
                / normal.y
    }

    fn over_deck(&self, half: Vec3) -> bool {
        (self.centre.x - self.deck_centre.x).abs() <= half.x
            && (self.centre.z - self.deck_centre.z).abs() <= half.z
    }
}

fn run(scenario: Scenario) -> Vec<Sample> {
    let mut sim = world_with(&scenario.props());
    sim.apply(SimCommand::SpawnPlayer {
        pos: scenario.spawn_point(),
    });
    tick(&mut sim, 2);
    hold(
        &mut sim,
        PlayerInput {
            yaw: WALK_YAW,
            ..PlayerInput::default()
        },
    );
    let (start_centre, start_rotation) = scenario.deck_pose(0.0);
    let initial_pose = [kinematic_pose(start_centre, start_rotation)];
    sim.set_kinematic_poses(&initial_pose);
    tick(&mut sim, SETTLE_TICKS);
    let mut samples = vec![sample(&sim, 0.0)];
    let frame_dt = 1.0 / scenario.fps as f32;
    let frames = ((scenario.motion.seconds() + HOLD_AFTER_MOTION_SECONDS) * scenario.fps as f32)
        .round() as u32;
    for frame in 1..=frames {
        let seconds = frame as f32 * frame_dt;
        let (centre, rotation) = scenario.deck_pose(seconds);
        sim.set_kinematic_poses(&[kinematic_pose(centre, rotation)]);
        hold(&mut sim, scenario.input_at(seconds));
        sim.tick(frame_dt);
        samples.push(sample(&sim, seconds));
    }
    samples
}

fn kinematic_pose(translation: Vec3, rotation: Quat) -> KinematicPose {
    KinematicPose {
        entity: prop_entity(0),
        joint: DECK_JOINT,
        translation,
        rotation,
    }
}

fn sample(sim: &SimWorld, seconds: f32) -> Sample {
    let (deck_centre, deck_rotation) = animated_body_pose(&sim.physics);
    let player = sim.player_debug();
    Sample {
        seconds,
        steps: sim.stats().steps_last_tick,
        centre: player.pos,
        grounded: player.grounded,
        deck_centre,
        deck_rotation,
    }
}

/// What a run measured over the window in which the deck acts on the player.
#[derive(Debug)]
struct Outcome {
    /// Player travel along the deck's travel axis over the deck's travel in the window.
    carried: f32,
    /// Largest height of the soles above the deck surface (the player left behind).
    max_lag: f32,
    /// Deepest the soles sank below the deck surface (or the capsule into the wall).
    max_sink: f32,
    /// Times `grounded` dropped from true to false.
    grounded_drops: u32,
    /// Ticks without ground contact.
    airborne_ticks: u32,
    /// The soles passed below the deck's underside while over it.
    fell_through: bool,
    /// Soles height above the deck surface at the end.
    final_gap: f32,
    /// How far the head rose above a ceiling (0 without one).
    head_in_ceiling: f32,
    /// Most the player's own height changed within one tick (eye lurch).
    max_tick_rise: f32,
    /// Ticks that ran no fixed step / two or more.
    idle_ticks: u32,
    multi_step_ticks: u32,
}

fn analyse(scenario: Scenario, samples: &[Sample]) -> Outcome {
    let half = scenario.deck_half();
    let end = samples
        .iter()
        .position(|sample| sample.seconds >= scenario.motion.seconds() - 1e-4)
        .expect("the run covers the motion");
    let first = window_start(scenario, samples, half);
    let window = &samples[first..];
    let first_sample = &samples[first];
    let last_in_motion = &samples[end];
    let sideways = matches!(scenario.motion, Motion::Sideways);
    let (player_delta, deck_delta) = if sideways {
        (
            last_in_motion.centre.x - first_sample.centre.x,
            last_in_motion.deck_centre.x - first_sample.deck_centre.x,
        )
    } else {
        (
            last_in_motion.soles() - first_sample.soles(),
            last_in_motion.surface_under(half) - first_sample.surface_under(half),
        )
    };
    let gaps = window
        .iter()
        .map(|sample| sample.soles() - sample.surface_under(half));
    let last = samples.last().expect("samples");
    let wall_overlap = |sample: &Sample| {
        let face = sample.deck_centre.x + half.x;
        (face - (sample.centre.x - RADIUS)).max(0.0)
    };
    let (max_lag, max_sink) = if scenario.layout == Layout::SideShove {
        (0.0, window.iter().map(wall_overlap).fold(0.0, f32::max))
    } else {
        (
            gaps.clone().fold(f32::MIN, f32::max),
            -gaps.fold(f32::MAX, f32::min),
        )
    };
    Outcome {
        carried: player_delta / deck_delta,
        max_lag,
        max_sink: max_sink.max(0.0),
        grounded_drops: window
            .windows(2)
            .filter(|pair| pair[0].grounded && !pair[1].grounded)
            .count() as u32,
        airborne_ticks: window.iter().filter(|sample| !sample.grounded).count() as u32,
        fell_through: scenario.layout != Layout::SideShove
            && window.iter().any(|sample| {
                sample.over_deck(half)
                    && sample.soles()
                        < sample.surface_under(half)
                            - 2.0 * half.y / (sample.deck_rotation * Vec3::Y).y
            }),
        final_gap: last.soles() - last.surface_under(half),
        head_in_ceiling: if scenario.layout == Layout::Ceiling {
            window
                .iter()
                .map(|sample| (sample.head() - CEILING_UNDERSIDE).max(0.0))
                .fold(0.0, f32::max)
        } else {
            0.0
        },
        max_tick_rise: window
            .windows(2)
            .map(|pair| pair[1].centre.y - pair[0].centre.y)
            .fold(f32::MIN, f32::max),
        idle_ticks: window
            .iter()
            .skip(1)
            .filter(|sample| sample.steps == 0)
            .count() as u32,
        multi_step_ticks: window.iter().filter(|sample| sample.steps >= 2).count() as u32,
    }
}

/// The first sample at which the deck acts on the player.
fn window_start(scenario: Scenario, samples: &[Sample], half: Vec3) -> usize {
    match scenario.layout {
        Layout::OnDeck | Layout::Ceiling => 0,
        Layout::FromBelow => samples
            .iter()
            .position(|sample| sample.surface_under(half) >= GROUND_TOP)
            .expect("the deck rises through the floor"),
        Layout::Ledge => samples
            .iter()
            .position(|sample| {
                sample.over_deck(half)
                    && (sample.soles() - sample.surface_under(half)).abs() <= LANDING_REACH
            })
            .expect("the player reaches the deck"),
        Layout::SideShove => samples
            .iter()
            .position(|sample| sample.centre.x > samples[0].centre.x + SHOVE_MOVED_AT_LEAST)
            .expect("the wall reaches the player"),
    }
}

fn measure(scenario: Scenario) -> Outcome {
    let samples = run(scenario);
    let outcome = analyse(scenario, &samples);
    println!(
        "{:?} {:?} {:?} thin={} {}fps: carried {:.3} lag {:.3} sink {:.3} drops {} airborne {} through {} final_gap {:.3} head_in_ceiling {:.3} max_rise {:.3} idle {} multi {}",
        scenario.motion,
        scenario.layout,
        scenario.behaviour,
        scenario.deck_half_height < THICK_DECK_HALF_HEIGHT,
        scenario.fps,
        outcome.carried,
        outcome.max_lag,
        outcome.max_sink,
        outcome.grounded_drops,
        outcome.airborne_ticks,
        outcome.fell_through,
        outcome.final_gap,
        outcome.head_in_ceiling,
        outcome.max_tick_rise,
        outcome.idle_ticks,
        outcome.multi_step_ticks,
    );
    outcome
}

fn at_every_rate(build: impl Fn(u32) -> Scenario, check: impl Fn(u32, &Outcome)) {
    for fps in FRAME_RATES {
        check(fps, &measure(build(fps)));
    }
}

fn on_deck(motion: Motion, behaviour: Behaviour) -> impl Fn(u32) -> Scenario {
    move |fps| Scenario::new(motion, Layout::OnDeck, behaviour, fps)
}

fn assert_carried_in_step(fps: u32, outcome: &Outcome) {
    assert!(
        (0.99..=1.01).contains(&outcome.carried),
        "{fps} fps: carried {}",
        outcome.carried
    );
    assert!(!outcome.fell_through, "{fps} fps: fell through");
    assert_eq!(outcome.grounded_drops, 0, "{fps} fps: grounded flickered");
    assert!(
        outcome.max_sink < 0.06,
        "{fps} fps: sank {}",
        outcome.max_sink
    );
    assert!(
        outcome.max_lag < 0.03,
        "{fps} fps: lagged {}",
        outcome.max_lag
    );
}

#[test]
fn a_standing_player_is_carried_up_down_and_by_a_tilting_deck() {
    for motion in [Motion::Up, Motion::Down, Motion::Tilt, Motion::Eased] {
        at_every_rate(on_deck(motion, Behaviour::Standing), assert_carried_in_step);
    }
}

#[test]
fn a_standing_player_is_carried_by_a_thin_deck_rising_a_step_of_0_43() {
    at_every_rate(
        |fps| Scenario::new(Motion::Up, Layout::OnDeck, Behaviour::Standing, fps).thin(),
        assert_carried_in_step,
    );
}

#[test]
fn a_deck_rising_through_the_floor_under_a_standing_player_lifts_it() {
    at_every_rate(
        |fps| Scenario::new(Motion::Up, Layout::FromBelow, Behaviour::Standing, fps),
        assert_carried_in_step,
    );
}

#[test]
fn a_standing_player_is_not_carried_sideways() {
    at_every_rate(
        on_deck(Motion::Sideways, Behaviour::Standing),
        |fps, outcome| {
            assert!(
                outcome.carried.abs() < 0.01,
                "{fps} fps: {}",
                outcome.carried
            );
            assert_eq!(outcome.grounded_drops, 0);
        },
    );
}

#[test]
fn a_walking_player_is_carried_down_with_the_deck() {
    at_every_rate(
        on_deck(Motion::Down, Behaviour::Walking),
        assert_carried_in_step,
    );
}

#[test]
fn a_walking_player_is_mostly_not_carried_sideways() {
    at_every_rate(
        on_deck(Motion::Sideways, Behaviour::Walking),
        |fps, outcome| {
            assert!(
                (0.0..0.3).contains(&outcome.carried),
                "{fps} fps: {}",
                outcome.carried
            );
        },
    );
}

#[test]
fn a_rising_deck_passes_through_a_walking_player() {
    for deck in [Scenario::thin, |scenario| scenario] {
        at_every_rate(
            |fps| {
                deck(Scenario::new(
                    Motion::Up,
                    Layout::OnDeck,
                    Behaviour::Walking,
                    fps,
                ))
            },
            |fps, outcome| {
                assert!(outcome.carried < 0.0, "{fps} fps: {}", outcome.carried);
                assert!(outcome.fell_through, "{fps} fps");
                assert!(outcome.max_sink > 40.0, "{fps} fps: {}", outcome.max_sink);
            },
        );
    }
}

#[test]
fn a_tilting_deck_passes_through_a_walking_player() {
    at_every_rate(on_deck(Motion::Tilt, Behaviour::Walking), |fps, outcome| {
        assert!(outcome.carried < 0.2, "{fps} fps: {}", outcome.carried);
        assert!(outcome.fell_through, "{fps} fps");
        assert!(outcome.max_sink > 3.0, "{fps} fps: {}", outcome.max_sink);
    });
}

#[test]
fn a_deck_rising_through_the_floor_passes_through_a_walking_player() {
    at_every_rate(
        |fps| Scenario::new(Motion::Up, Layout::FromBelow, Behaviour::Walking, fps),
        |fps, outcome| {
            assert!(
                outcome.carried.abs() < 0.01,
                "{fps} fps: {}",
                outcome.carried
            );
            assert!(outcome.fell_through, "{fps} fps");
            assert!(outcome.max_sink > 30.0, "{fps} fps: {}", outcome.max_sink);
        },
    );
}

#[test]
fn a_jump_from_a_rising_deck_is_overtaken_by_it_and_ends_above_it() {
    at_every_rate(on_deck(Motion::Up, Behaviour::Jumping), |fps, outcome| {
        assert!(outcome.fell_through, "{fps} fps");
        assert!(outcome.max_sink > 3.0, "{fps} fps: {}", outcome.max_sink);
        assert!(
            (1.5..2.5).contains(&outcome.final_gap),
            "{fps} fps: {}",
            outcome.final_gap
        );
    });
}

#[test]
fn a_jump_from_an_eased_deck_is_left_far_below_it() {
    at_every_rate(
        on_deck(Motion::Eased, Behaviour::Jumping),
        |fps, outcome| {
            assert!(outcome.fell_through, "{fps} fps");
            assert!(
                outcome.final_gap < -150.0,
                "{fps} fps: {}",
                outcome.final_gap
            );
        },
    );
}

#[test]
fn a_jump_from_a_lowering_or_sliding_deck_lands_on_the_deck_again() {
    for motion in [Motion::Down, Motion::Sideways] {
        at_every_rate(on_deck(motion, Behaviour::Jumping), |fps, outcome| {
            assert!(!outcome.fell_through, "{fps} fps");
            assert_eq!(outcome.grounded_drops, 1, "{fps} fps");
            assert!(outcome.max_lag > 8.0, "{fps} fps: {}", outcome.max_lag);
        });
    }
}

#[test]
fn a_rising_deck_pushes_a_standing_player_through_a_ceiling() {
    at_every_rate(
        |fps| Scenario::new(Motion::Up, Layout::Ceiling, Behaviour::Standing, fps),
        |fps, outcome| {
            assert!(
                outcome.head_in_ceiling > 25.0,
                "{fps} fps: {}",
                outcome.head_in_ceiling
            );
        },
    );
}

#[test]
fn a_wall_moving_into_the_player_shoves_it_along_without_overlap() {
    for behaviour in [Behaviour::Standing, Behaviour::Walking] {
        at_every_rate(
            |fps| Scenario::new(Motion::Sideways, Layout::SideShove, behaviour, fps),
            |fps, outcome| {
                assert!(outcome.carried > 0.97, "{fps} fps: {}", outcome.carried);
                assert!(outcome.max_sink < 0.1, "{fps} fps: {}", outcome.max_sink);
            },
        );
    }
}

#[test]
fn a_player_walking_off_a_ledge_onto_a_lowering_deck_is_carried_down() {
    at_every_rate(
        |fps| Scenario::new(Motion::Down, Layout::Ledge, Behaviour::Walking, fps),
        |fps, outcome| {
            assert!(outcome.carried > 0.99, "{fps} fps: {}", outcome.carried);
            assert!(!outcome.fell_through, "{fps} fps");
        },
    );
}

#[test]
fn a_player_walking_off_a_ledge_onto_a_sliding_deck_is_mostly_not_carried() {
    at_every_rate(
        |fps| Scenario::new(Motion::Sideways, Layout::Ledge, Behaviour::Walking, fps),
        |fps, outcome| {
            assert!(
                (0.0..0.3).contains(&outcome.carried),
                "{fps} fps: {}",
                outcome.carried
            );
        },
    );
}

#[test]
fn the_landing_of_a_player_on_a_rising_deck_depends_on_the_frame_rate() {
    let ends: Vec<(bool, bool)> = FRAME_RATES
        .iter()
        .map(|&fps| {
            let outcome = measure(Scenario::new(
                Motion::Up,
                Layout::Ledge,
                Behaviour::Walking,
                fps,
            ));
            (outcome.fell_through, outcome.airborne_ticks > 0)
        })
        .collect();
    assert!(
        ends.windows(2).any(|pair| pair[0] != pair[1]),
        "the three rates ended alike: {ends:?}"
    );
}

#[test]
fn a_deck_rising_at_144_frames_per_second_lifts_the_eye_in_whole_fixed_steps() {
    let outcome = measure(Scenario::new(
        Motion::Up,
        Layout::OnDeck,
        Behaviour::Standing,
        144,
    ));
    let per_frame = ELEVATOR_UP_SPEED / 144.0;
    assert!(outcome.idle_ticks > 100, "frames without a fixed step");
    assert!(
        outcome.max_tick_rise > 2.0 * per_frame,
        "the largest tick rise {} against {per_frame} per frame",
        outcome.max_tick_rise
    );
}
