//! The displacement a clip carries for the body that plays it: the installer extracts it from the
//! Havok reference frame and writes it into the clip pack as a table of one row per step.

use glam::Vec3;

/// Values per row: x, up, z and yaw.
const COLUMNS: usize = 4;
const X: usize = 0;
const UP: usize = 1;
const Z: usize = 2;
const YAW: usize = 3;

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum RootMotionError {
    #[error("the reference frame holds no row")]
    NoRows,
    #[error("the reference frame holds {0} samples, which is not a whole number of rows")]
    PartialRow(usize),
    #[error("the reference frame step {0} is not a positive finite number of seconds")]
    InvalidStep(f32),
    #[error("row {row} of the reference frame holds a value that is not finite")]
    NonFiniteSample { row: usize },
}

/// The table of one clip, in the clip's own time. Positions are in engine units in the converted
/// model's axes: x to its right, z backward (the model faces its -Z axis), up is y.
#[derive(Clone, Debug, PartialEq)]
pub struct RootMotion {
    step: f32,
    rows: Vec<[f32; COLUMNS]>,
}

impl RootMotion {
    /// The table of rows (x, up, z, yaw) in `samples`, `step` seconds apart. A table of a single
    /// row has no step to check.
    pub fn new(step: f32, samples: &[f32]) -> Result<Self, RootMotionError> {
        let (whole_rows, remainder) = samples.as_chunks::<COLUMNS>();
        if !remainder.is_empty() {
            return Err(RootMotionError::PartialRow(samples.len()));
        }
        let rows: Vec<[f32; COLUMNS]> = whole_rows
            .iter()
            .map(|row| [row[X], row[UP], row[Z], row[YAW]])
            .collect();
        if rows.is_empty() {
            return Err(RootMotionError::NoRows);
        }
        if let Some(row) = rows
            .iter()
            .position(|row| row.iter().any(|v| !v.is_finite()))
        {
            return Err(RootMotionError::NonFiniteSample { row });
        }
        if rows.len() > 1 && !(step.is_finite() && step > 0.0) {
            return Err(RootMotionError::InvalidStep(step));
        }
        Ok(Self { step, rows })
    }

    /// Seconds between two rows.
    pub fn step(&self) -> f32 {
        self.step
    }

    /// How long the table covers, from its first row to its last.
    pub fn seconds(&self) -> f32 {
        self.step * (self.rows.len() - 1) as f32
    }

    /// Where the table has the body at `clip_time` as (x, up, z), the rows interpolated linearly
    /// and the ends held.
    pub fn at(&self, clip_time: f32) -> Vec3 {
        let last = self.rows.len() - 1;
        let position = if last == 0 {
            0.0
        } else {
            (clip_time / self.step).clamp(0.0, last as f32)
        };
        let below = position.floor() as usize;
        let above = (below + 1).min(last);
        let blend = position - below as f32;
        let component =
            |axis: usize| self.rows[below][axis] * (1.0 - blend) + self.rows[above][axis] * blend;
        Vec3::new(component(X), component(UP), component(Z))
    }

    /// How far the table moves the body as the clip goes from `from` to `to`, as (x, up, z);
    /// negative of the way back when `to` is before `from`. The sum over consecutive intervals is
    /// the whole interval's, so the total does not depend on how the time is cut into steps.
    pub fn displacement_between(&self, from: f32, to: f32) -> Vec3 {
        self.at(to) - self.at(from)
    }

    /// How far the table moves the body over the whole clip, as (x, up, z).
    pub fn net_displacement(&self) -> Vec3 {
        self.displacement_between(0.0, self.seconds())
    }

    /// The largest turn the table makes, either way, in radians.
    pub fn largest_yaw(&self) -> f32 {
        self.rows
            .iter()
            .map(|row| row[YAW].abs())
            .fold(0.0, f32::max)
    }
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    reason = "fixture values are exactly representable in f32"
)]
mod tests {
    use super::*;

    /// Three rows half a second apart: x grows 0, 1, 3 and z 0, -2, -2; one row also lifts and
    /// turns.
    fn table() -> RootMotion {
        RootMotion::new(
            0.5,
            &[
                0.0, 0.0, 0.0, 0.0, //
                1.0, 0.25, -2.0, 0.5, //
                3.0, 0.0, -2.0, -0.75,
            ],
        )
        .unwrap()
    }

