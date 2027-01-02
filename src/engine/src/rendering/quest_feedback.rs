//! The HUD lines for what happens to quests: an objective shown, completed or failed, and the
//! quest failed.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use super::game_text::non_blank;
use super::quest_sounds;
use crate::assets::db::DbClient;
use crate::audio::{AudioBackend, AudioSystem, HudSoundEvent};
use crate::diag::events::quest_sound_line;
use crate::diag::{Channel, emit_event};
use crate::sim::{ObjectiveFlags, QuestKey, QuestNotice, SimWorld};
use crate::utils::warn_once;

/// The kinds of HUD line a quest notice gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HudLine {
    /// Not measured at all, neither the words nor the line.
    QuestFailed,
    /// The line for a named quest is measured (see [`words_setting`]). Not measured: the rule that
    /// only named quests get this line, which is a guess for unnamed quests, and script-driven
    /// completions in normal play.
    ObjectiveCompleted,
    /// Not measured at all, neither the words nor the line.
    ObjectiveFailed,
}

/// To measure in vanilla: which word the HUD shows before a quest failed or objective failed line,
/// and whether the word and the text share one line, two lines or a banner. First reading: the
/// quest line takes the quest words and the objective lines take the `sHUD` words.
///
/// Measured for `ObjectiveCompleted`: job `20261215-0221-quests_hud_completed`, console command
/// `setobjectivecompleted FFDiamondCity08 10 1`, showed one line "Completed: Give Sheffield a
/// Nuka-Cola" with a check mark in front. The `sHUDCompleted` setting is "Completed" without a
/// check mark, and no font in the installed interface fonts folder has a check mark glyph
/// (U+2713, U+2714), so the engine shows the line without it. Script-driven completions in
/// normal play are not measured and may show more.
fn words_setting(line: HudLine) -> &'static str {
    match line {
        HudLine::QuestFailed => "sQuestFailed",
        HudLine::ObjectiveCompleted => "sHUDCompleted",
        HudLine::ObjectiveFailed => "sHUDFailed",
    }
}

/// The words in front of each kind of line; a setting the database lacks leaves its line
/// without them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct QuestTexts {
    failed: Option<Arc<str>>,
    objective_completed: Option<Arc<str>>,
    objective_failed: Option<Arc<str>>,
}

impl QuestTexts {
    pub(super) fn load(db: &DbClient) -> Self {
        let texts = Self {
            failed: read_setting(db, HudLine::QuestFailed),
            objective_completed: read_setting(db, HudLine::ObjectiveCompleted),
            objective_failed: read_setting(db, HudLine::ObjectiveFailed),
        };
        tracing::info!("quests: HUD texts from game settings: {texts:?}");
        texts
    }

