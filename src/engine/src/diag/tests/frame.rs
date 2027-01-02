//! What a frame is made of and how its lines read.

use std::cell::RefCell;
use std::f32::consts::TAU;

use glam::{Vec2, Vec3};

use super::window::facts;
use crate::anim::actor::FurniturePhase;
use crate::diag::frame::{
    FrameClock, FrameFacts, FrameSource, FrameTrace, degrees_of_direction, position_line,
    reveal_line, trace, view_line, wrap_degrees,
};
use crate::diag::test_support::{infos, only, with_config};
use crate::diag::{Channel, DiagnosticsConfig};
use crate::game_flow::Phase;
use crate::papyrus::FadeColour;

struct FakeSource {
    location: RefCell<String>,
}

impl FakeSource {
    fn at(location: &str) -> Self {
        Self {
            location: RefCell::new(location.to_owned()),
        }
    }
}

impl FrameSource for FakeSource {
    fn phase(&self) -> Phase {
        Phase::Revealing
    }

    fn overlay_alpha(&self) -> f32 {
        0.5
    }

    fn seat(&self) -> FurniturePhase {
        FurniturePhase::Starting
    }

    fn location(&self) -> String {
        self.location.borrow().clone()
    }

    fn feet_and_eye(&self) -> Option<(Vec3, Vec3)> {
        Some((Vec3::new(1.0, 2.0, 3.0), Vec3::new(4.0, 5.0, 6.0)))
    }

    fn camera_eye(&self) -> Vec3 {
        Vec3::new(7.0, 8.0, 9.0)
    }

    fn camera_forward(&self) -> Vec3 {
        Vec3::new(0.0, 0.0, 1.0)
    }

    fn look(&self) -> (f32, f32) {
        (0.1, 0.2)
    }

    fn move_dir(&self) -> Vec2 {
        Vec2::new(0.0, 1.0)
    }

    fn fade(&self) -> Option<(FadeColour, f32)> {
        Some((FadeColour::White, 0.75))
    }
}

fn direction(yaw: f32, pitch: f32) -> Vec3 {
    Vec3::new(
        yaw.cos() * pitch.cos(),
        pitch.sin(),
        yaw.sin() * pitch.cos(),
    )
}

fn view_facts(forward: Vec3, look: (f32, f32)) -> FrameFacts {
    FrameFacts {
        camera_forward: forward,
        look,
        ..facts(Phase::InGame, FurniturePhase::Inactive, "A")
    }
}

#[test]
fn facts_read_each_field_from_its_own_source() {
    let clock = FrameClock {
        dt: 0.25,
        world_dt: 0.5,
    };

    let read = FrameFacts::read(clock, &FakeSource::at("interior Test"));

    assert_eq!(
        read,
        FrameFacts {
            clock,
            phase: Phase::Revealing,
            overlay_alpha: 0.5,
            seat: FurniturePhase::Starting,
            location: "interior Test".to_owned(),
            feet_and_eye: Some((Vec3::new(1.0, 2.0, 3.0), Vec3::new(4.0, 5.0, 6.0))),
            camera_eye: Vec3::new(7.0, 8.0, 9.0),
            camera_forward: Vec3::new(0.0, 0.0, 1.0),
            look: (0.1, 0.2),
            move_dir: Vec2::new(0.0, 1.0),
            fade: Some((FadeColour::White, 0.75)),
        }
    );
}

#[test]
fn the_reveal_line_has_the_documented_shape() {
    let frame = FrameFacts {
        clock: FrameClock {
            dt: 0.015_625,
            world_dt: 0.0625,
        },
        phase: Phase::Revealing,
        overlay_alpha: 0.5,
        ..facts(Phase::InGame, FurniturePhase::Inactive, "A")
    };

    assert_eq!(
        reveal_line(41, 0.125, &frame),
        "reveal: n=41 t=0.125 dt=0.015625 world_dt=0.062500 phase=Revealing alpha=0.5000 fade=none seat=Inactive"
    );
}

#[test]
fn the_reveal_line_carries_the_alpha_and_colour_of_the_screen_fade_cover() {
    for (fade, text) in [
        (Some((FadeColour::White, 0.75)), "white:0.7500"),
        (Some((FadeColour::Black, 0.25)), "black:0.2500"),
        (None, "none"),
    ] {
        let frame = FrameFacts {
            fade,
            ..facts(Phase::Revealing, FurniturePhase::Inactive, "A")
        };

        assert_eq!(
            reveal_line(1, 0.25, &frame),
            format!(
                "reveal: n=1 t=0.250 dt=0.250000 world_dt=0.250000 phase=Revealing alpha=0.0000 fade={text} seat=Inactive"
            )
        );
    }
}

