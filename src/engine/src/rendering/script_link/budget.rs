//! How much of a frame the scripts may run: the original's `fUpdateBudgetMS` (`[Papyrus]`,
//! milliseconds). None of the game's INIs sets it, so its built-in default applies unless one
//! does.

use std::time::Duration;

use crate::assets::ini::{GameIni, IniError, IniKey};
use crate::papyrus::{Budget, TimeBudget};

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

/// What the quest attach pass and the stacks' runs of one frame may use. The first time either
/// asks whether it may take a step decides the frame: when the frame's budget is already spent
/// then, the pass and the runs of the frame share a budget of their own, `slice` long, counted
/// from that moment; otherwise they stay on the frame's budget. Without this the work done
/// before them can spend the whole budget every frame, so no object is attached and no stack
/// ever starts.
pub(super) struct RunAllowance {
    slice: Option<Duration>,
    decided: bool,
    own: Option<TimeBudget>,
}

impl RunAllowance {
    pub(super) fn new(slice: Option<Duration>) -> Self {
        Self {
            slice,
            decided: false,
            own: None,
        }
    }

    pub(super) fn over<'a>(&'a mut self, frame: &'a mut dyn Budget) -> RunBudget<'a> {
        RunBudget {
            frame,
            allowance: self,
        }
    }
}

/// The budget a run takes its instructions and steps from, see [`RunAllowance`].
pub(super) struct RunBudget<'a> {
    frame: &'a mut dyn Budget,
    allowance: &'a mut RunAllowance,
}

impl RunBudget<'_> {
    fn decide(&mut self) {
        if std::mem::replace(&mut self.allowance.decided, true) {
            return;
        }
        if let Some(slice) = self.allowance.slice
            && !self.frame.take_step()
        {
            self.allowance.own = Some(TimeBudget::new(slice));
        }
    }

    fn active(&mut self) -> &mut dyn Budget {
        match self.allowance.own.as_mut() {
            Some(own) => own,
            None => &mut *self.frame,
        }
    }
}

impl Budget for RunBudget<'_> {
    fn take(&mut self) -> bool {
        self.active().take()
    }

    fn take_step(&mut self) -> bool {
        self.decide();
        self.active().take_step()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::papyrus::InstructionBudget;

    fn budget_of(text: &str) -> Result<Duration, IniError> {
        update_budget(&GameIni::from_texts([text]))
    }

    const SLICE: Duration = Duration::from_secs(60);

    struct RefusesSteps;

    impl Budget for RefusesSteps {
        fn take(&mut self) -> bool {
            true
        }

        fn take_step(&mut self) -> bool {
            false
        }
    }

    #[test]
    fn a_frame_that_refuses_a_step_is_spent_whatever_it_allows_per_instruction() {
        let mut frame = RefusesSteps;
        let mut allowance = RunAllowance::new(Some(SLICE));
        let mut run = allowance.over(&mut frame);

        assert!(run.take_step());
    }

    #[test]
    fn the_budget_of_its_own_ends_after_the_slice_for_every_run_of_the_frame() {
        let slice = Duration::from_millis(20);
        let mut frame = InstructionBudget::new(0);
        let mut allowance = RunAllowance::new(Some(slice));
        assert!(allowance.over(&mut frame).take_step());

        std::thread::sleep(slice * 3);

        assert!(!allowance.over(&mut frame).take_step());
    }

    #[test]
    fn a_frame_spent_at_the_first_step_gets_a_budget_of_its_own() {
        let mut frame = InstructionBudget::new(0);
        let mut allowance = RunAllowance::new(Some(SLICE));
        let mut run = allowance.over(&mut frame);

        assert!(run.take_step());
        assert!(run.take());
    }

    #[test]
    fn a_frame_not_spent_at_the_first_step_stays_on_its_budget_when_it_is_spent_later() {
        let mut frame = InstructionBudget::new(1);
        let mut allowance = RunAllowance::new(Some(SLICE));
        let mut run = allowance.over(&mut frame);

        assert!(run.take_step());
        assert!(run.take());
        assert!(!run.take_step());
        assert!(!run.take());
    }

    #[test]
    fn without_a_slice_a_spent_frame_stays_spent() {
        let mut frame = InstructionBudget::new(0);
        let mut allowance = RunAllowance::new(None);
        let mut run = allowance.over(&mut frame);

        assert!(!run.take_step());
        assert!(!run.take());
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
