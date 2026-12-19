//! The live values of the game's global variables. Most are stored values that start from the
//! data; the clock globals are answered from and written to the world clock.

use std::collections::{HashMap, HashSet};

use crate::assets::db::globals::GlobalTable;
use crate::conditions::GameTime;
use crate::sim::quests::GlobalError;
use crate::sim::quests::rules;
use crate::sim::world_clock::{GAME_YEAR_BASE, WorldClock};

/// A global the world clock owns, found by its editor id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockGlobal {
    GameHour,
    GameDaysPassed,
    GameDay,
    GameMonth,
    GameYear,
    TimeScale,
}

impl ClockGlobal {
    const BY_EDITOR_ID: [(&'static str, Self); 6] = [
        ("GameHour", Self::GameHour),
        ("GameDaysPassed", Self::GameDaysPassed),
        ("GameDay", Self::GameDay),
        ("GameMonth", Self::GameMonth),
        ("GameYear", Self::GameYear),
        ("TimeScale", Self::TimeScale),
    ];

    fn from_editor_id(editor_id: &str) -> Option<Self> {
        Self::BY_EDITOR_ID
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(editor_id))
            .map(|&(_, global)| global)
    }

    fn read(self, clock: &WorldClock) -> f32 {
        let date = clock.date();
        match self {
            Self::GameHour => clock.hour(),
            Self::GameDaysPassed => GameTime::new(clock.hour(), clock.days_passed()).days_passed,
            Self::GameDay => f32::from(date.day),
            Self::GameMonth => rules::game_month_value(date.month),
            Self::GameYear => f32::from(date.year.saturating_sub(GAME_YEAR_BASE)),
            Self::TimeScale => clock.time_scale(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GlobalStore {
    /// By form key; a clock global keeps its data value here, unread.
    values: HashMap<String, f32>,
    clock: HashMap<String, ClockGlobal>,
    constants: HashSet<String>,
    /// Lowercase form key or editor id to form key, for conditions.
    lookup: HashMap<String, String>,
}

impl GlobalStore {
    pub fn new(table: GlobalTable) -> Self {
        let mut clock = HashMap::new();
        let mut lookup: HashMap<String, String> = table
            .values
            .keys()
            .map(|key| (key.to_ascii_lowercase(), key.clone()))
            .collect();
        for (editor_id, form_key) in table.form_keys {
            if let Some(global) = ClockGlobal::from_editor_id(&editor_id) {
                clock.insert(form_key.clone(), global);
            }
            lookup.insert(editor_id.to_ascii_lowercase(), form_key);
        }
        Self {
            values: table.values,
            clock,
            constants: table.constants,
            lookup,
        }
    }

    /// The form key a condition names by form key or editor id, either case-insensitive.
    pub(crate) fn lookup_key(&self, key: &str) -> Option<&str> {
        self.lookup
            .get(&key.to_ascii_lowercase())
            .map(String::as_str)
    }

    /// The live value of the global with this form key.
    pub(crate) fn value(&self, form_key: &str, clock: &WorldClock) -> Result<f32, GlobalError> {
        let stored = self
            .values
            .get(form_key)
            .ok_or_else(|| GlobalError::UnknownGlobal(form_key.to_owned()))?;
        Ok(self
            .clock
            .get(form_key)
            .map_or(*stored, |global| global.read(clock)))
    }

    /// Writes the global, through the clock for a clock global. On `Err` nothing changed.
    pub(crate) fn set(
        &mut self,
        form_key: &str,
        value: f32,
        clock: &mut WorldClock,
    ) -> Result<(), GlobalError> {
        let Some(stored) = self.values.get_mut(form_key) else {
            return Err(GlobalError::UnknownGlobal(form_key.to_owned()));
        };
        if self.constants.contains(form_key) {
            return Err(GlobalError::Constant(form_key.to_owned()));
        }
        let Some(&global) = self.clock.get(form_key) else {
            *stored = rules::stored_global_value(value);
            return Ok(());
        };
        let refused = |error| GlobalError::ClockRefused {
            global: form_key.to_owned(),
            error,
        };
        match (global, rules::clock_global_writable(global)) {
            (ClockGlobal::GameHour, true) => clock.set_hour(value).map_err(refused),
            (ClockGlobal::TimeScale, true) => clock.set_time_scale(value).map_err(refused),
            _ => Err(GlobalError::ClockOwned(form_key.to_owned())),
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    reason = "the values pass through unchanged and must come back exactly"
)]
mod tests {
    use super::*;
    use crate::sim::world_clock::ClockError;

    const STORED: &str = "000A01:Test.esm";
    const HOUR: &str = "000A02:Test.esm";
    const DAYS: &str = "000A03:Test.esm";
    const MONTH: &str = "000A04:Test.esm";
    const YEAR: &str = "000A05:Test.esm";
    const SCALE: &str = "000A06:Test.esm";
    const DAY: &str = "000A07:Test.esm";
    const CONSTANT: &str = "000A08:Test.esm";

    fn store() -> GlobalStore {
        let globals = [
            (STORED, "TestCounter", 2.0),
            (HOUR, "GameHour", 99.0),
            (DAYS, "GameDaysPassed", 99.0),
            (MONTH, "GameMonth", 99.0),
            (YEAR, "GameYear", 99.0),
            (SCALE, "timescale", 99.0),
            (DAY, "GameDay", 99.0),
            (CONSTANT, "TestFixed", 5.0),
        ];
        GlobalStore::new(GlobalTable {
            values: globals
                .iter()
                .map(|&(key, _, value)| (key.to_owned(), value))
                .collect(),
            form_keys: globals
                .iter()
                .map(|&(key, editor_id, _)| (editor_id.to_owned(), key.to_owned()))
                .collect(),
            constants: HashSet::from([CONSTANT.to_owned()]),
        })
    }

    #[test]
    fn a_stored_global_reads_its_value_and_takes_a_new_one() {
        let mut store = store();
        let mut clock = WorldClock::fixture();

        assert_eq!(store.value(STORED, &clock), Ok(2.0));
        store.set(STORED, -7.25, &mut clock).unwrap();

        assert_eq!(store.value(STORED, &clock), Ok(-7.25));
    }

    #[test]
    fn an_unknown_global_is_an_error_for_reads_and_writes() {
        let mut store = store();
        let mut clock = WorldClock::fixture();
        let unknown = || GlobalError::UnknownGlobal("FFFFFF:Test.esm".into());

        assert_eq!(store.value("FFFFFF:Test.esm", &clock), Err(unknown()));
        assert_eq!(
            store.set("FFFFFF:Test.esm", 1.0, &mut clock),
            Err(unknown())
        );
    }

    #[test]
    fn the_clock_globals_are_answered_from_the_clock_not_their_data_value() {
        let store = store();
        let clock = WorldClock::fixture();

        assert_eq!(store.value(HOUR, &clock), Ok(11.0));
        assert_eq!(store.value(DAYS, &clock), Ok(1.0 + 11.0 / 24.0));
        assert_eq!(store.value(DAY, &clock), Ok(23.0));
        assert_eq!(store.value(MONTH, &clock), Ok(10.0));
        assert_eq!(store.value(YEAR, &clock), Ok(287.0));
        assert_eq!(store.value(SCALE, &clock), Ok(20.0));
    }

    #[test]
    fn a_constant_global_refuses_a_write_and_keeps_its_value() {
        let mut store = store();
        let mut clock = WorldClock::fixture();

        let result = store.set(CONSTANT, 1.0, &mut clock);

        assert_eq!(result, Err(GlobalError::Constant(CONSTANT.into())));
        assert_eq!(store.value(CONSTANT, &clock), Ok(5.0));
    }

    #[test]
    fn writing_game_hour_moves_the_clock() {
        let mut store = store();
        let mut clock = WorldClock::fixture();

        store.set(HOUR, 18.5, &mut clock).unwrap();

        assert_eq!(clock.hour(), 18.5);
        assert_eq!(store.value(HOUR, &clock), Ok(18.5));
    }

    #[test]
    fn writing_time_scale_changes_the_clock_speed() {
        let mut store = store();
        let mut clock = WorldClock::fixture();

        store.set(SCALE, 6.0, &mut clock).unwrap();

        assert_eq!(clock.time_scale(), 6.0);
    }

    #[test]
    fn an_hour_the_clock_refuses_is_an_error_and_leaves_the_clock() {
        let mut store = store();
        let mut clock = WorldClock::fixture();

        let result = store.set(HOUR, 30.0, &mut clock);

        assert_eq!(
            result,
            Err(GlobalError::ClockRefused {
                global: HOUR.into(),
                error: ClockError::HourOutOfRange(30.0)
            })
        );
        assert_eq!(clock, WorldClock::fixture());
    }

    #[test]
    fn the_date_and_days_passed_globals_cannot_be_written() {
        let mut store = store();
        let mut clock = WorldClock::fixture();

        for key in [DAYS, DAY, MONTH, YEAR] {
            assert_eq!(
                store.set(key, 3.0, &mut clock),
                Err(GlobalError::ClockOwned(key.into())),
                "{key}"
            );
        }
        assert_eq!(clock, WorldClock::fixture());
    }

    #[test]
    fn conditions_find_a_global_by_form_key_or_editor_id_in_any_case() {
        let store = store();

        assert_eq!(store.lookup_key("000a01:test.ESM"), Some(STORED));
        assert_eq!(store.lookup_key("testcounter"), Some(STORED));
        assert_eq!(store.lookup_key("TimeScale"), Some(SCALE));
        assert_eq!(store.lookup_key("NoSuchGlobal"), None);
    }
}
