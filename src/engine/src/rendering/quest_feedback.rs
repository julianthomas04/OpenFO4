//! The HUD lines for what happens to quests: started, an objective shown, completed or failed,
//! and the quest completed or failed.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::game_text::non_blank;
use crate::assets::db::DbClient;
use crate::sim::{ObjectiveFlags, QuestKey, QuestNotice, SimWorld};

/// The game settings holding the words in front of a quest line. To measure: the names, and
/// whether vanilla puts the words and the text on one line, on two lines or in a banner.
const STARTED_SETTING: &str = "sQuestStarted";
const COMPLETED_SETTING: &str = "sQuestCompleted";
const FAILED_SETTING: &str = "sQuestFailed";
const OBJECTIVE_COMPLETED_SETTING: &str = "sObjectiveCompleted";
const OBJECTIVE_FAILED_SETTING: &str = "sObjectiveFailed";

/// The words in front of each kind of line; a setting the database lacks leaves its line
/// without them. A newly shown objective has none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct QuestTexts {
    started: Option<Arc<str>>,
    completed: Option<Arc<str>>,
    failed: Option<Arc<str>>,
    objective_completed: Option<Arc<str>>,
    objective_failed: Option<Arc<str>>,
}

impl QuestTexts {
    pub(super) fn load(db: &DbClient) -> Self {
        let texts = Self {
            started: read_setting(db, STARTED_SETTING),
            completed: read_setting(db, COMPLETED_SETTING),
            failed: read_setting(db, FAILED_SETTING),
            objective_completed: read_setting(db, OBJECTIVE_COMPLETED_SETTING),
            objective_failed: read_setting(db, OBJECTIVE_FAILED_SETTING),
        };
        tracing::info!("quests: HUD texts from game settings: {texts:?}");
        texts
    }
}

fn read_setting(db: &DbClient, name: &'static str) -> Option<Arc<str>> {
    match db.get_game_setting_string(name) {
        Ok(text) => non_blank(text.as_deref()).map(Arc::from),
        Err(error) => {
            tracing::warn!("quests: game setting {name} not read: {error:#}");
            None
        }
    }
}

/// What the lines need to know about a quest.
pub(super) trait QuestTextSource {
    fn visible(&self, quest: &QuestKey) -> bool;
    fn name(&self, quest: &QuestKey) -> Option<String>;
    fn objective_text(&self, quest: &QuestKey, objective: u16) -> Option<String>;
}

impl QuestTextSource for SimWorld {
    fn visible(&self, quest: &QuestKey) -> bool {
        self.quest_visible_to_player(quest)
    }

    fn name(&self, quest: &QuestKey) -> Option<String> {
        self.quest_display_name(quest)
    }

    fn objective_text(&self, quest: &QuestKey, objective: u16) -> Option<String> {
        self.quest_objective_text(quest, objective)
    }
}

/// Turns the notices of a frame into HUD lines, remembering what it already told the player.
#[derive(Debug, Default)]
pub(super) struct QuestFeedback {
    texts: QuestTexts,
    /// Quests whose start the player was told.
    announced: HashSet<QuestKey>,
    /// The flags of each objective at its last notice, to tell what changed.
    objectives: HashMap<(QuestKey, u16), ObjectiveFlags>,
}

impl QuestFeedback {
    pub(super) fn new(texts: QuestTexts) -> Self {
        Self {
            texts,
            ..Self::default()
        }
    }

    /// The lines for the notices, in order. A quest the player cannot see gets none; a quest
    /// that becomes visible after it started, by showing its first objective, is announced then.
    pub(super) fn lines(
        &mut self,
        notices: Vec<QuestNotice>,
        source: &dyn QuestTextSource,
    ) -> Vec<Arc<str>> {
        let mut lines = Vec::new();
        for notice in notices {
            match notice {
                QuestNotice::Started { quest } => {
                    self.announced.remove(&quest);
                    self.objectives.retain(|(owner, _), _| owner != &quest);
                    self.announce(&quest, source, &mut lines);
                }
                QuestNotice::ObjectiveChanged {
                    quest,
                    objective,
                    state,
                    forced,
                } => {
                    let before = self
                        .objectives
                        .insert((quest.clone(), objective), state)
                        .unwrap_or_default();
                    self.announce(&quest, source, &mut lines);
                    if self.announced.contains(&quest) {
                        self.objective_line(&quest, objective, (before, state), forced, source)
                            .into_iter()
                            .for_each(|line| lines.push(line));
                    }
                }
                QuestNotice::Completed { quest } => {
                    Self::ended(&quest, self.texts.completed.as_ref(), source, &mut lines);
                }
                QuestNotice::Failed { quest } => {
                    Self::ended(&quest, self.texts.failed.as_ref(), source, &mut lines);
                }
            }
        }
        lines
    }

