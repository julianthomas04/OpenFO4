//! What a locked placed container shows instead of the quick-loot list: the rollover prompt with
//! the container's name, the unlock verb (`sUnlock`) and the lock's level on a second line. The
//! level names are game settings; which setting a record's level byte names is a reading of the
//! data (see [`LockLevel::of`]). Unlocking itself is not implemented: E does nothing on a locked
//! container.

use std::sync::Arc;

use anyhow::Context;

use super::game_text::required_nonblank_text;
use super::rollover_prompt::{RolloverPrompt, Verb};
use super::world_streamer::LockData;
use crate::assets::db::DbClient;
use crate::startup::StartupError;
use crate::utils::warn_once;

pub(super) const UNLOCK_SETTING: &str = "sUnlock";

/// The level of a lock the engine knows a name for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LockLevel {
    Easy,
    Average,
    Hard,
    VeryHard,
    Barred,
    Chained,
    Terminal,
    Inaccessible,
    RequiresKey,
}

impl LockLevel {
    const ALL: [LockLevel; 9] = [
        LockLevel::Easy,
        LockLevel::Average,
        LockLevel::Hard,
        LockLevel::VeryHard,
        LockLevel::Barred,
        LockLevel::Chained,
        LockLevel::Terminal,
        LockLevel::Inaccessible,
        LockLevel::RequiresKey,
    ];

    /// The level a record's lock level byte stands for, `None` for a byte the reading does not
    /// name.
    ///
    /// A reading of the data with one confirmed case: the picking levels 25, 50, 75 and 100 are
    /// the settings `sLockLevelNameEasy`, `...Average`, `...Hard` and `...VeryHard` in that order;
    /// the special levels 251 to 255 are Barred, Chained, Requires Terminal, Inaccessible and
    /// Requires Key (`sLockLevelNameImpossible`), the order the record library names them in.
    /// Confirmed in the original: a container of level 50 shows the text of
    /// `sLockLevelNameAverage`. Predicted: one of level 75 shows the text of `sLockLevelNameHard`.
    pub(super) fn of(level: i64) -> Option<Self> {
        match level {
            25 => Some(Self::Easy),
            50 => Some(Self::Average),
            75 => Some(Self::Hard),
            100 => Some(Self::VeryHard),
            251 => Some(Self::Barred),
            252 => Some(Self::Chained),
            253 => Some(Self::Terminal),
            254 => Some(Self::Inaccessible),
            255 => Some(Self::RequiresKey),
            _ => None,
        }
    }

    fn setting(self) -> &'static str {
        match self {
            Self::Easy => "sLockLevelNameEasy",
            Self::Average => "sLockLevelNameAverage",
            Self::Hard => "sLockLevelNameHard",
            Self::VeryHard => "sLockLevelNameVeryHard",
            Self::Barred => "sLockLevelNameBarred",
            Self::Chained => "sLockLevelNameChained",
            Self::Terminal => "sLockLevelNameTerminal",
            Self::Inaccessible => "sLockLevelNameinaccessible",
            Self::RequiresKey => "sLockLevelNameImpossible",
        }
    }

    fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|level| *level == self)
            .expect("every level is in ALL")
    }
}

/// The lock a placed container shows: its level when the reading names it. A lock whose level the
/// reading does not name, such as the level 0 that 285 container references of the installed
/// data carry with their lock data, is logged once per reference and treated as no lock, so the
/// container opens the list. Assumption: what the original does with such a lock is not known.
pub(super) fn shown_lock(ref_key: &str, lock: Option<&LockData>) -> Option<LockLevel> {
    let lock = lock?;
    let level = LockLevel::of(lock.level);
    if level.is_none() {
        warn_once(&format!("container-lock-level:{ref_key}"), || {
            format!(
                "container {ref_key} has the lock level {} (key {:?}, flags {:?}), which the engine does not read as a lock; it opens as unlocked",
                lock.level, lock.key, lock.flags
            )
        });
    }
    level
}

/// The texts of the locked prompt, from the game settings.
pub(super) struct LockPrompts {
    unlock: Arc<str>,
    /// The level names in the order of [`LockLevel::ALL`].
    names: Vec<Arc<str>>,
}

impl LockPrompts {
    /// A missing or blank setting stops startup.
    pub(super) fn load(db: &DbClient) -> Result<Self, StartupError> {
        Self::read(db).map_err(StartupError::LockPromptSettings)
    }