    fn words(&self, line: HudLine) -> Option<&Arc<str>> {
        match line {
            HudLine::QuestFailed => &self.failed,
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

/// What the notices of a frame show and sound, each in the order of the notices.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Produced {
    pub(super) lines: Vec<Arc<str>>,
    pub(super) sounds: Vec<HudSoundEvent>,
}

/// Turns the notices of a frame into HUD lines, remembering what it already told the player.
#[derive(Debug, Default)]
pub(super) struct QuestFeedback {
    texts: QuestTexts,
    /// The flags of each objective at its last notice, to tell what changed.
    objectives: HashMap<(QuestKey, u16), ObjectiveFlags>,
    /// Lines made while the world is hidden; the HUD would expire them before the player sees them.
    held: VecDeque<Arc<str>>,
    /// Sounds made while the world is hidden; they play when the lines are shown, not outside
    /// the world where they would be refused.
    held_sounds: VecDeque<HudSoundEvent>,
}

fn release_held<T>(held: &mut VecDeque<T>, produced: Vec<T>, world_shown: bool) -> Vec<T> {
    held.extend(produced);
    if world_shown {
        held.drain(..).collect()
    } else {
        Vec::new()
    }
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
        release_held(&mut self.held, produced, world_shown)
    }

    /// Shows the lines and plays the sounds of the notices of a frame, both held while the world
    /// is hidden and released together. Without `audio` the sounds are dropped.
    pub(super) fn dispatch<B: AudioBackend>(
        &mut self,
        notices: &[QuestNotice],
        source: &dyn QuestTextSource,
        world_shown: bool,
        show_line: impl FnMut(Arc<str>),
        audio: Option<&mut AudioSystem<B>>,
    ) {
        let produced = self.produce(notices.to_vec(), source);
        self.release(produced.lines, world_shown)
            .into_iter()
            .for_each(show_line);
        let released = self.release_sounds(produced.sounds, world_shown);
        for event in &released {
            emit_event(Channel::QuestSound, &quest_sound_line(event));
        }
        if let Some(audio) = audio {
            for event in released {
                audio.play_hud_event(event);
            }
        }
    }

    /// The sounds to play this frame, held and released like the lines.
    fn release_sounds(
        &mut self,
        produced: Vec<HudSoundEvent>,
        world_shown: bool,
    ) -> Vec<HudSoundEvent> {
        release_held(&mut self.held_sounds, produced, world_shown)
    }

    #[cfg(test)]
    fn lines(&mut self, notices: Vec<QuestNotice>, source: &dyn QuestTextSource) -> Vec<Arc<str>> {
        self.produce(notices, source).lines
    }

    /// The lines and the sounds for the notices, in order. A quest with a name that the player
    /// cannot see gets no line. A start gives no line. A notice makes the sound of its kind, if
    /// the kind has one (see `quest_sounds`), whether or not the HUD draws a line for it, but
    /// only for a quest with a name the player can see: decided by the user, hidden-named and
    /// unnamed quests are silent until the capture of vanilla is scored.
    pub(super) fn produce(
        &mut self,
        notices: Vec<QuestNotice>,
        source: &dyn QuestTextSource,
    ) -> Produced {
        let mut lines = Vec::new();
        let mut sounds = Vec::new();
        for notice in notices {
            let announced =
                quest_sounds::sound_of(&notice).map(|(quest, event)| (quest.clone(), event));
            match notice {
                QuestNotice::Started { quest } => {
                    self.objectives.retain(|(owner, _), _| owner != &quest);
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
                    lines.extend(self.objective_line(
                        &quest,
                        objective,
                        (before, state),
                        forced,
                        source,
                    ));
                }
                // Measured: no quest-completed line, in job `20261215-0221-quests_hud_completed`
                // (`completequest` on `FFDiamondCity08`) and job `20261215-0227-quests_hud_stage_flag`
                // (`setstage FFDiamondCity02 100`, a stage that sets the complete flag); each showed
                // only a "+0077 XP" popup within 20 s. Script-driven completions in normal play are not
                // measured and may show a completion line. A log entry's notice is not measured either.
                QuestNotice::Completed { .. } | QuestNotice::LogUpdated { .. } => {}
                QuestNotice::Failed { quest } => {
                    Self::ended(
                        &quest,
                        self.texts.words(HudLine::QuestFailed),
                        source,
                        &mut lines,
                    );
                }
            }
            let sound = announced
                .filter(|(quest, _)| Self::named_and_visible(quest, source))
                .map(|(_, event)| event);
            sounds.extend(sound);
        }
        Produced { lines, sounds }
    }

    fn named_and_visible(quest: &QuestKey, source: &dyn QuestTextSource) -> bool {
        source.name(quest).is_some() && source.visible(quest)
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

    /// The line of an objective change. A quest with a name needs to be visible; a quest without
    /// a name gets a line only for a shown objective, see [`objective_shown_line`].
    fn objective_line(
        &self,
        quest: &QuestKey,
        objective: u16,
        flags: (ObjectiveFlags, ObjectiveFlags),
        forced: bool,
        source: &dyn QuestTextSource,
    ) -> Option<Arc<str>> {
        let change = change_kind(flags, forced)?;
        let named = source.name(quest).is_some();
        if named && !source.visible(quest) {
            return None;
        }
        let text = source.objective_text(quest, objective)?;
        match change {
            ObjectiveChange::Shown => Some(objective_shown_line(&text)),
            ObjectiveChange::Ended(kind) if named => Some(line(self.texts.words(kind), &text)),
            ObjectiveChange::Ended(_) => None,
        }
    }
}

/// What an objective change shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ObjectiveChange {
    Shown,
    Ended(HudLine),
}

/// Which line an objective change gives, if any.
fn change_kind(
    (before, after): (ObjectiveFlags, ObjectiveFlags),
    forced: bool,
) -> Option<ObjectiveChange> {
    if after.completed && !before.completed {
        Some(ObjectiveChange::Ended(HudLine::ObjectiveCompleted))
    } else if after.failed && !before.failed {
        Some(ObjectiveChange::Ended(HudLine::ObjectiveFailed))
    } else if after.displayed && !after.completed && !after.failed && (!before.displayed || forced)
    {
        Some(ObjectiveChange::Shown)
    } else {
        None
    }
}

/// The line for a shown objective, named quest or not: the objective text alone, and no line for
/// the quest starting. Measured: job `20261215-0324-quests_hud_named_reset`, console command
/// `startquest MS01MiscObjSold` (0704F4, named, stopped before) showed no line within 12 s after
/// the console closed; console command `setobjectivedisplayed MS01MiscObjSold 10 1` then showed
/// the bare text "Take Billy Home", no prefix and no icon, for about 0.9 s. Job
/// `20261215-0224-quests_hud_noname`, console command `setobjectivedisplayed MS02MiscObjective
/// 100 1` on the unnamed quest `MS02MiscObjective`, showed the bare text "Investigate sea monster
/// rumor". Script-driven starts in normal play are not measured and may show a start banner.
fn objective_shown_line(objective_text: &str) -> Arc<str> {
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
    use std::collections::HashSet;

    use super::*;
    use crate::audio::hud_rig::{peak_over, rig};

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

    /// Job `20261215-0324-quests_hud_named_reset`: `startquest MS01MiscObjSold` showed no line,
    /// then `setobjectivedisplayed MS01MiscObjSold 10 1` showed "Take Billy Home".
    #[test]
    fn a_named_quest_gets_no_line_for_its_start_and_the_bare_text_for_a_shown_objective() {
        let mut feedback = QuestFeedback::new(texts());
        let source = visible_fake();

        assert_eq!(feedback.lines(vec![started()], &source), []);
        let lines = feedback.lines(vec![objective(1, true, false, false)], &source);

        assert_eq!(as_text(&lines), ["Find the key"]);
    }

    #[test]
    fn a_visible_quest_that_fails_gets_a_line_but_starting_and_completing_get_none() {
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

        assert_eq!(as_text(&lines), ["Lost: Hearth"]);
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
            ["Find the key", "Objective done: Find the key"]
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
    fn a_quest_that_becomes_visible_after_it_started_gets_lines_for_its_objectives() {
        let mut feedback = QuestFeedback::new(texts());
        let hidden = Fake::default().quest(Q, "Hearth", false);
        assert_eq!(feedback.lines(vec![started()], &hidden), []);
        let shown = visible_fake();

        let lines = feedback.lines(vec![objective(1, true, false, false)], &shown);

        assert_eq!(as_text(&lines), ["Find the key"]);
    }

    #[test]
    fn a_quest_started_again_shows_its_objective_again() {
        let mut feedback = QuestFeedback::new(texts());
        let source = visible_fake();
        feedback.lines(vec![started(), objective(1, true, false, false)], &source);

        let lines = feedback.lines(vec![started(), objective(1, true, false, false)], &source);

        assert_eq!(as_text(&lines), ["Find the key"]);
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

        assert_eq!(as_text(&lines), ["Find the key"]);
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

        assert_eq!(lines, []);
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
    fn sounds_made_while_the_world_is_hidden_come_out_once_in_order_when_it_is_shown() {
        let mut feedback = QuestFeedback::new(texts());

        assert_eq!(
            feedback.release_sounds(vec![HudSoundEvent::QuestStarted], false),
            []
        );
        assert_eq!(
            feedback.release_sounds(vec![HudSoundEvent::QuestUpdated], false),
            []
        );
        assert_eq!(
            feedback.release_sounds(Vec::new(), true),
            [HudSoundEvent::QuestStarted, HudSoundEvent::QuestUpdated]
        );
        assert_eq!(feedback.release_sounds(Vec::new(), true), []);
    }

    fn sounds_of(source: &Fake, notices: Vec<QuestNotice>) -> Vec<&'static str> {
        QuestFeedback::new(texts())
            .produce(notices, source)
            .sounds
            .into_iter()
            .map(HudSoundEvent::descriptor)
            .collect()
    }

    fn log_updated() -> QuestNotice {
        QuestNotice::LogUpdated {
            quest: quest(),
            stage: 10,
            entry: 1,
        }
    }

    /// Decided by the user (card `d-hud-sound-no-line`): hidden-named and unnamed quests are
    /// silent until the capture is scored; the sounds of the measured kinds play for the rest.
    #[test]
    fn the_notices_of_a_visible_named_quest_play_the_measured_sound_of_their_kind() {
        let sounds = sounds_of(&visible_fake(), vec![started(), log_updated()]);

        assert_eq!(sounds, ["UIQuestNew", "UIQuestUpdate"]);
    }

    #[test]
    fn a_quest_with_a_name_the_player_cannot_see_is_silent() {
        let hidden = Fake::default().quest(Q, "Hearth", false);

        assert_eq!(
            sounds_of(&hidden, vec![started(), log_updated()]),
            [] as [&str; 0]
        );
    }

    fn shown_objective_notices() -> [QuestNotice; 2] {
        [started(), objective(1, true, false, false)]
    }

    #[test]
    fn a_frame_with_the_world_shown_shows_the_lines_and_plays_the_sounds_of_its_notices() {
        let mut feedback = QuestFeedback::new(texts());
        let mut rig = rig(&["UIQuestNew"]);
        let mut shown = Vec::new();

        feedback.dispatch(
            &shown_objective_notices(),
            &visible_fake(),
            true,
            |line| shown.push(line),
            Some(&mut rig.audio),
        );

        assert_eq!(as_text(&shown), ["Find the key"]);
        assert!(peak_over(&mut rig) > 0.0);
    }

    #[test]
    fn a_frame_with_the_world_hidden_holds_the_lines_and_the_sounds_until_it_is_shown() {
        let mut feedback = QuestFeedback::new(texts());
        let mut rig = rig(&["UIQuestNew"]);
        let mut shown = Vec::new();
        let source = visible_fake();

        feedback.dispatch(
            &shown_objective_notices(),
            &source,
            false,
            |line| shown.push(line),
            Some(&mut rig.audio),
        );
        assert_eq!(as_text(&shown), Vec::<String>::new());
        assert_eq!(peak_over(&mut rig), 0.0);

        feedback.dispatch(
            &[],
            &source,
            true,
            |line| shown.push(line),
            Some(&mut rig.audio),
        );

        assert_eq!(as_text(&shown), ["Find the key"]);
        assert!(peak_over(&mut rig) > 0.0);
    }

    #[test]
    fn a_frame_without_audio_still_shows_its_lines() {
        let mut feedback = QuestFeedback::new(texts());
        let mut shown = Vec::new();

        feedback.dispatch::<kira::backend::mock::MockBackend>(
            &shown_objective_notices(),
            &visible_fake(),
            true,
            |line| shown.push(line),
            None,
        );

        assert_eq!(as_text(&shown), ["Find the key"]);
    }

    #[test]
    fn an_unnamed_quest_is_silent() {
        assert_eq!(
            sounds_of(&Fake::default(), vec![started(), log_updated()]),
            [] as [&str; 0]
        );
    }

    #[test]
    fn a_kind_without_a_measured_sound_is_silent() {
        let notices = vec![
            QuestNotice::Completed { quest: quest() },
            QuestNotice::Failed { quest: quest() },
            objective(1, true, false, false),
        ];

        assert_eq!(sounds_of(&visible_fake(), notices), [] as [&str; 0]);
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

    mod sound_log {
        use kira::backend::mock::MockBackend;

        use super::*;
        use crate::diag::test_support::{infos, only, with_config};
        use crate::diag::{Channel, DiagnosticsConfig};

        fn dispatch_without_audio(
            feedback: &mut QuestFeedback,
            notices: &[QuestNotice],
            world_shown: bool,
        ) {
            feedback.dispatch::<MockBackend>(notices, &visible_fake(), world_shown, |_| {}, None);
        }

        #[test]
        fn released_sounds_are_logged_in_order_without_audio() {
            let _guard = with_config(only(Channel::QuestSound));
            let mut feedback = QuestFeedback::new(texts());

            let logged = infos(|| {
                dispatch_without_audio(&mut feedback, &[started(), log_updated()], true);
            });

            assert_eq!(
                logged,
                [
                    "quest-sound: event=QuestStarted",
                    "quest-sound: event=QuestUpdated"
                ]
            );
        }

        #[test]
        fn held_sounds_log_when_released_not_when_produced() {
            let _guard = with_config(only(Channel::QuestSound));
            let mut feedback = QuestFeedback::new(texts());

            let hidden = infos(|| {
                dispatch_without_audio(&mut feedback, &[started(), log_updated()], false);
            });
            let shown = infos(|| dispatch_without_audio(&mut feedback, &[], true));

            assert_eq!(hidden, Vec::<String>::new());
            assert_eq!(
                shown,
                [
                    "quest-sound: event=QuestStarted",
                    "quest-sound: event=QuestUpdated"
                ]
            );
        }

        #[test]
        fn with_the_channel_off_no_sound_line() {
            let _guard = with_config(DiagnosticsConfig::default());
            let mut feedback = QuestFeedback::new(texts());

            let logged = infos(|| {
                dispatch_without_audio(&mut feedback, &[started(), log_updated()], true);
            });

            assert_eq!(logged, Vec::<String>::new());
        }
    }
}

#[cfg(test)]
mod attack_hud_lines;
