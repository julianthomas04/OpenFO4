//! The HUD lines for what happens to quests: started, an objective shown, completed or failed,
//! and the quest completed or failed.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use super::game_text::non_blank;
use crate::assets::db::DbClient;
use crate::sim::{ObjectiveFlags, QuestKey, QuestNotice, SimWorld};
use crate::utils::warn_once;

/// The kinds of HUD line a quest notice gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HudLine {
    QuestStarted,
    QuestFailed,
    ObjectiveShown,
    ObjectiveCompleted,
    ObjectiveFailed,
}

/// To measure in vanilla: which word the HUD shows before a quest or objective line, and whether
/// the word and the text share one line, two lines or a banner. First reading: the quest lines
/// take the quest words and the objective lines take the `sHUD` words.
///
/// Measured for `ObjectiveCompleted`: job `20261215-0221-quests_hud_completed`, console command
/// `setobjectivecompleted FFDiamondCity08 10 1`, showed one line "Completed: Give Sheffield a
/// Nuka-Cola" with a check mark in front. The `sHUDCompleted` setting is "Completed" without a
/// check mark, and no font in the installed interface fonts folder has a check mark glyph
/// (U+2713, U+2714), so the engine shows the line without it. Script-driven completions in
/// normal play are not measured and may show more.
fn words_setting(line: HudLine) -> &'static str {
    match line {
        HudLine::QuestStarted => "sQuestAddedText",
        HudLine::QuestFailed => "sQuestFailed",
        HudLine::ObjectiveShown => "sHUDStarted",
        HudLine::ObjectiveCompleted => "sHUDCompleted",
        HudLine::ObjectiveFailed => "sHUDFailed",
    }
}

/// The words in front of each kind of line; a setting the database lacks leaves its line
/// without them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct QuestTexts {
    started: Option<Arc<str>>,
    failed: Option<Arc<str>>,
    objective_shown: Option<Arc<str>>,
    objective_completed: Option<Arc<str>>,
    objective_failed: Option<Arc<str>>,
}

impl QuestTexts {
    pub(super) fn load(db: &DbClient) -> Self {
        let texts = Self {
            started: read_setting(db, HudLine::QuestStarted),
            failed: read_setting(db, HudLine::QuestFailed),
            objective_shown: read_setting(db, HudLine::ObjectiveShown),
            objective_completed: read_setting(db, HudLine::ObjectiveCompleted),
            objective_failed: read_setting(db, HudLine::ObjectiveFailed),
        };
        tracing::info!("quests: HUD texts from game settings: {texts:?}");
        texts
    }

    fn words(&self, line: HudLine) -> Option<&Arc<str>> {
        match line {
            HudLine::QuestStarted => &self.started,
            HudLine::QuestFailed => &self.failed,
            HudLine::ObjectiveShown => &self.objective_shown,
            HudLine::ObjectiveCompleted => &self.objective_completed,
            HudLine::ObjectiveFailed => &self.objective_failed,
        }
        .as_ref()
    }
}