#[test]
fn the_view_line_prints_both_pairs_in_one_convention() {
    assert_eq!(
        view_line(7, 1.5, &view_facts(direction(0.5, -0.25), (0.5, -0.25))),
        "view: n=7 t=1.500 yaw_deg=28.65 pitch_deg=-14.32 look_yaw_deg=28.65 look_pitch_deg=-14.32 seat=Inactive"
    );
    assert_eq!(
        view_line(7, 1.5, &view_facts(direction(1.0, 0.5), (0.5, -0.25))),
        "view: n=7 t=1.500 yaw_deg=57.30 pitch_deg=28.65 look_yaw_deg=28.65 look_pitch_deg=-14.32 seat=Inactive",
        "the rendered and the controller pair are independent"
    );
    assert_eq!(
        view_line(
            7,
            1.5,
            &view_facts(direction(0.5, -0.25), (0.5 + TAU, -0.25))
        ),
        "view: n=7 t=1.500 yaw_deg=28.65 pitch_deg=-14.32 look_yaw_deg=28.65 look_pitch_deg=-14.32 seat=Inactive",
        "a controller yaw that has turned a full circle reads like the same view"
    );
    for up in [1.0, 1.000_000_1] {
        assert_eq!(
            view_line(0, 0.0, &view_facts(Vec3::new(0.0, up, 0.0), (0.0, 0.0))),
            "view: n=0 t=0.000 yaw_deg=0.00 pitch_deg=90.00 look_yaw_deg=0.00 look_pitch_deg=0.00 seat=Inactive",
            "straight up with y={up}"
        );
    }
}

#[test]
fn the_direction_of_the_axes_reads_in_the_controller_convention() {
    assert_eq!(degrees_of_direction(Vec3::X), (0.0, 0.0));
    let (yaw, pitch) = degrees_of_direction(Vec3::Z);
    assert!(
        (yaw - 90.0).abs() < 1e-4 && pitch.abs() < 1e-4,
        "{yaw} {pitch}"
    );
    let (yaw, _) = degrees_of_direction(Vec3::NEG_X);
    assert!((yaw.abs() - 180.0).abs() < 1e-3, "{yaw}");
    let (_, pitch) = degrees_of_direction(Vec3::NEG_Y);
    assert!((pitch + 90.0).abs() < 1e-4, "{pitch}");
}

#[test]
fn the_position_line_is_in_bethesda_units() {
    let placed = FrameFacts {
        feet_and_eye: Some((Vec3::new(1.0, 2.0, 3.0), Vec3::new(1.0, 12.0, 3.0))),
        camera_eye: Vec3::new(1.0, 12.0, 3.5),
        move_dir: Vec2::new(0.0, 1.0),
        ..facts(Phase::InGame, FurniturePhase::Inactive, "A")
    };

    assert_eq!(
        position_line(3, 0.75, &placed),
        "position: n=3 t=0.750 feet=(10.00,-30.00,20.00) eye=(10.00,-30.00,120.00) eye_height=100.00 cam=(10.00,-35.00,120.00) move=(0.00,1.00) seat=Inactive"
    );
    let unplaced = FrameFacts {
        feet_and_eye: None,
        ..placed
    };
    assert_eq!(
        position_line(3, 0.75, &unplaced),
        "position: n=3 t=0.750 feet=none eye=none eye_height=none cam=(10.00,-35.00,120.00) move=(0.00,1.00) seat=Inactive"
    );
}

#[test]
fn wrap_degrees_covers_the_range() {
    for (degrees, wrapped) in [
        (180.0, 180.0),
        (-180.0, 180.0),
        (540.0, 180.0),
        (400.0, 40.0),
        (-250.0, 110.0),
        (-190.0, 170.0),
        (181.0, -179.0),
        (0.0, 0.0),
    ] {
        assert_eq!(wrap_degrees(degrees), wrapped, "{degrees}");
    }
}

#[test]
fn trace_reads_the_frame_and_writes_the_lines_of_the_channels_that_are_on() {
    let _guard = with_config(only(Channel::Position));
    let mut state = FrameTrace::from_config(&only(Channel::Position));
    let source = FakeSource::at("interior A");
    let clock = FrameClock {
        dt: 0.25,
        world_dt: 0.25,
    };

    let logged = infos(|| {
        trace(clock, &source, &mut state);
        *source.location.borrow_mut() = "interior B".to_owned();
        trace(clock, &source, &mut state);
        trace(clock, &source, &mut state);
    });

    assert_eq!(logged.len(), 3, "{logged:?}");
    assert_eq!(logged[0], "window position opened: n=1");
    assert!(
        logged[1].starts_with("position: n=1 t=0.000 "),
        "{logged:?}"
    );
    assert!(
        logged[2].starts_with("position: n=2 t=0.250 "),
        "{logged:?}"
    );
}

#[test]
fn trace_with_the_channels_off_logs_nothing() {
    let _guard = with_config(DiagnosticsConfig::default());
    let mut state = FrameTrace::from_config(&DiagnosticsConfig::default());
    let source = FakeSource::at("interior A");
    let clock = FrameClock {
        dt: 0.25,
        world_dt: 0.25,
    };

    assert_eq!(
        infos(|| {
            trace(clock, &source, &mut state);
            trace(clock, &source, &mut state);
        }),
        Vec::<String>::new()
    );
}
