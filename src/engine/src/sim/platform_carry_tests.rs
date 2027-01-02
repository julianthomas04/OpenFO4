//! What a kinematic platform does to the player: a real `SimWorld`, a real
//! `kinematic_position_based` deck driven through `set_kinematic_poses` once per render frame,
//! and the real player step at the fixed step. The tests pin the observed numbers; they do not
//! say what vanilla does. The tests named `placeholder` pin a rule that no capture decided yet.

use std::f32::consts::FRAC_PI_2;

use glam::{Quat, Vec2, Vec3};

use super::character_motion::CharacterShape;
use super::collision::{ColShape, PartShape};
use super::npc_body::NpcBodyId;
use super::physics::test_support::animated_body_pose;
use super::player::{PLAYER_SHAPE, RADIUS, TOP_ABOVE_FEET, WALKING_LIMITS, step_player};
use super::test_world::{Prop, hold, prop_box, prop_entity, tick, world_with};
use super::{CENTER_ABOVE_FEET, FIXED_DT, KinematicPose, PlayerInput, SimCommand, SimWorld};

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
/// How far along x of the deck centre (or the wall) the player starts.
const PLAYER_OFFSET_X: f32 = 30.0;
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
/// A case that measured less deck travel than this did not exercise a moving deck.
const MIN_DECK_TRAVEL: f32 = 1.0;
const JUMP_HOLD_SECONDS: f32 = 0.05;
const NPC_ID: NpcBodyId = NpcBodyId(5);
/// The walking capsule of a human NPC: radius and whole length of the `CharacterBumper` of the
/// installed skeleton, in engine units.
const NPC_SHAPE: CharacterShape = CharacterShape::upright(12.348, 1.3253);
/// The controller's own float on a distance that two capsules hold.
const HOLD_TOLERANCE: f32 = 0.05;
/// A player carried over a run that ends this much beyond the hold never reached the body.
const FAR_FROM_THE_HOLD: f32 = 5.0;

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
    /// The player starts on the deck near its east edge, which moves toward a solid NPC body that
    /// stands on the ground beyond the edge.
    EastEdge,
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
    /// At [`Layout::EastEdge`], where the player and a solid NPC body stand relative to the deck's
    /// east edge.
    east_edge: Option<EastEdge>,
}

#[derive(Clone, Copy, Debug)]
struct EastEdge {
    /// How far inside the edge the player stands.
    player_inset: f32,
    /// How far beyond the edge the NPC body stands on the ground.
    npc_beyond: f32,
}

/// Where the solid NPC body stands: on the ground east of the deck, on the player's line.
fn npc_feet(edge: EastEdge) -> Vec3 {
    Vec3::new(
        DECK_CENTRE_XZ.x + DECK_HALF_EXTENT + edge.npc_beyond,
        GROUND_TOP,
        DECK_CENTRE_XZ.y,
    )
}

/// How far apart the body positions of the player and of the NPC body stop each other.
fn npc_hold_width() -> f32 {
    PLAYER_SHAPE.radius() + WALKING_LIMITS.offset + NPC_SHAPE.radius()
}

impl Scenario {
    fn new(motion: Motion, layout: Layout, behaviour: Behaviour, fps: u32) -> Self {
        Self {
            motion,
            layout,
            behaviour,
            deck_half_height: THICK_DECK_HALF_HEIGHT,
            fps,
            east_edge: None,
        }
    }

    fn thin(self) -> Self {
        Self {
            deck_half_height: THIN_DECK_HALF_HEIGHT,
            ..self
        }
    }

    fn with_solid_npc(self, edge: EastEdge) -> Self {
        Self {
            east_edge: Some(edge),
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
            Layout::EastEdge => {
                let inset = self.east_edge.expect("an east edge scenario").player_inset;
                DECK_CENTRE_XZ + Vec2::new(DECK_HALF_EXTENT - inset, 0.0)
            }
            Layout::SideShove | Layout::OnDeck | Layout::FromBelow | Layout::Ceiling => {
                DECK_CENTRE_XZ + Vec2::new(PLAYER_OFFSET_X, 0.0)
            }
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
            Layout::OnDeck | Layout::FromBelow | Layout::SideShove | Layout::EastEdge => {}
        }
        props
    }

