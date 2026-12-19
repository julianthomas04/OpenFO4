//! Attacks on the HUD quest lines: the measured vanilla wording and the memory of what the player
//! was already told.

use super::*;

const Q: &str = "000801:Test.esm";
const OBJECTIVE_TEXT: &str = "Give Sheffield a Nuka-Cola";

/// One quest that is named, visible and has one objective text.
struct Source {
    named: bool,
    visible: bool,
}

impl QuestTextSource for Source {
    fn visible(&self, _quest: &QuestKey) -> bool {
        self.visible
    }

    fn name(&self, _quest: &QuestKey) -> Option<String> {
        self.named.then(|| "Hearth".to_owned())
    }

    fn objective_text(&self, _quest: &QuestKey, _objective: u16) -> Option<String> {
        Some(OBJECTIVE_TEXT.to_owned())
    }
}

fn named_source() -> Source {
    Source {
        named: true,
        visible: true,
    }
}

fn texts_with_completed(words: &str) -> QuestTexts {
    QuestTexts {
        objective_completed: Some(Arc::from(words)),
        ..QuestTexts::default()
    }
}

fn quest() -> QuestKey {
    QuestKey::new(Q)
}

fn objective(displayed: bool, completed: bool) -> QuestNotice {
    QuestNotice::ObjectiveChanged {
        quest: quest(),
        objective: 10,
        state: ObjectiveFlags {
            displayed,
            completed,
            failed: false,
        },
        forced: false,
    }
}

fn as_text(lines: &[Arc<str>]) -> Vec<String> {
    lines.iter().map(ToString::to_string).collect()
}

/// Job `20261215-0221-quests_hud_completed`, console command `setobjectivecompleted
/// FFDiamondCity08 10 1`: "Completed: Give Sheffield a Nuka-Cola". The game setting holds the word
/// with or without a colon; the line carries exactly one.
#[test]
fn the_completed_objective_line_has_one_colon_whether_or_not_the_setting_ends_in_one() {
    for words in ["Completed", "Completed:"] {
        let mut feedback = QuestFeedback::new(texts_with_completed(words));
        feedback.lines(vec![objective(true, false)], &named_source());

        let lines = feedback.lines(vec![objective(true, true)], &named_source());

        assert_eq!(
            as_text(&lines),
            ["Completed: Give Sheffield a Nuka-Cola"],
            "setting {words:?}"
        );
    }
}

/// Jobs `20261215-0221-quests_hud_completed` (`completequest`) and
/// `20261215-0227-quests_hud_stage_flag` (`setstage FFDiamondCity02 100`): no quest-completed line.
/// A frame that completes an objective and then the quest shows the objective line alone.
#[test]
fn completing_the_last_objective_and_then_the_quest_shows_the_objective_line_alone() {
    let mut feedback = QuestFeedback::new(texts_with_completed("Completed"));
    feedback.lines(vec![objective(true, false)], &named_source());

    let lines = feedback.lines(
        vec![
            objective(true, true),
            QuestNotice::Completed { quest: quest() },
        ],
        &named_source(),
    );

    assert_eq!(as_text(&lines), ["Completed: Give Sheffield a Nuka-Cola"]);
}

/// A restart forgets the objective flags, so the completed line shows again, not only the shown
/// one.
#[test]
fn a_quest_started_again_tells_a_completed_objective_again() {
    let mut feedback = QuestFeedback::new(texts_with_completed("Completed"));
    feedback.lines(
        vec![objective(true, false), objective(true, true)],
        &named_source(),
    );

    let lines = feedback.lines(
        vec![
            QuestNotice::Started { quest: quest() },
            objective(true, false),
            objective(true, true),
        ],
        &named_source(),
    );

    assert_eq!(
        as_text(&lines),
        [OBJECTIVE_TEXT, "Completed: Give Sheffield a Nuka-Cola"]
    );
}

/// Only a visible named quest gets the bare shown line (job `20261215-0324-quests_hud_named_reset`)
/// or the completed line (job `20261215-0221-quests_hud_completed`).
#[test]
fn a_named_quest_the_player_cannot_see_gets_neither_the_bare_nor_the_completed_line() {
    let hidden = Source {
        named: true,
        visible: false,
    };
    let mut feedback = QuestFeedback::new(texts_with_completed("Completed"));

    let lines = feedback.lines(vec![objective(true, false), objective(true, true)], &hidden);

    assert_eq!(lines, []);
}

/// The memory is per quest: another quest's start must not make this quest's shown objective
/// speak again.
#[test]
fn the_start_of_another_quest_does_not_make_a_shown_objective_speak_again() {
    let mut feedback = QuestFeedback::new(QuestTexts::default());
    feedback.lines(vec![objective(true, false)], &named_source());
    let other = QuestNotice::Started {
        quest: QuestKey::new("000802:Test.esm"),
    };

    let lines = feedback.lines(vec![other, objective(true, false)], &named_source());

    assert_eq!(lines, []);
}
