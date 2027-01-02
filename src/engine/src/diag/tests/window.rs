//! The window state machine and the frame channels built on it, with a quarter-second frame.

use glam::{Vec2, Vec3};

use crate::anim::actor::FurniturePhase;
use crate::diag::frame::{Emission, FrameClock, FrameFacts, FrameTrace};
use crate::diag::spec::WindowSettings;
use crate::diag::test_support::only;
use crate::diag::window::{CloseReason, TraceWindow, WindowFacts, WindowRule, WindowStep};
use crate::diag::{Channel, DiagnosticsConfig};
use crate::game_flow::Phase;

const DT: f32 = 0.25;

pub(super) fn facts(phase: Phase, seat: FurniturePhase, location: &str) -> FrameFacts {
    FrameFacts {
        clock: FrameClock {
            dt: DT,
            world_dt: DT,
        },
        phase,
        overlay_alpha: 0.0,
        seat,
        location: location.to_owned(),
        feet_and_eye: None,
        camera_eye: Vec3::ZERO,
        camera_forward: Vec3::X,
        look: (0.0, 0.0),
        move_dir: Vec2::ZERO,
        fade: None,
    }
}

/// The lines each frame of `frames` made on `channel`, as (frame index, line).
fn run(
    config: &DiagnosticsConfig,
    channel: Channel,
    frames: &[FrameFacts],
) -> Vec<(usize, String)> {
    let mut trace = FrameTrace::from_config(config);
    let mut lines = Vec::new();
    for (index, frame) in frames.iter().enumerate() {
        for Emission {
            channel: emitted,
            line,
        } in trace.observe(frame)
        {
            if emitted == channel {
                lines.push((index, line));
            }
        }
    }
    lines
}

fn frames_of(count: usize, make: impl Fn(usize) -> FrameFacts) -> Vec<FrameFacts> {
    (0..count).map(make).collect()
}

/// The `n=` of each content line (not a marker) of `prefix`.
fn logged_frames(lines: &[(usize, String)], prefix: &str) -> Vec<usize> {
    lines
        .iter()
        .filter(|(_, line)| line.starts_with(prefix))
        .map(|(index, _)| *index)
        .collect()
}

fn marker_lines(lines: &[(usize, String)]) -> Vec<(usize, &str)> {
    lines
        .iter()
        .filter(|(_, line)| line.starts_with("window "))
        .map(|(index, line)| (*index, line.as_str()))
        .collect()
}

fn config_with(channel: Channel, every: u32, cap_seconds: f32) -> DiagnosticsConfig {
    let mut config = only(channel);
    let settings = Some(WindowSettings { every, cap_seconds });
    match channel {
        Channel::Reveal => config.reveal = settings,
        Channel::View => config.view = settings,
        Channel::Position => config.position = settings,
        _ => unreachable!("a window channel"),
    }
    config
}

fn reveal_frames(revealing_from: usize, seat_from: usize, count: usize) -> Vec<FrameFacts> {
    frames_of(count, |index| {
        let phase = match index {
            index if index < revealing_from => Phase::Loading,
            index if index < 8 => Phase::Revealing,
            _ => Phase::InGame,
        };
        let seat = if index < seat_from {
            FurniturePhase::Inactive
        } else {
            FurniturePhase::Playing
        };
        facts(phase, seat, "interior A")
    })
}

#[test]
fn reveal_runs_from_the_reveal_edge_through_the_seat_frame_and_one_tail_frame() {
    let lines = run(
        &only(Channel::Reveal),
        Channel::Reveal,
        &reveal_frames(3, 8, 13),
    );

    assert_eq!(
        logged_frames(&lines, "reveal:"),
        (3..=9).collect::<Vec<_>>()
    );
    assert_eq!(
        marker_lines(&lines),
        [
            (3, "window reveal opened: n=3"),
            (
                10,
                "window reveal closed: reason=stop frames=7 seconds=1.750"
            ),
        ]
    );
}

#[test]
fn a_seat_already_reached_at_the_reveal_edge_stops_at_once() {
    let lines = run(
        &only(Channel::Reveal),
        Channel::Reveal,
        &reveal_frames(3, 0, 9),
    );

    assert_eq!(logged_frames(&lines, "reveal:"), [3, 4]);
    assert_eq!(
        marker_lines(&lines).last(),
        Some(&(
            5,
            "window reveal closed: reason=stop frames=2 seconds=0.500"
        ))
    );
}