    fn spawn_point(self) -> Vec3 {
        let xz = self.player_xz();
        let above = match self.layout {
            Layout::Ledge => LEDGE_TOP,
            Layout::FromBelow | Layout::SideShove => GROUND_TOP,
            Layout::OnDeck | Layout::Ceiling | Layout::EastEdge => self.motion.start_top(),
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
    /// The player stands on a kinematic body.
    supported: bool,
    eye: Vec3,
    deck_centre: Vec3,
    deck_rotation: Quat,
    /// The NPC bodies the player ran into since the last sample.
    npc_contacts: usize,
    /// Where the solid NPC body stands, if the scenario has one.
    npc_feet: Option<Vec3>,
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
    if let Some(edge) = scenario.east_edge {
        sim.set_solid_npc_bodies(true);
        sim.spawn_npc_body(NPC_ID, npc_feet(edge), 0.0, NPC_SHAPE, WALKING_LIMITS);
    }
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
    let mut samples = vec![sample(&mut sim, 0.0)];
    let frame_dt = 1.0 / scenario.fps as f32;
    let frames = ((scenario.motion.seconds() + HOLD_AFTER_MOTION_SECONDS) * scenario.fps as f32)
        .round() as u32;
    for frame in 1..=frames {
        let seconds = frame as f32 * frame_dt;
        let (centre, rotation) = scenario.deck_pose(seconds);
        sim.set_kinematic_poses(&[kinematic_pose(centre, rotation)]);
        hold(&mut sim, scenario.input_at(seconds));
        sim.tick(frame_dt);
        samples.push(sample(&mut sim, seconds));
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

fn sample(sim: &mut SimWorld, seconds: f32) -> Sample {
    let (deck_centre, deck_rotation) = animated_body_pose(&sim.physics);
    let player = sim.player_debug();
    Sample {
        seconds,
        steps: sim.stats().steps_last_tick,
        centre: player.pos,
        grounded: player.grounded,
        supported: sim.player.support.is_some(),
        eye: sim.player_eye().expect("the player is placed"),
        deck_centre,
        deck_rotation,
        npc_contacts: sim.drain_player_contacts().len(),
        npc_feet: sim.npc_body_state(NPC_ID).map(|body| body.feet),
    }
}

/// What a run measured over the window in which the deck acts on the player.
#[derive(Debug)]
struct Outcome {
    /// Player travel along the deck's travel axis over the deck's travel in the window.
    carried: f32,
    /// The deck's travel along that axis in the window.
    deck_travel: f32,
    /// Most the interpolated eye rose between two render frames.
    max_eye_rise: f32,
    /// Largest height of the soles above the deck surface (the player left behind).
    max_lag: f32,
    /// Deepest the soles sank below the deck surface (or the capsule into the wall).
    max_sink: f32,
    /// Times `grounded` dropped from true to false.
    grounded_drops: u32,
    /// Times the support ended.
    support_drops: u32,
    /// Ticks the player stood on the deck's body.
    supported_ticks: u32,
    /// Whether the player stood on it at the end.
    supported_at_end: bool,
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
        deck_travel: deck_delta,
        max_eye_rise: window
            .windows(2)
            .map(|pair| pair[1].eye.y - pair[0].eye.y)
            .fold(f32::MIN, f32::max),
        max_lag,
        max_sink: max_sink.max(0.0),
        grounded_drops: window
            .windows(2)
            .filter(|pair| pair[0].grounded && !pair[1].grounded)
            .count() as u32,
        support_drops: window
            .windows(2)
            .filter(|pair| pair[0].supported && !pair[1].supported)
            .count() as u32,
        supported_ticks: window.iter().filter(|sample| sample.supported).count() as u32,
        supported_at_end: last.supported,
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
        Layout::OnDeck | Layout::Ceiling | Layout::EastEdge => 0,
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
    let outcome = analyse(scenario, &run(scenario));
    assert!(
        outcome.deck_travel.abs() > MIN_DECK_TRAVEL,
        "the deck did not move in {scenario:?}"
    );
    println!(
        "{:?} {:?} {:?} thin={} {}fps: carried {:.3} lag {:.3} sink {:.3} drops {} support_drops {} supported_ticks {} at_end {} airborne {} through {} final_gap {:.3} head_in_ceiling {:.3} max_rise {:.3} eye_rise {:.3} idle {} multi {}",
        scenario.motion,
        scenario.layout,
        scenario.behaviour,
        scenario.deck_half_height < THICK_DECK_HALF_HEIGHT,
        scenario.fps,
        outcome.carried,
        outcome.max_lag,
        outcome.max_sink,
        outcome.grounded_drops,
        outcome.support_drops,
        outcome.supported_ticks,
        outcome.supported_at_end,
        outcome.airborne_ticks,
        outcome.fell_through,
        outcome.final_gap,
        outcome.head_in_ceiling,
        outcome.max_tick_rise,
        outcome.max_eye_rise,
        outcome.idle_ticks,
        outcome.multi_step_ticks,
    );
    outcome
}

// Tolerances of the checks below. Named by what they bound; none is a vanilla measurement.
/// Fully carried: the player travels the deck's travel within a percent. Two movers that both
/// carry it would measure 1.15 to 1.36.
const FULLY_CARRIED: std::ops::RangeInclusive<f32> = 0.99..=1.01;
/// The soles stay within a hundredth of the engine's own offset gap below the surface...
const RESTING_SINK_LIMIT: f32 = 0.06;
/// ...and no more than this above it while the deck moves.
const RESTING_LAG_LIMIT: f32 = 0.03;
/// A jumper keeps none of the deck's speed (placeholder J), so by the time the deck has left it is
/// carried by less than this share of the travel; the steps before the launch still carried it.
const JUMPER_CARRIED_BELOW: f32 = 0.75;
/// Above this share the player counts as shoved along by a wall.
const SHOVED_ABOVE: f32 = 0.97;
/// A wall may overlap the shoved player by less than this.
const WALL_OVERLAP_LIMIT: f32 = 0.1;
/// The deck is overtaken by this depth at least when it rises through a jumper (a thick deck is 2
/// deep, so this is beyond its underside).
const OVERRUN_DEPTH: f32 = 3.0;
/// A jump's apex above the surface: the lag of a jumper left behind by a moving deck.
const JUMP_HEIGHT_LAG: f32 = 8.0;
/// The player's eye rises less than this many deck-frame travels in one 144 fps frame, and more
/// than the same share of one.
const EYE_RISE_PER_FRAME_FACTOR: f32 = 3.0;
/// A player that stands on a stopped deck stays within float noise of where it is.
const IDLE_TICK_DRIFT: f32 = 1.0e-4;
/// Players carried at different frame rates end this close to each other, whatever the rate.
const FRAME_RATE_SPREAD: f32 = 0.01;
/// How far past where an NPC body holds it the lift may leave the player: one step of the deck.
const ONE_CATWALK_STEP: f32 = CATWALK_SPEED * FIXED_DT;
/// The frame rates at which the lift runs on exactly one physics step per frame.
const ONE_STEP_PER_FRAME_RATES: [u32; 2] = [60, 144];

fn at_every_rate(build: impl Fn(u32) -> Scenario, check: impl Fn(u32, &Outcome)) {
    for fps in FRAME_RATES {
        check(fps, &measure(build(fps)));
    }
}

fn on_deck(motion: Motion, behaviour: Behaviour) -> impl Fn(u32) -> Scenario {
    move |fps| Scenario::new(motion, Layout::OnDeck, behaviour, fps)
}

fn assert_supported_throughout(fps: u32, outcome: &Outcome) {
    assert!(
        outcome.supported_at_end,
        "{fps} fps: the player ended off the deck's body"
    );
    assert_eq!(
        outcome.support_drops, 0,
        "{fps} fps: the support ended during the ride"
    );
}

fn assert_carried_in_step(fps: u32, outcome: &Outcome) {
    assert!(
        FULLY_CARRIED.contains(&outcome.carried),
        "{fps} fps: carried {}",
        outcome.carried
    );
    assert!(!outcome.fell_through, "{fps} fps: fell through");
    assert_eq!(outcome.grounded_drops, 0, "{fps} fps: grounded flickered");
    assert!(
        outcome.max_sink < RESTING_SINK_LIMIT,
        "{fps} fps: sank {}",
        outcome.max_sink
    );
    assert!(
        outcome.max_lag < RESTING_LAG_LIMIT,
        "{fps} fps: lagged {}",
        outcome.max_lag
    );
    assert_supported_throughout(fps, outcome);
}

fn assert_jumper_left_behind(fps: u32, outcome: &Outcome) {
    assert!(
        outcome.carried.abs() < JUMPER_CARRIED_BELOW,
        "{fps} fps: carried {}",
        outcome.carried
    );
}

#[test]
fn a_standing_player_is_carried_up_down_and_by_a_tilting_deck() {
    for motion in [Motion::Up, Motion::Down, Motion::Tilt, Motion::Eased] {
        at_every_rate(on_deck(motion, Behaviour::Standing), assert_carried_in_step);
    }
}

#[test]
fn a_standing_player_is_carried_by_a_thin_deck_rising_at_the_elevator_speed() {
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
fn a_standing_player_is_carried_sideways() {
    at_every_rate(
        on_deck(Motion::Sideways, Behaviour::Standing),
        assert_carried_in_step,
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
fn a_walking_player_is_carried_sideways() {
    at_every_rate(
        on_deck(Motion::Sideways, Behaviour::Walking),
        assert_carried_in_step,
    );
}

#[test]
fn a_rising_deck_carries_a_walking_player() {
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
            assert_carried_in_step,
        );
    }
}

#[test]
fn a_tilting_deck_carries_a_walking_player() {
    at_every_rate(
        on_deck(Motion::Tilt, Behaviour::Walking),
        assert_carried_in_step,
    );
}

#[test]
fn a_deck_rising_through_the_floor_carries_a_walking_player() {
    at_every_rate(
        |fps| Scenario::new(Motion::Up, Layout::FromBelow, Behaviour::Walking, fps),
        assert_carried_in_step,
    );
}

#[test]
fn only_one_mechanism_carries_a_walking_player() {
    for motion in [Motion::Sideways, Motion::Up] {
        at_every_rate(on_deck(motion, Behaviour::Walking), |fps, outcome| {
            assert_supported_throughout(fps, outcome);
            assert!(
                FULLY_CARRIED.contains(&outcome.carried),
                "{motion:?} at {fps} fps: carried {}, more than once if above 1",
                outcome.carried
            );
        });
    }
}

#[test]
fn the_carry_is_independent_of_the_frame_rate() {
    let outcomes: Vec<Outcome> = FRAME_RATES
        .iter()
        .map(|&fps| {
            measure(Scenario::new(
                Motion::Up,
                Layout::OnDeck,
                Behaviour::Walking,
                fps,
            ))
        })
        .collect();
    let spread = |value: fn(&Outcome) -> f32| {
        let values = outcomes.iter().map(value);
        values.clone().fold(f32::MIN, f32::max) - values.fold(f32::MAX, f32::min)
    };

    assert!(
        spread(|outcome| outcome.carried) < FRAME_RATE_SPREAD,
        "the travel differs between the rates: {outcomes:?}"
    );
    assert!(
        spread(|outcome| outcome.final_gap) < RESTING_SINK_LIMIT,
        "the gap differs between the rates: {outcomes:?}"
    );
}

#[test]
fn a_player_on_the_ground_stands_on_no_kinematic_body() {
    let mut sim = world_with(&[]);
    sim.apply(SimCommand::SpawnPlayer {
        pos: Vec3::new(DECK_CENTRE_XZ.x, GROUND_TOP + 2.0, DECK_CENTRE_XZ.y),
    });
    tick(&mut sim, SETTLE_TICKS);

    assert!(sim.player_debug().grounded);
    assert!(sim.player.support.is_none());
}

// The cases below that are not about a deck under the player's feet, or are about the first steps
// of a ride, keep the player's own pipeline: a jump leaves the support (no jump rule yet), the
// wall moves a player that stands on the ground.

#[test]
fn a_jump_from_a_rising_deck_is_overtaken_by_it_and_ends_above_it() {
    at_every_rate(on_deck(Motion::Up, Behaviour::Jumping), |fps, outcome| {
        assert!(outcome.fell_through, "{fps} fps");
        assert!(
            outcome.max_sink > OVERRUN_DEPTH,
            "{fps} fps: {}",
            outcome.max_sink
        );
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
                outcome.final_gap < -EASED_DISTANCE,
                "{fps} fps: {}",
                outcome.final_gap
            );
        },
    );
}

#[test]
fn a_jump_from_a_lowering_deck_lands_on_it_again_after_it_left_the_player_behind() {
    at_every_rate(on_deck(Motion::Down, Behaviour::Jumping), |fps, outcome| {
        assert!(
            outcome.deck_travel < -ELEVATOR_DOWN_SPEED,
            "{fps} fps: the deck travelled {}",
            outcome.deck_travel
        );
        assert!(!outcome.fell_through, "{fps} fps");
        assert_eq!(outcome.grounded_drops, 1, "{fps} fps");
        assert!(
            outcome.max_lag > JUMP_HEIGHT_LAG * 2.0,
            "{fps} fps: lag {}",
            outcome.max_lag
        );
        assert!(
            outcome.final_gap.abs() < RESTING_SINK_LIMIT,
            "{fps} fps: ends {} from the deck",
            outcome.final_gap
        );
    });
}

#[test]
fn a_jump_from_a_sliding_deck_keeps_none_of_its_speed_placeholder_jump_inheritance() {
    at_every_rate(
        on_deck(Motion::Sideways, Behaviour::Jumping),
        |fps, outcome| {
            assert!(
                outcome.deck_travel > CATWALK_SPEED,
                "{fps} fps: the deck travelled {}",
                outcome.deck_travel
            );
            assert_jumper_left_behind(fps, outcome);
            assert_eq!(outcome.grounded_drops, 1, "{fps} fps");
            assert!(
                outcome.max_lag > JUMP_HEIGHT_LAG,
                "{fps} fps: lag {}",
                outcome.max_lag
            );
        },
    );
}

#[test]
fn a_blocked_lift_stops_the_head_at_the_ceiling_on_the_step_it_is_blocked() {
    for fps in ONE_STEP_PER_FRAME_RATES {
        let samples = run(Scenario::new(
            Motion::Up,
            Layout::Ceiling,
            Behaviour::Standing,
            fps,
        ));
        let Some(ended) = samples
            .windows(2)
            .position(|pair| pair[0].supported && !pair[1].supported)
        else {
            panic!("{fps} fps: the deck never ended the support");
        };
        let blocked = &samples[ended + 1];

        let head_in_the_ceiling = (blocked.head() - CEILING_UNDERSIDE).max(0.0);

        assert!(
            head_in_the_ceiling < RESTING_SINK_LIMIT,
            "{fps} fps: the head went {head_in_the_ceiling} into the ceiling"
        );
    }
}

#[test]
fn a_player_carried_by_a_deck_never_has_its_head_in_the_ceiling_the_deck_rises_into() {
    // One step a frame: at 30 fps the frame holds the blocked step and the squeeze after it.
    for fps in ONE_STEP_PER_FRAME_RATES {
        let samples = run(Scenario::new(
            Motion::Up,
            Layout::Ceiling,
            Behaviour::Standing,
            fps,
        ));
        // After the support ends, the squeeze is the placeholder's.
        for sample in samples.iter().take_while(|sample| sample.supported) {
            let head_in_the_ceiling = sample.head() - CEILING_UNDERSIDE;
            assert!(
                head_in_the_ceiling < RESTING_SINK_LIMIT,
                "{fps} fps at {}s: supported with the head {head_in_the_ceiling} in the ceiling",
                sample.seconds
            );
        }
    }
}

#[test]
fn a_blocked_lift_ends_the_support_and_a_free_one_keeps_it() {
    let scenario = Scenario::new(Motion::Up, Layout::OnDeck, Behaviour::Standing, 60);
    let mut sim = world_with(&scenario.props());
    sim.apply(SimCommand::SpawnPlayer {
        pos: scenario.spawn_point(),
    });
    tick(&mut sim, SETTLE_TICKS);
    assert!(
        sim.player.support.is_some(),
        "the player stands on the deck"
    );
    let soles = sim.player.pos.y - CENTER_ABOVE_FEET;

    sim.player
        .track_support(&mut sim.physics, soles, false, FIXED_DT);
    let kept = sim.player.support.is_some();
    sim.player
        .track_support(&mut sim.physics, soles, true, FIXED_DT);

    assert!(kept, "a lift that was not blocked ended the support");
    assert!(
        sim.player.support.is_none(),
        "a blocked lift kept the support"
    );
}

/// How deep the head goes into the ceiling at most: the deck rises that far after the head meets
/// it, and nothing carries the head faster than the deck.
const DECK_RISE_PAST_THE_CEILING: f32 =
    ELEVATOR_UP_SPEED * CONSTANT_SPEED_SECONDS - CEILING_CLEARANCE_ABOVE_HEAD;

#[test]
fn a_rising_deck_overtakes_a_player_it_cannot_lift_into_a_ceiling_placeholder_squeeze() {
    at_every_rate(
        |fps| Scenario::new(Motion::Up, Layout::Ceiling, Behaviour::Standing, fps),
        |fps, outcome| {
            assert!(
                outcome.support_drops >= 1,
                "{fps} fps: the blocked lift kept the support"
            );
            assert!(
                outcome.fell_through,
                "{fps} fps: the deck did not pass the player"
            );
            assert!(
                outcome.head_in_ceiling <= DECK_RISE_PAST_THE_CEILING + RESTING_SINK_LIMIT,
                "{fps} fps: the head went {} into the ceiling, further than the deck rose past it",
                outcome.head_in_ceiling
            );
        },
    );
}

/// The depth of the placeholder squeeze at 30 fps that `72c24dc91` measured, and the frames of the
/// 61 it lasts there; the fix of the glue and the push-out measured 3.113 and 3.
const SQUEEZE_DEPTH_AT_30_FPS: f32 = 3.1;
const SQUEEZE_FRAMES_AT_30_FPS: usize = 3;

#[test]
fn at_30_fps_the_frame_that_holds_the_blocked_step_also_squeezes_the_head_a_little_placeholder_squeeze()
 {
    // Two steps a frame: the first is blocked and ends the support, the second runs the old
    // pipeline whose push-out out of the deck goes into the ceiling (Q), and takes the deck again.
    let samples = run(Scenario::new(
        Motion::Up,
        Layout::Ceiling,
        Behaviour::Standing,
        30,
    ));
    let depths: Vec<f32> = samples
        .iter()
        .map(|sample| (sample.head() - CEILING_UNDERSIDE).max(0.0))
        .collect();
    let deepest = depths.iter().copied().fold(0.0, f32::max);
    let frames_in = depths
        .iter()
        .filter(|&&depth| depth > RESTING_SINK_LIMIT)
        .count();

    assert!(
        deepest > RESTING_SINK_LIMIT,
        "the squeeze is gone: update the placeholder"
    );
    assert!(
        deepest <= SQUEEZE_DEPTH_AT_30_FPS + RESTING_SINK_LIMIT,
        "the head went {deepest} into the ceiling"
    );
    assert!(
        frames_in <= SQUEEZE_FRAMES_AT_30_FPS,
        "the head stayed in the ceiling for {frames_in} frames"
    );
}
#[test]
fn a_wall_moving_into_the_player_shoves_it_along_without_overlap() {
    for behaviour in [Behaviour::Standing, Behaviour::Walking] {
        at_every_rate(
            |fps| Scenario::new(Motion::Sideways, Layout::SideShove, behaviour, fps),
            |fps, outcome| {
                assert!(
                    outcome.carried > SHOVED_ABOVE,
                    "{fps} fps: {}",
                    outcome.carried
                );
                assert!(
                    outcome.max_sink < WALL_OVERLAP_LIMIT,
                    "{fps} fps: {}",
                    outcome.max_sink
                );
                assert_eq!(
                    outcome.supported_ticks, 0,
                    "{fps} fps: a player on the ground stood on the wall"
                );
            },
        );
    }
}

#[test]
fn a_player_walking_off_a_ledge_onto_a_lowering_deck_is_carried_down() {
    at_every_rate(
        |fps| Scenario::new(Motion::Down, Layout::Ledge, Behaviour::Walking, fps),
        |fps, outcome| {
            assert!(
                outcome.carried > *FULLY_CARRIED.start(),
                "{fps} fps: {}",
                outcome.carried
            );
            assert!(!outcome.fell_through, "{fps} fps");
            assert_supported_throughout(fps, outcome);
        },
    );
}

#[test]
fn a_player_walking_off_a_ledge_onto_a_sliding_deck_is_carried() {
    at_every_rate(
        |fps| Scenario::new(Motion::Sideways, Layout::Ledge, Behaviour::Walking, fps),
        assert_carried_in_step,
    );
}

#[test]
fn a_player_dropping_onto_a_rising_deck_is_carried_at_every_frame_rate() {
    at_every_rate(
        |fps| Scenario::new(Motion::Up, Layout::Ledge, Behaviour::Walking, fps),
        |fps, outcome| {
            assert!(!outcome.fell_through, "{fps} fps");
            assert_supported_throughout(fps, outcome);
        },
    );
}

#[test]
fn landing_on_a_sliding_deck_is_carried_exactly_once() {
    let samples = run(Scenario::new(
        Motion::Sideways,
        Layout::Ledge,
        Behaviour::Walking,
        60,
    ));
    let landing = samples
        .windows(2)
        .find(|pair| !pair[0].grounded && pair[1].grounded)
        .expect("the player lands on the deck");
    let landing_step = landing[1].centre.x - landing[0].centre.x;
    let deck_step = landing[1].deck_centre.x - landing[0].deck_centre.x;

    assert!(deck_step > 0.0, "the deck moved during the landing step");
    assert!(
        FULLY_CARRIED.contains(&(landing_step / deck_step)),
        "the landing step carried {landing_step} of the deck's {deck_step}"
    );
}

#[test]
fn a_tick_without_a_physics_step_lifts_nothing() {
    let scenario = Scenario::new(Motion::Up, Layout::OnDeck, Behaviour::Standing, 60);
    let mut sim = world_with(&scenario.props());
    sim.apply(SimCommand::SpawnPlayer {
        pos: scenario.spawn_point(),
    });
    tick(&mut sim, 2);
    let (start_centre, start_rotation) = scenario.deck_pose(0.0);
    sim.set_kinematic_poses(&[kinematic_pose(start_centre, start_rotation)]);
    tick(&mut sim, SETTLE_TICKS);
    assert!(
        sim.player.support.is_some(),
        "the player stands on the deck"
    );
    let input = PlayerInput::default();

    let (rising, _) = scenario.deck_pose(1.0 / scenario.fps as f32);
    sim.set_kinematic_poses(&[kinematic_pose(rising, Quat::IDENTITY)]);
    let before = sim.player.pos.y;
    sim.physics.step();
    step_player(&mut sim.player, &input, &mut sim.physics, FIXED_DT, None);
    let after_the_step = sim.player.pos.y;
    step_player(&mut sim.player, &input, &mut sim.physics, FIXED_DT, None);
    let after_the_idle_tick = sim.player.pos.y;

    assert!(
        (after_the_step - before - (rising.y - start_centre.y)).abs() < RESTING_SINK_LIMIT,
        "the step that moved the deck lifted the player by {}",
        after_the_step - before
    );
    assert!(
        (after_the_idle_tick - after_the_step).abs() < IDLE_TICK_DRIFT,
        "a tick that ran no physics step moved the player by {}",
        after_the_idle_tick - after_the_step
    );
}

/// The distances between the player and the solid NPC body over a sliding deck's run.
fn distances_to_the_npc(samples: &[Sample]) -> Vec<f32> {
    samples
        .iter()
        .filter_map(|sample| {
            let npc = sample.npc_feet?;
            Some(Vec2::new(sample.centre.x - npc.x, sample.centre.z - npc.z).length())
        })
        .collect()
}

fn run_at_the_east_edge(edge: EastEdge, fps: u32) -> Vec<Sample> {
    run(
        Scenario::new(Motion::Sideways, Layout::EastEdge, Behaviour::Standing, fps)
            .with_solid_npc(edge),
    )
}

#[test]
fn a_solid_npc_body_beside_a_sliding_deck_stops_the_lift_and_is_not_overlapped() {
    // The player reaches the body's hold (3.9 apart) after 5.1 of the deck's 28.8 travel, and the
    // deck's own edge reaches the body only after 6.7.
    let edge = EastEdge {
        player_inset: 1.0,
        npc_beyond: 8.0,
    };
    for fps in ONE_STEP_PER_FRAME_RATES {
        let samples = run_at_the_east_edge(edge, fps);
        let until_blocked = samples
            .iter()
            .position(|sample| !sample.supported)
            .map_or(samples.len(), |index| index + 1);
        let closest = distances_to_the_npc(&samples[..until_blocked])
            .into_iter()
            .fold(f32::MAX, f32::min);

        assert!(
            closest > npc_hold_width() - HOLD_TOLERANCE,
            "{fps} fps: the lift carried the player to {closest} from the NPC body, which holds it at {}",
            npc_hold_width()
        );
        assert!(
            closest < npc_hold_width() + ONE_CATWALK_STEP,
            "{fps} fps: the lift stopped {closest} from the body, short of where it holds"
        );
        assert!(
            samples.iter().any(|sample| sample.npc_contacts > 0),
            "{fps} fps: the lift did not report the body it ran into"
        );
    }
}

#[test]
fn a_solid_npc_body_beyond_the_reach_of_a_sliding_deck_is_never_approached_or_overlapped() {
    // The player stands 10 inside the edge and the body 15 beyond it. The deck's edge reaches the
    // body after 13.7 of its 28.8 travel, before the player would reach the hold (21.1), and shoves
    // the body ahead of it, so the player ends the run 11 behind the body.
    let edge = EastEdge {
        player_inset: 10.0,
        npc_beyond: 15.0,
    };
    for fps in ONE_STEP_PER_FRAME_RATES {
        let samples = run_at_the_east_edge(edge, fps);
        let closest = distances_to_the_npc(&samples)
            .into_iter()
            .fold(f32::MAX, f32::min);

        assert!(
            closest > npc_hold_width() + FAR_FROM_THE_HOLD,
            "{fps} fps: the deck carried the player to {closest} from a body 25 away"
        );
        assert_eq!(
            samples
                .iter()
                .map(|sample| sample.npc_contacts)
                .sum::<usize>(),
            0,
            "{fps} fps: a contact was reported with a body out of reach"
        );
    }
}
#[test]
fn the_interpolated_eye_on_a_rising_deck_rises_within_a_few_frames_of_deck_travel_at_144_fps() {
    let outcome = measure(Scenario::new(
        Motion::Up,
        Layout::OnDeck,
        Behaviour::Standing,
        144,
    ));
    let deck_travel_per_frame = ELEVATOR_UP_SPEED / 144.0;
    assert!(
        outcome.max_eye_rise < EYE_RISE_PER_FRAME_FACTOR * deck_travel_per_frame,
        "the eye rose {} in one frame; the deck travels {deck_travel_per_frame}",
        outcome.max_eye_rise
    );
    assert!(
        outcome.max_eye_rise > deck_travel_per_frame / EYE_RISE_PER_FRAME_FACTOR,
        "the eye rose {} in one frame; the deck travels {deck_travel_per_frame}",
        outcome.max_eye_rise
    );
}

#[test]
fn the_interpolated_eye_on_a_sliding_deck_slides_within_a_few_frames_of_deck_travel_at_144_fps() {
    let samples = run(Scenario::new(
        Motion::Sideways,
        Layout::OnDeck,
        Behaviour::Standing,
        144,
    ));
    let deck_travel_per_frame = CATWALK_SPEED / 144.0;
    let in_motion = samples
        .iter()
        .filter(|sample| sample.seconds <= Motion::Sideways.seconds());
    let slides: Vec<f32> = in_motion
        .clone()
        .zip(in_motion.skip(1))
        .map(|(before, after)| after.eye.x - before.eye.x)
        .collect();
    let largest = slides.iter().copied().fold(f32::MIN, f32::max);

    assert!(
        largest < EYE_RISE_PER_FRAME_FACTOR * deck_travel_per_frame,
        "the eye slid {largest} in one frame; the deck travels {deck_travel_per_frame}"
    );
}
