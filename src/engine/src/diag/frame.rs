//! The per-frame channels: what a frame looks like to the diagnostics, the windows over it and the
//! lines it makes.

use glam::{Vec2, Vec3};

use super::window::{CloseReason, TraceWindow, WindowFacts, WindowRule, WindowStep};
use super::{Channel, DiagnosticsConfig, emit_event};
use crate::anim::actor::FurniturePhase;
use crate::bethesda_space::position_from_engine;
use crate::game_flow::Phase;
use crate::papyrus::FadeColour;

/// The time a frame advanced by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FrameClock {
    /// The wall-clock seconds of the frame.
    pub dt: f32,
    /// The seconds the world advanced by.
    pub world_dt: f32,
}

/// Where the diagnostics read a frame from.
pub(crate) trait FrameSource {
    fn phase(&self) -> Phase;
    fn overlay_alpha(&self) -> f32;
    fn seat(&self) -> FurniturePhase;
    fn location(&self) -> String;
    /// The player's feet and eye in engine space, `None` while the player is not placed.
    fn feet_and_eye(&self) -> Option<(Vec3, Vec3)>;
    fn camera_eye(&self) -> Vec3;
    fn camera_forward(&self) -> Vec3;
    /// The controller's yaw and pitch in radians.
    fn look(&self) -> (f32, f32);
    fn move_dir(&self) -> Vec2;
    /// The colour and opacity of the screen fade's cover, `None` while the picture shows whole.
    fn fade(&self) -> Option<(FadeColour, f32)>;
}

/// Everything the lines of one frame are made of.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FrameFacts {
    pub clock: FrameClock,
    pub phase: Phase,
    pub overlay_alpha: f32,
    pub seat: FurniturePhase,
    pub location: String,
    pub feet_and_eye: Option<(Vec3, Vec3)>,
    pub camera_eye: Vec3,
    pub camera_forward: Vec3,
    pub look: (f32, f32),
    pub move_dir: Vec2,
    pub fade: Option<(FadeColour, f32)>,
}

impl FrameFacts {
    pub(crate) fn read(clock: FrameClock, source: &impl FrameSource) -> Self {
        Self {
            clock,
            phase: source.phase(),
            overlay_alpha: source.overlay_alpha(),
            seat: source.seat(),
            location: source.location(),
            feet_and_eye: source.feet_and_eye(),
            camera_eye: source.camera_eye(),
            camera_forward: source.camera_forward(),
            look: source.look(),
            move_dir: source.move_dir(),
            fade: source.fade(),
        }
    }
}

/// A line to write on a channel.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Emission {
    pub channel: Channel,
    pub line: String,
}

/// Seconds after the seat is reached that `reveal` still logs.
const REVEAL_TAIL_SECONDS: f32 = 0.25;
/// Seconds after the furniture use ends that `view` still logs.
const VIEW_TAIL_SECONDS: f32 = 2.0;

/// The windows of the frame channels that are on, and the frame count they share.
#[derive(Debug)]
pub(crate) struct FrameTrace {
    frame: u64,
    reveal: Option<TraceWindow>,
    view: Option<TraceWindow>,
    position: Option<TraceWindow>,
    last_location: Option<String>,
}

fn window_of(
    settings: Option<super::spec::WindowSettings>,
    tail_seconds: f32,
) -> Option<TraceWindow> {
    settings.map(|settings| {
        TraceWindow::new(WindowRule {
            tail_seconds,
            cap_seconds: settings.cap_seconds,
            every: settings.every,
        })
    })
}

impl FrameTrace {
    pub(crate) fn from_config(config: &DiagnosticsConfig) -> Self {
        Self {
            frame: 0,
            reveal: window_of(config.reveal, REVEAL_TAIL_SECONDS),
            view: window_of(config.view, VIEW_TAIL_SECONDS),
            position: window_of(config.position, 0.0),
            last_location: None,
        }
    }

    /// Whether any frame channel is on.
    pub(crate) fn is_active(&self) -> bool {
        self.reveal.is_some() || self.view.is_some() || self.position.is_some()
    }

    /// The lines of this frame.
    pub(crate) fn observe(&mut self, facts: &FrameFacts) -> Vec<Emission> {
        let n = self.frame;
        self.frame += 1;
        let location_changed = self
            .last_location
            .as_ref()
            .is_some_and(|last| *last != facts.location);
        self.last_location = Some(facts.location.clone());
        let seat_reached = matches!(
            facts.seat,
            FurniturePhase::Playing | FurniturePhase::Ended | FurniturePhase::Failed
        );
        let seated = facts.seat != FurniturePhase::Inactive;
        let mut emissions = Vec::new();
        let frame = FrameNumber { n, facts };
        advance(
            (Channel::Reveal, "reveal"),
            &mut self.reveal,
            WindowFacts {
                start: facts.phase == Phase::Revealing,
                stop: seat_reached,
            },
            &frame,
            reveal_line,
            &mut emissions,
        );
        advance(
            (Channel::View, "view"),
            &mut self.view,
            WindowFacts {
                start: seated,
                stop: !seated,
            },
            &frame,
            view_line,
            &mut emissions,
        );
        advance(
            (Channel::Position, "position"),
            &mut self.position,
            WindowFacts {
                start: location_changed,
                stop: false,
            },
            &frame,
            position_line,
            &mut emissions,
        );
        emissions
    }
}