    #[test]
    fn the_table_is_read_on_a_row_and_interpolated_between_rows() {
        let table = table();

        assert_eq!(table.at(0.5), Vec3::new(1.0, 0.25, -2.0));
        assert_eq!(table.at(0.25), Vec3::new(0.5, 0.125, -1.0));
        assert_eq!(table.at(0.75), Vec3::new(2.0, 0.125, -2.0));
    }

    #[test]
    fn the_ends_of_the_table_are_held() {
        let table = table();

        assert_eq!(table.at(-1.0), Vec3::ZERO);
        assert_eq!(table.at(1.0), Vec3::new(3.0, 0.0, -2.0));
        assert_eq!(table.at(40.0), Vec3::new(3.0, 0.0, -2.0));
        assert_eq!(table.displacement_between(1.0, 40.0), Vec3::ZERO);
        assert_eq!(table.displacement_between(-3.0, 0.0), Vec3::ZERO);
    }

    #[test]
    fn a_clip_run_backwards_moves_the_body_back() {
        let table = table();

        assert_eq!(
            table.displacement_between(0.5, 0.0),
            Vec3::new(-1.0, -0.25, 2.0)
        );
    }

    #[test]
    fn the_total_displacement_does_not_depend_on_how_the_time_is_cut() {
        let table = table();
        let whole = table.displacement_between(0.1, 0.9);

        let steps = [0.1, 0.3, 0.45, 0.5, 0.52, 0.9];
        let cut: Vec3 = steps
            .windows(2)
            .map(|pair| table.displacement_between(pair[0], pair[1]))
            .sum();

        assert!(whole.abs_diff_eq(cut, 1e-6), "{whole} against {cut}");
    }

    #[test]
    fn a_table_of_one_row_holds_that_row_whatever_the_step() {
        let table = RootMotion::new(0.0, &[2.0, 0.5, -1.0, 0.0]).unwrap();

        assert_eq!(table.at(0.0), Vec3::new(2.0, 0.5, -1.0));
        assert_eq!(table.at(9.0), Vec3::new(2.0, 0.5, -1.0));
        assert_eq!(table.displacement_between(0.0, 9.0), Vec3::ZERO);
    }

    #[test]
    fn the_largest_turn_of_a_table_is_reported_either_way() {
        assert_eq!(table().largest_yaw(), 0.75);
    }

    #[test]
    fn the_net_displacement_is_the_last_row_less_the_first_in_all_three_axes() {
        assert_eq!(table().net_displacement(), Vec3::new(3.0, 0.0, -2.0));
        let lifting = RootMotion::new(1.0, &[1.0, 0.5, 0.0, 0.0, 1.5, 2.5, -1.0, 0.0]).unwrap();

        assert_eq!(lifting.net_displacement(), Vec3::new(0.5, 2.0, -1.0));
    }

    #[test]
    fn a_table_of_one_row_has_no_net_displacement() {
        let table = RootMotion::new(0.0, &[2.0, 0.5, -1.0, 0.0]).unwrap();

        assert_eq!(table.net_displacement(), Vec3::ZERO);
    }

    #[test]
    fn a_table_that_cannot_be_read_is_refused_by_the_field_that_is_wrong() {
        assert_eq!(
            RootMotion::new(0.5, &[]).unwrap_err(),
            RootMotionError::NoRows
        );
        assert_eq!(
            RootMotion::new(0.5, &[0.0; 6]).unwrap_err(),
            RootMotionError::PartialRow(6)
        );
        assert_eq!(
            RootMotion::new(0.0, &[0.0; 8]).unwrap_err(),
            RootMotionError::InvalidStep(0.0)
        );
        assert!(matches!(
            RootMotion::new(f32::NAN, &[0.0; 8]),
            Err(RootMotionError::InvalidStep(step)) if step.is_nan()
        ));
        let mut samples = [0.0; 12];
        samples[6] = f32::INFINITY;
        assert_eq!(
            RootMotion::new(0.5, &samples).unwrap_err(),
            RootMotionError::NonFiniteSample { row: 1 }
        );
    }
}