#[test]
fn the_seat_is_a_level_and_ended_or_failed_count_as_reached() {
    for seat in [
        FurniturePhase::Playing,
        FurniturePhase::Ended,
        FurniturePhase::Failed,
    ] {
        let frames = frames_of(9, |index| {
            let phase = if index < 3 {
                Phase::Loading
            } else {
                Phase::Revealing
            };
            facts(phase, seat, "interior A")
        });

        let lines = run(&only(Channel::Reveal), Channel::Reveal, &frames);

        assert_eq!(logged_frames(&lines, "reveal:"), [3, 4], "{seat:?}");
    }
    let starting = frames_of(9, |index| {
        let phase = if index < 3 {
            Phase::Loading
        } else {
            Phase::Revealing
        };
        facts(phase, FurniturePhase::Starting, "interior A")
    });
    let lines = run(&only(Channel::Reveal), Channel::Reveal, &starting);
    assert_eq!(
        logged_frames(&lines, "reveal:"),
        (3..=8).collect::<Vec<_>>(),
        "a seat that is only starting is not reached"
    );
}

fn seat_sequence(count: usize, seats: &[(usize, FurniturePhase)]) -> Vec<FrameFacts> {
    frames_of(count, |index| {
        let seat = seats
            .iter()
            .rev()
            .find(|(from, _)| *from <= index)
            .map_or(FurniturePhase::Inactive, |(_, seat)| *seat);
        facts(Phase::InGame, seat, "interior A")
    })
}

const FURNITURE_USE: [(usize, FurniturePhase); 5] = [
    (0, FurniturePhase::Inactive),
    (2, FurniturePhase::Starting),
    (3, FurniturePhase::Playing),
    (4, FurniturePhase::Ended),
    (7, FurniturePhase::Inactive),
];

#[test]
fn view_spans_the_furniture_use_and_two_seconds_after() {
    let lines = run(
        &only(Channel::View),
        Channel::View,
        &seat_sequence(20, &FURNITURE_USE),
    );

    assert_eq!(logged_frames(&lines, "view:"), (2..=15).collect::<Vec<_>>());
    assert_eq!(
        marker_lines(&lines),
        [
            (2, "window view opened: n=2"),
            (
                16,
                "window view closed: reason=stop frames=14 seconds=3.500"
            ),
        ]
    );
}

#[test]
fn a_window_closes_at_the_cap_when_no_stop_comes() {
    let frames = frames_of(10, |index| {
        facts(
            Phase::InGame,
            FurniturePhase::Inactive,
            if index < 2 {
                "interior A"
            } else {
                "interior B"
            },
        )
    });

    let lines = run(
        &config_with(Channel::Position, 1, 1.0),
        Channel::Position,
        &frames,
    );

    assert_eq!(logged_frames(&lines, "position:"), [2, 3, 4, 5]);
    assert_eq!(
        marker_lines(&lines).last(),
        Some(&(
            6,
            "window position closed: reason=cap frames=4 seconds=1.000"
        ))
    );
}

#[test]
fn every_n_logs_the_first_and_every_nth_frame_of_the_window() {
    let frames = frames_of(13, |index| {
        facts(
            Phase::InGame,
            FurniturePhase::Inactive,
            if index < 1 {
                "interior A"
            } else {
                "interior B"
            },
        )
    });

    let lines = run(
        &config_with(Channel::Position, 3, 2.5),
        Channel::Position,
        &frames,
    );

    assert_eq!(logged_frames(&lines, "position:"), [1, 4, 7, 10]);
    assert_eq!(
        marker_lines(&lines).last(),
        Some(&(
            11,
            "window position closed: reason=cap frames=4 seconds=2.500"
        ))
    );
}

#[test]
fn a_second_furniture_use_opens_a_second_window() {
    let uses = [
        (2, FurniturePhase::Starting),
        (3, FurniturePhase::Playing),
        (7, FurniturePhase::Inactive),
        (24, FurniturePhase::Starting),
        (25, FurniturePhase::Playing),
        (28, FurniturePhase::Inactive),
    ];

    let lines = run(
        &only(Channel::View),
        Channel::View,
        &seat_sequence(40, &uses),
    );

    assert_eq!(
        marker_lines(&lines),
        [
            (2, "window view opened: n=2"),
            (
                16,
                "window view closed: reason=stop frames=14 seconds=3.500"
            ),
            (24, "window view opened: n=24"),
            (
                37,
                "window view closed: reason=stop frames=13 seconds=3.250"
            ),
        ]
    );
}