    fn read(db: &DbClient) -> anyhow::Result<Self> {
        let unlock = required_nonblank_text(db, UNLOCK_SETTING)?;
        let names = LockLevel::ALL
            .into_iter()
            .map(|level| {
                required_nonblank_text(db, level.setting())
                    .with_context(|| format!("the name of the lock level {level:?}"))
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        Ok(Self { unlock, names })
    }

    /// The prompt of a container named `name` locked at `level`: the unlock verb with the level's
    /// name in brackets below it. Assumption, measured once in the original: the brackets and the
    /// line break, which the game's code adds; the document's hint label is multiline.
    pub(super) fn prompt(&self, name: &str, level: LockLevel) -> RolloverPrompt {
        let level_line = format!("[{}]", self.names[level.index()]);
        RolloverPrompt {
            name: Arc::from(name),
            verb: Some(Verb::normal(Arc::clone(&self.unlock)).with_detail(Arc::from(level_line))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::test_support::database_with;
    use crate::rendering::rollover_prompt::VerbTone;

    /// Every setting the prompts read, each named after its setting.
    fn all_settings() -> String {
        let rows: Vec<String> = std::iter::once(UNLOCK_SETTING)
            .chain(LockLevel::ALL.map(LockLevel::setting))
            .enumerate()
            .map(|(index, setting)| {
                format!("('{index}:T.esm', '{setting}', 'string', 'Text of {setting}')")
            })
            .collect();
        format!(
            "INSERT INTO game_settings (form_key, editor_id, value_type, value_string) VALUES {};",
            rows.join(", ")
        )
    }

    fn prompts() -> LockPrompts {
        LockPrompts::load(&database_with(&all_settings())).unwrap()
    }

    fn lock(level: i64) -> LockData {
        LockData {
            level,
            key: None,
            flags: Some(0),
        }
    }

    #[test]
    fn the_picking_and_special_levels_read_as_their_classes() {
        let read: Vec<Option<LockLevel>> = [25, 50, 75, 100, 251, 252, 253, 254, 255]
            .into_iter()
            .map(LockLevel::of)
            .collect();
        let expected: Vec<Option<LockLevel>> = LockLevel::ALL.into_iter().map(Some).collect();
        assert_eq!(read, expected);
    }

    #[test]
    fn other_levels_are_no_level_the_engine_reads() {
        for level in [0, 1, 24, 26, 99, 101, 250, 256, -1] {
            assert_eq!(LockLevel::of(level), None, "{level}");
        }
    }

    #[test]
    fn the_prompt_names_the_container_unlocks_and_shows_each_level_in_brackets() {
        let prompts = prompts();
        for level in LockLevel::ALL {
            let prompt = prompts.prompt("Test Safe", level);
            assert_eq!(prompt.name.as_ref(), "Test Safe");
            let verb = prompt.verb.unwrap();
            assert_eq!(verb.text.as_ref(), "Text of sUnlock");
            assert_eq!(
                verb.detail.as_deref(),
                Some(format!("[Text of {}]", level.setting()).as_str()),
                "{level:?}"
            );
            assert_eq!(verb.tone, VerbTone::Normal);
        }
    }

    #[test]
    fn a_container_shows_a_lock_only_for_a_level_the_reading_names() {
        assert_eq!(shown_lock("0C0F01:Test.esm", None), None);
        assert_eq!(
            shown_lock("0C0F01:Test.esm", Some(&lock(50))),
            Some(LockLevel::Average)
        );
        assert_eq!(shown_lock("0C0F02:Test.esm", Some(&lock(0))), None);
        assert_eq!(shown_lock("0C0F03:Test.esm", Some(&lock(1))), None);
    }

    #[test]
    fn a_missing_or_blank_setting_stops_startup_naming_it() {
        let without_hard = all_settings().replace("'sLockLevelNameHard'", "'sSomethingElse'");
        let blank_unlock = all_settings().replace("'Text of sUnlock'", "' '");
        for (statements, named) in [
            (without_hard, "sLockLevelNameHard"),
            (blank_unlock, UNLOCK_SETTING),
        ] {
            let error = match LockPrompts::load(&database_with(&statements)) {
                Err(error @ StartupError::LockPromptSettings(_)) => format!("{error:#}"),
                Err(other) => panic!("expected the lock prompt startup error, got {other:?}"),
                Ok(_) => panic!("expected the lock prompt startup error for {named}"),
            };
            assert!(error.contains(named), "{error}");
        }
    }

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the reconverted database"]
    fn the_installed_database_has_the_unlock_verb_and_every_level_name() {
        let db = crate::assets::db::test_support::installed_database();
        let prompts = LockPrompts::load(&db).unwrap();
        for level in LockLevel::ALL {
            let prompt = prompts.prompt("", level);
            println!("{level:?}: {:?}", prompt.verb);
        }
    }
}