    /// The start line, once, for a quest the player can see.
    fn announce(
        &mut self,
        quest: &QuestKey,
        source: &dyn QuestTextSource,
        lines: &mut Vec<Arc<str>>,
    ) {
        if self.announced.contains(quest) || !source.visible(quest) {
            return;
        }
        self.announced.insert(quest.clone());
        if let Some(name) = source.name(quest) {
            lines.push(line(self.texts.started.as_ref(), &name));
        }
    }

    fn ended(
        quest: &QuestKey,
        words: Option<&Arc<str>>,
        source: &dyn QuestTextSource,
        lines: &mut Vec<Arc<str>>,
    ) {
        if !source.visible(quest) {
            return;
        }
        if let Some(name) = source.name(quest) {
            lines.push(line(words, &name));
        }
    }

    fn objective_line(
        &self,
        quest: &QuestKey,
        objective: u16,
        (before, after): (ObjectiveFlags, ObjectiveFlags),
        forced: bool,
        source: &dyn QuestTextSource,
    ) -> Option<Arc<str>> {
        let words = if after.completed && !before.completed {
            self.texts.objective_completed.as_ref()
        } else if after.failed && !before.failed {
            self.texts.objective_failed.as_ref()
        } else if after.displayed
            && !after.completed
            && !after.failed
            && (!before.displayed || forced)
        {
            None
        } else {
            return None;
        };
        let text = source.objective_text(quest, objective)?;
        Some(line(words, &text))
    }
}