struct FrameNumber<'a> {
    n: u64,
    facts: &'a FrameFacts,
}

/// Feeds a frame to the window of a channel and collects the lines it makes.
fn advance(
    (channel, name): (Channel, &str),
    window: &mut Option<TraceWindow>,
    window_facts: WindowFacts,
    frame: &FrameNumber<'_>,
    line_of: fn(u64, f32, &FrameFacts) -> String,
    out: &mut Vec<Emission>,
) {
    let Some(window) = window else {
        return;
    };
    let mut emit = |line: String| out.push(Emission { channel, line });
    match window.observe(window_facts, frame.facts.clock.dt) {
        WindowStep::Quiet | WindowStep::Skipped => {}
        WindowStep::Opened => {
            emit(format!("window {name} opened: n={}", frame.n));
            emit(line_of(frame.n, 0.0, frame.facts));
        }
        WindowStep::Logged { seconds } => emit(line_of(frame.n, seconds, frame.facts)),
        WindowStep::Closed {
            reason,
            frames,
            seconds,
        } => {
            let reason = match reason {
                CloseReason::Stop => "stop",
                CloseReason::Cap => "cap",
            };
            emit(format!(
                "window {name} closed: reason={reason} frames={frames} seconds={seconds:.3}"
            ));
        }
    }
}

/// Reads a frame and writes its lines; returns at once when no frame channel is on.
pub(crate) fn trace(clock: FrameClock, source: &impl FrameSource, trace: &mut FrameTrace) {
    if !trace.is_active() {
        return;
    }
    let facts = FrameFacts::read(clock, source);
    for emission in trace.observe(&facts) {
        emit_event(emission.channel, &emission.line);
    }
}

pub(crate) fn reveal_line(n: u64, seconds: f32, facts: &FrameFacts) -> String {
    let fade = match facts.fade {
        Some((FadeColour::White, alpha)) => format!("white:{alpha:.4}"),
        Some((FadeColour::Black, alpha)) => format!("black:{alpha:.4}"),
        None => "none".to_owned(),
    };
    format!(
        "reveal: n={n} t={seconds:.3} dt={:.6} world_dt={:.6} phase={:?} alpha={:.4} fade={fade} seat={:?}",
        facts.clock.dt, facts.clock.world_dt, facts.phase, facts.overlay_alpha, facts.seat
    )
}

pub(crate) fn view_line(n: u64, seconds: f32, facts: &FrameFacts) -> String {
    let (yaw, pitch) = degrees_of_direction(facts.camera_forward);
    let look_yaw = wrap_degrees(facts.look.0.to_degrees());
    let look_pitch = facts.look.1.to_degrees();
    format!(
        "view: n={n} t={seconds:.3} yaw_deg={yaw:.2} pitch_deg={pitch:.2} look_yaw_deg={look_yaw:.2} look_pitch_deg={look_pitch:.2} seat={:?}",
        facts.seat
    )
}

fn position_text(engine: Vec3) -> String {
    let position = position_from_engine(engine);
    format!("({:.2},{:.2},{:.2})", position.x, position.y, position.z)
}

pub(crate) fn position_line(n: u64, seconds: f32, facts: &FrameFacts) -> String {
    let (feet, eye, eye_height) = match facts.feet_and_eye {
        Some((feet, eye)) => (
            position_text(feet),
            position_text(eye),
            format!(
                "{:.2}",
                position_from_engine(eye).z - position_from_engine(feet).z
            ),
        ),
        None => ("none".to_owned(), "none".to_owned(), "none".to_owned()),
    };
    format!(
        "position: n={n} t={seconds:.3} feet={feet} eye={eye} eye_height={eye_height} cam={} move=({:.2},{:.2}) seat={:?}",
        position_text(facts.camera_eye),
        facts.move_dir.x,
        facts.move_dir.y,
        facts.seat
    )
}

/// The yaw and pitch in degrees of an engine-space direction, in the convention of the camera
/// controller: yaw is `atan2(z, x)` and pitch is positive up.
pub(crate) fn degrees_of_direction(direction: Vec3) -> (f32, f32) {
    let yaw = wrap_degrees(direction.z.atan2(direction.x).to_degrees());
    let pitch = direction.y.clamp(-1.0, 1.0).asin().to_degrees();
    (yaw, pitch)
}

/// `degrees` brought into (-180, 180]. Yaws are compared modulo 360: the controller's yaw keeps
/// growing with every turn.
pub(crate) fn wrap_degrees(degrees: f32) -> f32 {
    180.0 - (180.0 - degrees).rem_euclid(360.0)
}
