use super::*;
use crate::rendering::voice_lines::tests::request;

const INSTANCE: u64 = 27;
const OPEN: LineFrame = LineFrame {
    phase: Phase::InGame,
    released: true,
    menu_open: false,
    dt: 1.0,
};
const LOADING: LineFrame = LineFrame {
    phase: Phase::Loading,
    ..OPEN
};
const MENU: LineFrame = LineFrame {
    menu_open: true,
    ..OPEN
};

fn active(line: StartedLine) -> (LineWaits, SoundWaitToken) {
    let mut lines = LineWaits::default();
    let token = lines.enqueue(request());
    let _ = lines.take_batch(OPEN);
    lines.finish_start(token, Ok(line));
    (lines, token)
}

fn finite(pauses_in_menus: bool) -> StartedLine {
    StartedLine {
        instance: Some(INSTANCE),
        duration: Some(1.0),
        pauses_in_menus,
    }
}

#[test]
fn enqueue_assigns_distinct_tokens() {
    let earlier = LineWaits::default().play_line(request());
    let later = LineWaits::default().play_line(request());

    assert!(earlier.0 > 0 && later > earlier);
}

#[test]
fn cancel_active_queues_stop() {
    let (mut lines, token) = active(finite(false));
    lines.stop_line(token);
    lines.stop_line(token);

    assert_eq!(lines.take_batch(OPEN).cuts, [INSTANCE]);
    assert_eq!(lines.drain_ends(), [(token, SoundWaitEnd::Cut)]);
}

#[test]
fn cancel_pending_drops_request() {
    let mut lines = LineWaits::default();
    let token = lines.enqueue(request());
    lines.cancel(token);

    assert!(lines.take_batch(OPEN).starts.is_empty());
    assert_eq!(lines.drain_ends(), [(token, SoundWaitEnd::Cut)]);
}

#[test]
fn ends_are_drained_once() {
    let (mut lines, token) = active(finite(false));
    lines.advance(OPEN);

    assert_eq!(lines.drain_ends(), [(token, SoundWaitEnd::Finished)]);
    assert_eq!(
        lines.drain_ends(),
        [] as [(SoundWaitToken, SoundWaitEnd); 0]
    );
}

#[test]
fn nonpausing_line_advances_in_nonpausing_menu() {
    let (mut lines, token) = active(finite(false));
    lines.advance(MENU);

    assert_eq!(lines.drain_ends(), [(token, SoundWaitEnd::Finished)]);
}

#[test]
fn pausing_line_holds_in_menu() {
    let (mut lines, token) = active(finite(true));
    lines.advance(MENU);

    assert_eq!(
        lines.drain_ends(),
        [] as [(SoundWaitToken, SoundWaitEnd); 0]
    );
    lines.advance(OPEN);
    assert_eq!(lines.drain_ends(), [(token, SoundWaitEnd::Finished)]);
}

#[test]
fn closed_gate_holds_clock() {
    let (mut lines, token) = active(finite(false));
    for frame in [
        LOADING,
        LineFrame {
            released: false,
            ..OPEN
        },
        LineFrame { dt: 0.0, ..MENU },
    ] {
        lines.advance(frame);
        assert_eq!(
            lines.drain_ends(),
            [] as [(SoundWaitToken, SoundWaitEnd); 0]
        );
    }
    lines.advance(OPEN);
    assert_eq!(lines.drain_ends(), [(token, SoundWaitEnd::Finished)]);
}

#[test]
fn later_loading_does_not_start() {
    let mut lines = LineWaits::default();
    lines.observe_world(true);
    lines.enqueue(request());

    assert!(lines.take_batch(LOADING).starts.is_empty());
    assert!(!audio_gate(Phase::Loading, true));
    assert!(!audio_gate(Phase::Revealing, false));
    assert!(audio_gate(Phase::Revealing, true));
    assert_eq!(lines.take_batch(OPEN).starts.len(), 1);
}

