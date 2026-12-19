//! How much of a frame the scripts may run: the original's `fUpdateBudgetMS` (`[Papyrus]`,
//! milliseconds). None of the game's INIs sets it, so its built-in default applies unless one
//! does.

use std::time::Duration;

use crate::assets::ini::{GameIni, IniError, IniKey};

const NANOS_PER_MILLI: f64 = 1e6;
const UPDATE_BUDGET: IniKey = IniKey::new("Papyrus", "fUpdateBudgetMS");

/// The built-in default of `fUpdateBudgetMS`, 1.2 ms, as the Creation Kit wiki documents it
/// (<https://www.creationkit.com/fallout4/index.php?title=Papyrus_INI_Settings>).
pub(crate) const DEFAULT_UPDATE_BUDGET_MS: f32 = 1.2;

/// The script time per frame from the game INI, else the built-in default (noted in the log). A
/// value that is set must be a finite number of milliseconds above 0.
pub(crate) fn update_budget(ini: &GameIni) -> Result<Duration, IniError> {
    let milliseconds = ini
        .optional_valid::<f32>(
            UPDATE_BUDGET,
            "a finite number of milliseconds above 0",
            |ms| ms.is_finite() && *ms > 0.0,
        )?
        .unwrap_or_else(|| {
            tracing::info!(
                "{} is not set in any game INI; the original's built-in default {DEFAULT_UPDATE_BUDGET_MS} ms applies",
                UPDATE_BUDGET.name
            );
            DEFAULT_UPDATE_BUDGET_MS
        });
    Ok(Duration::from_nanos(
        (f64::from(milliseconds) * NANOS_PER_MILLI).round() as u64,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budget_of(text: &str) -> Result<Duration, IniError> {
        update_budget(&GameIni::from_texts([text]))
    }

    #[test]
    fn without_the_key_the_budget_is_the_documented_default_of_1_2_ms() {
        assert_eq!(
            budget_of("[Papyrus]\nbEnableLogging=0\n").unwrap(),
            Duration::from_micros(1200)
        );
    }

    #[test]
    fn the_ini_value_in_milliseconds_sets_the_budget() {
        assert_eq!(
            budget_of("[Papyrus]\nfUpdateBudgetMS=2.5\n").unwrap(),
            Duration::from_micros(2500)
        );
    }

    #[test]
    fn a_budget_that_is_not_above_zero_is_rejected() {
        for value in ["0", "-1", "nan", "fast"] {
            let text = format!("[Papyrus]\nfUpdateBudgetMS={value}\n");
            assert!(budget_of(&text).is_err(), "{value}");
        }
    }
}