fn read_setting(db: &DbClient, line: HudLine) -> Option<Arc<str>> {
    let name = words_setting(line);
    match db.get_game_setting_string(name) {
        Ok(Some(text)) => {
            let words = non_blank(Some(&text)).map(Arc::from);
            if words.is_none() {
                warn_once(&format!("quest HUD setting {name}"), || {
                    format!("quests: game setting {name} is blank, {line:?} lines go without words")
                });
            }
            words
        }
        Ok(None) => {
            warn_once(&format!("quest HUD setting {name}"), || {
                format!(
                    "quests: game setting {name} does not exist, {line:?} lines go without words"
                )
            });
            None
        }
        Err(error) => {
            warn_once(&format!("quest HUD setting {name}"), || {
                format!(
                    "quests: game setting {name} not read, {line:?} lines go without words: {error:#}"
                )
            });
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
    /// Lines made while the world is hidden; the HUD would expire them before the player sees them.
    held: VecDeque<Arc<str>>,
}

impl QuestFeedback {
    pub(super) fn new(texts: QuestTexts) -> Self {
        Self {
            texts,
            ..Self::default()
        }
    }

    /// The lines to show this frame: the held ones first, then the new ones, in order. Nothing is
    /// released while the world is not shown.
    pub(super) fn release(&mut self, produced: Vec<Arc<str>>, world_shown: bool) -> Vec<Arc<str>> {
        self.held.extend(produced);
        if world_shown {
            self.held.drain(..).collect()
        } else {
            Vec::new()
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
                    if source.name(&quest).is_none() {
                        lines.extend(Self::unnamed_objective_line(
                            &quest,
                            objective,
                            (before, state),
                            forced,
                            source,
                        ));
                        continue;
                    }
                    self.announce(&quest, source, &mut lines);
                    if self.announced.contains(&quest) {
                        lines.extend(self.objective_line(
                            &quest,
                            objective,
                            (before, state),
                            forced,
                            source,
                        ));
                    }
                }
                QuestNotice::Completed { quest } => {
                    if source.visible(&quest)
                        && let Some(name) = source.name(&quest)
                    {
                        lines.extend(quest_completed_line(&name));
                    }
                }
                QuestNotice::Failed { quest } => {
                    Self::ended(
                        &quest,
                        self.texts.words(HudLine::QuestFailed),
                        source,
                        &mut lines,
                    );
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
            lines.push(line(self.texts.words(HudLine::QuestStarted), &name));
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
        flags: (ObjectiveFlags, ObjectiveFlags),
        forced: bool,
        source: &dyn QuestTextSource,
    ) -> Option<Arc<str>> {
        let kind = change_kind(flags, forced)?;
        let text = source.objective_text(quest, objective)?;
        Some(line(self.texts.words(kind), &text))
    }

    /// The line of an objective change on a quest without a name: only a shown objective gets
    /// one, see [`unnamed_quest_objective_shown_line`].
    fn unnamed_objective_line(
        quest: &QuestKey,
        objective: u16,
        flags: (ObjectiveFlags, ObjectiveFlags),
        forced: bool,
        source: &dyn QuestTextSource,
    ) -> Option<Arc<str>> {
        if change_kind(flags, forced)? != HudLine::ObjectiveShown {
            return None;
        }
        let text = source.objective_text(quest, objective)?;
        Some(unnamed_quest_objective_shown_line(&text))
    }
}

/// Which line an objective change gives, if any.
fn change_kind((before, after): (ObjectiveFlags, ObjectiveFlags), forced: bool) -> Option<HudLine> {
    if after.completed && !before.completed {
        Some(HudLine::ObjectiveCompleted)
    } else if after.failed && !before.failed {
        Some(HudLine::ObjectiveFailed)
    } else if after.displayed && !after.completed && !after.failed && (!before.displayed || forced)
    {
        Some(HudLine::ObjectiveShown)
    } else {
        None
    }
}

/// The line for a quest that is completed; none. Measured: job
/// `20261215-0221-quests_hud_completed`, console command `completequest` on `FFDiamondCity08`,
/// and job `20261215-0227-quests_hud_stage_flag`, console command `setstage FFDiamondCity02 100`
/// (a stage that sets the complete flag), each showed only a "+0077 XP" popup and no
/// quest-completed line within 20 s. Script-driven completions in normal play are not measured
/// and may show more, for example a completion line.
fn quest_completed_line(_quest_name: &str) -> Option<Arc<str>> {
    None
}

/// The line for a shown objective of a quest without a name: the objective text alone. Measured:
/// job `20261215-0224-quests_hud_noname`, console command `setobjectivedisplayed
/// MS02MiscObjective 100 1` on the unnamed quest `MS02MiscObjective`, showed the bare text
/// "Investigate sea monster rumor" with no prefix. Script-driven starts in normal play are not
/// measured and may show more, for example a start banner. The shown objective of a named
/// quest is not covered by this measurement.
fn unnamed_quest_objective_shown_line(objective_text: &str) -> Arc<str> {
    objective_text.into()
}

/// The words, a colon, the text; the text alone where the game setting has no words. The game
/// settings hold the words without punctuation.
fn line(words: Option<&Arc<str>>, text: &str) -> Arc<str> {
    match words {
        Some(words) => format!("{}: {text}", words.trim_end().trim_end_matches(':')).into(),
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
            failed: words("Lost:"),
            objective_shown: words("Shown"),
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
    fn a_visible_quest_that_starts_and_fails_gets_a_line_but_completing_gets_none() {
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

        assert_eq!(as_text(&lines), ["Started: Hearth", "Lost: Hearth"]);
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
                "Shown: Find the key",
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
            ["Shown: Find the key"]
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

        assert_eq!(as_text(&lines), ["Started: Hearth", "Shown: Find the key"]);
    }

    #[test]
    fn a_quest_started_again_is_announced_again() {
        let mut feedback = QuestFeedback::new(texts());
        let source = visible_fake();
        feedback.lines(vec![started(), objective(1, true, false, false)], &source);

        let lines = feedback.lines(vec![started(), objective(1, true, false, false)], &source);

        assert_eq!(as_text(&lines), ["Started: Hearth", "Shown: Find the key"]);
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

        assert_eq!(as_text(&lines), ["Hearth", "Find the key"]);
    }

    /// Job `20261215-0224-quests_hud_noname`: `setobjectivedisplayed MS02MiscObjective 100 1`.
    #[test]
    fn a_shown_objective_of_a_quest_without_a_name_gets_its_bare_text() {
        let mut feedback = QuestFeedback::new(texts());
        let source = Fake::default().objective(Q, 1, "Find the key");

        let lines = feedback.lines(vec![objective(1, true, false, false)], &source);

        assert_eq!(as_text(&lines), ["Find the key"]);
    }

    #[test]
    fn a_quest_without_a_name_gets_no_line_for_anything_else() {
        let mut feedback = QuestFeedback::new(texts());
        let source = Fake::default().objective(Q, 1, "Find the key");

        let lines = feedback.lines(
            vec![
                started(),
                objective(1, true, false, false),
                objective(1, true, true, false),
                QuestNotice::Completed { quest: quest() },
            ],
            &source,
        );

        assert_eq!(as_text(&lines), ["Find the key"]);
    }

    #[test]
    fn a_shown_objective_of_a_quest_without_a_name_is_not_told_again() {
        let mut feedback = QuestFeedback::new(texts());
        let source = Fake::default().objective(Q, 1, "Find the key");
        feedback.lines(vec![objective(1, true, false, false)], &source);

        let lines = feedback.lines(vec![objective(1, true, false, false)], &source);

        assert_eq!(lines, []);
    }

    #[test]
    fn an_objective_without_text_gets_no_line() {
        let mut feedback = QuestFeedback::new(texts());
        let source = Fake::default().quest(Q, "Hearth", true);

        let lines = feedback.lines(vec![started(), objective(1, true, false, false)], &source);

        assert_eq!(as_text(&lines), ["Started: Hearth"]);
    }

    fn arc(text: &str) -> Arc<str> {
        Arc::from(text)
    }

    #[test]
    fn lines_made_while_the_world_is_hidden_come_out_once_in_order_when_it_is_shown() {
        let mut feedback = QuestFeedback::new(texts());

        assert_eq!(
            feedback.release(vec![arc("first"), arc("second")], false),
            Vec::<Arc<str>>::new()
        );
        assert_eq!(
            feedback.release(vec![arc("third")], false),
            Vec::<Arc<str>>::new()
        );
        assert_eq!(
            as_text(&feedback.release(Vec::new(), true)),
            ["first", "second", "third"]
        );
        assert_eq!(feedback.release(Vec::new(), true), Vec::<Arc<str>>::new());
    }

    #[test]
    fn lines_made_while_the_world_is_shown_go_straight_through() {
        let mut feedback = QuestFeedback::new(texts());

        assert_eq!(
            as_text(&feedback.release(vec![arc("first")], true)),
            ["first"]
        );
        assert_eq!(
            as_text(&feedback.release(vec![arc("second")], true)),
            ["second"]
        );
    }
}