#[test]
fn the_first_frame_is_only_a_baseline() {
    let starting = frames_of(6, |_| facts(Phase::InGame, FurniturePhase::Starting, "A"));
    assert_eq!(run(&only(Channel::View), Channel::View, &starting), []);

    let still = frames_of(6, |_| facts(Phase::InGame, FurniturePhase::Inactive, "A"));
    assert_eq!(run(&only(Channel::Position), Channel::Position, &still), []);
}

#[test]
fn an_open_window_ignores_further_edges() {
    let seats = [
        (2, FurniturePhase::Starting),
        (3, FurniturePhase::Inactive),
        (4, FurniturePhase::Starting),
        (5, FurniturePhase::Inactive),
    ];

    let lines = run(
        &only(Channel::View),
        Channel::View,
        &seat_sequence(8, &seats),
    );

    assert_eq!(
        marker_lines(&lines),
        [(2, "window view opened: n=2")],
        "the second edge is inside the tail"
    );
}

#[test]
fn a_location_change_opens_one_window_at_the_change() {
    let frames = frames_of(9, |index| {
        facts(
            Phase::InGame,
            FurniturePhase::Inactive,
            if index < 5 {
                "interior A"
            } else {
                "exterior B"
            },
        )
    });

    let lines = run(&only(Channel::Position), Channel::Position, &frames);

    assert_eq!(marker_lines(&lines), [(5, "window position opened: n=5")]);
    assert_eq!(logged_frames(&lines, "position:"), [5, 6, 7, 8]);
}

#[test]
fn a_closed_window_logs_nothing_however_long() {
    let mut window = TraceWindow::new(WindowRule {
        tail_seconds: 0.0,
        cap_seconds: 1.0,
        every: 1,
    });
    let calm = WindowFacts {
        start: false,
        stop: false,
    };
    let start = WindowFacts {
        start: true,
        stop: false,
    };
    assert_eq!(window.observe(calm, DT), WindowStep::Quiet);
    assert_eq!(window.observe(start, DT), WindowStep::Opened);
    let mut closed = None;
    for _ in 0..10 {
        let step = window.observe(calm, DT);
        if matches!(step, WindowStep::Closed { .. }) {
            closed = Some(step);
            break;
        }
    }
    assert_eq!(
        closed,
        Some(WindowStep::Closed {
            reason: CloseReason::Cap,
            frames: 4,
            seconds: 1.0
        })
    );

    for _ in 0..1000 {
        assert_eq!(window.observe(calm, DT), WindowStep::Quiet);
    }
}

#[test]
fn the_frame_counter_counts_every_observed_frame() {
    let frames = frames_of(5, |index| {
        let phase = if index < 1 {
            Phase::Loading
        } else {
            Phase::Revealing
        };
        facts(phase, FurniturePhase::Inactive, "A")
    });

    let lines = run(&only(Channel::Reveal), Channel::Reveal, &frames);

    let numbers: Vec<&str> = lines
        .iter()
        .filter(|(_, line)| line.starts_with("reveal:"))
        .filter_map(|(_, line)| line.split_whitespace().nth(1))
        .collect();
    assert_eq!(numbers, ["n=1", "n=2", "n=3", "n=4"]);
}

#[test]
fn a_trace_with_no_channel_is_inactive_and_one_with_a_channel_is_active() {
    let mut off = FrameTrace::from_config(&DiagnosticsConfig::default());
    assert!(!off.is_active());
    for _ in 0..4 {
        assert_eq!(
            off.observe(&facts(Phase::Revealing, FurniturePhase::Starting, "A")),
            []
        );
    }
    assert!(FrameTrace::from_config(&only(Channel::View)).is_active());
    assert!(
        !FrameTrace::from_config(&DiagnosticsConfig {
            stages: true,
            ..DiagnosticsConfig::default()
        })
        .is_active(),
        "an event channel is not a frame channel"
    );
}