/// The words, one space, the text; the text alone where the game setting has no words.
fn line(words: Option<&Arc<str>>, text: &str) -> Arc<str> {
    match words {
        Some(words) => format!("{} {text}", words.trim_end()).into(),
        None => text.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const Q: &str = "000801:Test.esm";

    #[derive(Default)]
    struct Fake {
        visible: HashSet<String>,
        names: HashMap<String, String>,
        objectives: HashMap<(String, u16), String>,
    }

    impl Fake {
        fn quest(mut self, key: &str, name: &str, visible: bool) -> Self {
            self.names.insert(key.to_owned(), name.to_owned());
            if visible {
                self.visible.insert(key.to_owned());
            }
            self
        }

        fn objective(mut self, key: &str, index: u16, text: &str) -> Self {
            self.objectives
                .insert((key.to_owned(), index), text.to_owned());
            self
        }
    }

    impl QuestTextSource for Fake {
        fn visible(&self, quest: &QuestKey) -> bool {
            self.visible.contains(quest.as_str())
        }

        fn name(&self, quest: &QuestKey) -> Option<String> {
            self.names.get(quest.as_str()).cloned()
        }

        fn objective_text(&self, quest: &QuestKey, objective: u16) -> Option<String> {
            self.objectives
                .get(&(quest.as_str().to_owned(), objective))
                .cloned()
        }
    }

    fn texts() -> QuestTexts {
        let words = |text: &str| Some(Arc::from(text));
        QuestTexts {
            started: words("Started:"),
            completed: words("Done:"),
            failed: words("Lost:"),
            objective_completed: words("Objective done:"),
            objective_failed: words("Objective lost:"),
        }
    }

    fn quest() -> QuestKey {
        QuestKey::new(Q)
    }

    fn started() -> QuestNotice {
        QuestNotice::Started { quest: quest() }
    }

    fn objective(index: u16, displayed: bool, completed: bool, failed: bool) -> QuestNotice {
        QuestNotice::ObjectiveChanged {
            quest: quest(),
            objective: index,
            state: ObjectiveFlags {
                displayed,
                completed,
                failed,
            },
            forced: false,
        }
    }

    fn as_text(lines: &[Arc<str>]) -> Vec<String> {
        lines.iter().map(ToString::to_string).collect()
    }

    fn visible_fake() -> Fake {
        Fake::default()
            .quest(Q, "Hearth", true)
            .objective(Q, 1, "Find the key")
    }

    #[test]
    fn a_visible_quest_that_starts_and_ends_gets_a_line_for_each() {
        let mut feedback = QuestFeedback::new(texts());
        let source = visible_fake();

        let lines = feedback.lines(
            vec![
                started(),
                QuestNotice::Completed { quest: quest() },
                QuestNotice::Failed { quest: quest() },
            ],
            &source,
        );

        assert_eq!(
            as_text(&lines),
            ["Started: Hearth", "Done: Hearth", "Lost: Hearth"]
        );
    }

    #[test]
    fn an_objective_line_follows_the_change_it_reports() {
        let mut feedback = QuestFeedback::new(texts());
        let source = visible_fake();

        let lines = feedback.lines(
            vec![
                started(),
                objective(1, true, false, false),
                objective(1, true, true, false),
            ],
            &source,
        );

        assert_eq!(
            as_text(&lines),
            [
                "Started: Hearth",
                "Find the key",
                "Objective done: Find the key"
            ]
        );
    }

    #[test]
    fn a_failed_objective_gets_its_own_words() {
        let mut feedback = QuestFeedback::new(texts());
        let source = visible_fake();
        feedback.lines(vec![started(), objective(1, true, false, false)], &source);

        let lines = feedback.lines(vec![objective(1, true, false, true)], &source);

        assert_eq!(as_text(&lines), ["Objective lost: Find the key"]);
    }

    #[test]
    fn showing_a_shown_objective_again_says_nothing_unless_it_is_forced() {
        let mut feedback = QuestFeedback::new(texts());
        let source = visible_fake();
        feedback.lines(vec![started(), objective(1, true, false, false)], &source);
        let forced = QuestNotice::ObjectiveChanged {
            quest: quest(),
            objective: 1,
            state: ObjectiveFlags {
                displayed: true,
                ..ObjectiveFlags::default()
            },
            forced: true,
        };

        assert_eq!(
            as_text(&feedback.lines(vec![objective(1, true, false, false)], &source)),
            Vec::<String>::new()
        );
        assert_eq!(
            as_text(&feedback.lines(vec![forced], &source)),
            ["Find the key"]
        );
    }

    #[test]
    fn hiding_an_objective_says_nothing() {
        let mut feedback = QuestFeedback::new(texts());
        let source = visible_fake();
        feedback.lines(vec![started(), objective(1, true, false, false)], &source);

        let lines = feedback.lines(vec![objective(1, false, false, false)], &source);

        assert_eq!(lines, []);
    }

    #[test]
    fn a_quest_the_player_cannot_see_gets_no_line_at_all() {
        let mut feedback = QuestFeedback::new(texts());
        let source = Fake::default()
            .quest(Q, "Hearth", false)
            .objective(Q, 1, "Find the key");

        let lines = feedback.lines(
            vec![
                started(),
                objective(1, true, false, false),
                QuestNotice::Completed { quest: quest() },
            ],
            &source,
        );

        assert_eq!(lines, []);
    }

    #[test]
    fn a_quest_that_becomes_visible_is_announced_before_its_first_objective_line() {
        let mut feedback = QuestFeedback::new(texts());
        let hidden = Fake::default().quest(Q, "Hearth", false);
        assert_eq!(feedback.lines(vec![started()], &hidden), []);
        let shown = visible_fake();

        let lines = feedback.lines(vec![objective(1, true, false, false)], &shown);

        assert_eq!(as_text(&lines), ["Started: Hearth", "Find the key"]);
    }

    #[test]
    fn a_quest_started_again_is_announced_again() {
        let mut feedback = QuestFeedback::new(texts());
        let source = visible_fake();
        feedback.lines(vec![started(), objective(1, true, false, false)], &source);

        let lines = feedback.lines(vec![started(), objective(1, true, false, false)], &source);

        assert_eq!(as_text(&lines), ["Started: Hearth", "Find the key"]);
    }

    #[test]
    fn words_the_game_settings_lack_leave_the_text_alone() {
        let mut feedback = QuestFeedback::new(QuestTexts::default());
        let source = visible_fake();

        let lines = feedback.lines(
            vec![
                started(),
                objective(1, true, true, false),
                QuestNotice::Completed { quest: quest() },
            ],
            &source,
        );

        assert_eq!(as_text(&lines), ["Hearth", "Find the key", "Hearth"]);
    }

    #[test]
    fn an_objective_without_text_gets_no_line() {
        let mut feedback = QuestFeedback::new(texts());
        let source = Fake::default().quest(Q, "Hearth", true);

        let lines = feedback.lines(vec![started(), objective(1, true, false, false)], &source);

        assert_eq!(as_text(&lines), ["Started: Hearth"]);
    }
}