#[test]
fn initial_loading_preserves_requests() {
    let mut lines = LineWaits::default();
    let token = lines.enqueue(request());
    lines.observe_world(false);
    lines.cut_on_world_exit();

    assert!(lines.take_batch(LOADING).starts.is_empty());
    assert_eq!(
        lines.drain_ends(),
        [] as [(SoundWaitToken, SoundWaitEnd); 0]
    );
    assert_eq!(lines.take_batch(OPEN).starts[0].token, token);
}

#[test]
fn world_exit_refuses_pending() {
    let mut lines = LineWaits::default();
    lines.observe_world(true);
    let token = lines.enqueue(request());
    lines.observe_world(false);
    lines.cut_on_world_exit();

    assert_eq!(lines.drain_ends(), [(token, SoundWaitEnd::Refused)]);
    assert!(lines.take_batch(OPEN).starts.is_empty());
}

#[test]
fn later_loading_survives_repeated_cuts() {
    let (mut lines, old) = active(finite(false));
    lines.observe_world(true);
    lines.observe_world(false);
    lines.cut_on_world_exit();
    assert_eq!(lines.drain_ends(), [(old, SoundWaitEnd::Refused)]);

    let loading = lines.enqueue(request());
    lines.cut_on_world_exit();
    lines.cut_on_world_exit();
    assert_eq!(
        lines.drain_ends(),
        [] as [(SoundWaitToken, SoundWaitEnd); 0]
    );
    assert_eq!(lines.take_batch(OPEN).starts[0].token, loading);
}

#[test]
fn no_instance_and_no_duration_stays_active_until_cut() {
    let (mut lines, token) = active(StartedLine {
        instance: None,
        duration: None,
        pauses_in_menus: false,
    });
    lines.advance(OPEN);
    assert_eq!(
        lines.drain_ends(),
        [] as [(SoundWaitToken, SoundWaitEnd); 0]
    );

    lines.cancel(token);
    assert_eq!(lines.drain_ends(), [(token, SoundWaitEnd::Cut)]);
}

#[test]
fn cancelled_start_never_resurrects() {
    let mut lines = LineWaits::default();
    let token = lines.enqueue(request());
    let _ = lines.take_batch(OPEN);
    lines.cancel(token);
    lines.finish_start(token, Ok(finite(false)));
    lines.advance(OPEN);

    assert_eq!(lines.take_batch(OPEN).cuts, [INSTANCE]);
    assert_eq!(lines.drain_ends(), [(token, SoundWaitEnd::Cut)]);
}

#[test]
fn failed_start_result_only_ends_once() {
    let mut lines = LineWaits::default();
    let token = lines.enqueue(request());
    let _ = lines.take_batch(OPEN);
    lines.finish_start(token, Err(LineFailure::NoVoiceData));
    lines.finish_start(token, Err(LineFailure::NoVoiceData));

    assert_eq!(lines.drain_ends(), [(token, SoundWaitEnd::Refused)]);
    assert_eq!(
        lines.drain_ends(),
        [] as [(SoundWaitToken, SoundWaitEnd); 0]
    );
}

#[test]
fn world_exit_refuses_an_in_flight_start() {
    let mut lines = LineWaits::default();
    lines.observe_world(true);
    let token = lines.play_line(request());
    assert_eq!(lines.take_batch(OPEN).starts[0].token, token);

    lines.cut_on_world_exit();

    assert_eq!(lines.drain_ends(), [(token, SoundWaitEnd::Refused)]);
    lines.finish_start(token, Ok(finite(false)));
    assert_eq!(lines.take_batch(LOADING).cuts, [INSTANCE]);
    lines.advance(OPEN);
    assert_eq!(
        lines.drain_ends(),
        [] as [(SoundWaitToken, SoundWaitEnd); 0]
    );
}

#[test]
fn repeated_success_does_not_stop_the_active_instance() {
    let (mut lines, token) = active(finite(false));

    lines.finish_start(token, Ok(finite(false)));

    assert_eq!(lines.take_batch(OPEN).cuts, [] as [u64; 0]);
    lines.advance(OPEN);
    assert_eq!(lines.drain_ends(), [(token, SoundWaitEnd::Finished)]);
}
