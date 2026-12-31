//! Attacks on the reset rule: a reset clears progress either way and starts the quest again only
//! if it is start-game enabled (jobs `20261215-0324-quests_hud_named_reset` and
//! `20261215-0230-quests_console_rules`, console command `resetquest`).

use crate::sim::quests::errors::ResetOutcome;
use crate::sim::quests::events::{ObjectiveFlags, QuestEvent, QuestNotice};
use crate::sim::quests::objectives::ObjectiveChange;
use crate::sim::quests::test_support::*;

const OBJECTIVE: i32 = 10;

fn stage_set(stage: u16) -> QuestEvent {
    QuestEvent::StageSet {
        quest: qk(Q1),
        stage,
        entries: Vec::new(),
        startup: false,
    }
}

fn show() -> ObjectiveChange {
    ObjectiveChange::Displayed {
        value: true,
        force: false,
    }
}

/// A running quest with a stage done, a displayed and a completed objective, and a shutdown stage.
fn running_with_progress(flags: u32) -> Harness {
    let record = with_stage(
        with_stage(with_objectives(quest(Q1, flags), &[10]), 10, 0, Vec::new()),
        90,
        SHUTDOWN,
        Vec::new(),
    );
    let mut harness = Harness::plain(vec![record]);
    harness.start(Q1).unwrap();
    harness.set_stage(Q1, 10).unwrap();
    harness
        .system
        .set_objective(&qk(Q1), OBJECTIVE, show())
        .unwrap();
    harness
        .system
        .set_objective(&qk(Q1), OBJECTIVE, ObjectiveChange::Completed(true))
        .unwrap();
    harness.settle();
    harness
}

fn reset(harness: &mut Harness) -> Result<ResetOutcome, crate::sim::quests::errors::ResetError> {
    harness.run(|system, world, scripts| system.reset(&qk(Q1), world, scripts))
}

#[test]
fn a_reset_clears_stages_objectives_and_the_stage_marker_whatever_the_flag() {
    for flags in [0, START_GAME_ENABLED] {
        let mut harness = running_with_progress(flags);

        reset(&mut harness).unwrap();

        let state = harness.state(Q1);
        assert!(state.stages_done.is_empty(), "flags {flags:#x}");
        assert_eq!(state.current_stage(), 0, "flags {flags:#x}");
        assert_eq!(
            harness.system.objective_flags(&qk(Q1), OBJECTIVE),
            Ok(ObjectiveFlags::default()),
            "flags {flags:#x}"
        );
    }
}

/// `resetquest 2Djam` (not start-game enabled) left the quest `Stopped`.
#[test]
fn a_reset_of_a_running_quest_without_the_flag_runs_the_shutdown_stage_and_never_starts_it() {
    let mut harness = running_with_progress(0);

    let outcome = reset(&mut harness);

    assert_eq!(outcome, Ok(ResetOutcome::Reset));
    assert!(!harness.state(Q1).is_running());
    assert_eq!(
        harness.events(),
        [
            stage_set(90),
            QuestEvent::Stopped { quest: qk(Q1) },
            QuestEvent::Reset { quest: qk(Q1) },
        ]
    );
}

/// `resetquest FFDiamondCity08` (start-game enabled) left the quest `Running`.
#[test]
fn a_reset_of_a_running_start_game_quest_reports_stop_then_reset_then_start() {
    let mut harness = running_with_progress(START_GAME_ENABLED);

    let outcome = reset(&mut harness);

    assert_eq!(outcome, Ok(ResetOutcome::Restarted));
    assert!(harness.state(Q1).is_running());
    assert_eq!(
        harness.events(),
        [
            stage_set(90),
            QuestEvent::Stopped { quest: qk(Q1) },
            QuestEvent::Reset { quest: qk(Q1) },
            QuestEvent::Started {
                quest: qk(Q1),
                story: None,
            },
        ]
    );
}

/// The HUD tells the start of a quest by its `Started` notice and forgets the objectives then. A
/// reset that does not restart gives no such notice, so a shown objective that the reset cleared
/// and the player sees shown again must reach the HUD as something other than the unchanged
/// notice it was before.
#[test]
#[ignore = "attack finding: a reset without a restart gives the HUD no notice, see the findings note"]
fn showing_a_cleared_objective_again_after_a_reset_without_restart_is_told_apart() {
    let mut harness = running_with_progress(0);
    reset(&mut harness).unwrap();
    harness.settle();

    harness
        .system
        .set_objective(&qk(Q1), OBJECTIVE, show())
        .unwrap();

    let notices = harness.notices();
    assert!(
        notices.iter().any(|notice| matches!(
            notice,
            QuestNotice::Started { .. } | QuestNotice::ObjectiveChanged { forced: true, .. }
        )),
        "the HUD cannot tell this shown objective from one it already told: {notices:?}"
    );
}
