//! The root motion of a furniture clip as the seated player's body moves by it: the table's
//! displacement in the model's axes turned onto the view, and the account of how far the world let
//! the body follow.

use glam::Vec3;

use super::look_direction;
use crate::bethesda_space::UNITS_FROM_ENGINE;

/// The body counts as drifted from the clip once the world has kept it this far short of what the
/// table asked in one episode. A design choice of the log line, which has no other effect: well
/// above the f32 spacing of the body's position, so rounding alone never reports, and below what
/// the pod exit clip's table asks within its first fraction of a second, so a body that stops
/// following the table is reported soon after it stops. The real-install test
/// `a_seated_player_follows_the_pod_exit_clip_table_while_the_door_opens_and_after` prints the
/// body beside that table.
const DRIFT_GAME_UNITS: f32 = 0.05;

/// The table's (x, up, z) displacement, along the model's right, up and backward axes, as a move
/// of the body in the world. The first-person body faces the view and the model faces its -Z axis, so
/// backward is against the view direction and right is to the right of it. Measured in the
/// original: the position read at the pod after its exit clip, at heading 180, lies at world +y
/// of where the body sat, which is against the view when that heading faces -y (inferred); the
/// real-install test `the_body_ends_the_pod_exit_clip_where_its_whole_table_puts_it_and_stays_there`
/// asserts that sign.
pub(super) fn world_displacement(model: Vec3, view_yaw: f32) -> Vec3 {
    let facing = look_direction(view_yaw, 0.0);
    let right = facing.cross(Vec3::Y);
    facing * -model.z + right * model.x + Vec3::Y * model.y
}

/// What the world kept the body from, over one stay in a furniture.
#[derive(Debug, Default)]
pub(super) struct EpisodeDrift {
    kept_short: Vec3,
    warned: bool,
}

impl EpisodeDrift {
    /// Counts a move the table `asked` and the world let the body make as `moved`; returns the gap
    /// in game units the first time it passes the drift tolerance, and `None` after.
    pub(super) fn record(&mut self, asked: Vec3, moved: Vec3) -> Option<f32> {
        self.kept_short += asked - moved;
        let gap = self.kept_short.length() * UNITS_FROM_ENGINE;
        if self.warned || gap <= DRIFT_GAME_UNITS {
            return None;
        }
        self.warned = true;
        Some(gap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const YAWS: [f32; 4] = [0.0, 0.7, -2.0, 3.0];

    #[test]
    fn backward_is_against_the_view_and_right_is_to_the_right_of_it_at_any_yaw() {
        for yaw in YAWS {
            let facing = look_direction(yaw, 0.0);
            let right = facing.cross(Vec3::Y);

            let backward = world_displacement(Vec3::new(0.0, 0.0, 2.0), yaw);
            let sideways = world_displacement(Vec3::new(3.0, 0.0, 0.0), yaw);

            assert!(
                backward.abs_diff_eq(-facing * 2.0, 1e-6),
                "yaw {yaw}: {backward}"
            );
            assert!(
                sideways.abs_diff_eq(right * 3.0, 1e-6),
                "yaw {yaw}: {sideways}"
            );
        }
    }

    #[test]
    fn a_displacement_keeps_its_length_at_any_yaw() {
        for yaw in YAWS {
            let moved = world_displacement(Vec3::new(3.0, 12.0, -4.0), yaw);

            assert!((moved.length() - 13.0).abs() < 1e-5, "yaw {yaw}: {moved}");
        }
    }

    #[test]
    fn up_is_up_whatever_the_view_yaw() {
        for yaw in YAWS {
            let moved = world_displacement(Vec3::new(3.0, 0.5, -4.0), yaw);

            assert_eq!(moved.y, 0.5, "yaw {yaw}");
        }
    }

    #[test]
    fn a_body_that_follows_the_table_never_drifts() {
        let mut drift = EpisodeDrift::default();

        for _ in 0..100 {
            let step = Vec3::new(0.01, 0.0, -0.02);
            assert_eq!(drift.record(step, step), None);
        }
    }

    #[test]
    fn the_first_gap_past_the_tolerance_is_reported_with_its_size_and_only_once() {
        let mut drift = EpisodeDrift::default();
        let asked = Vec3::new(0.0, 0.0, 0.004);

        assert_eq!(drift.record(asked, Vec3::ZERO), None, "0.04 game units");
        let gap = drift.record(asked, Vec3::ZERO).expect("0.08 game units");
        assert!((gap - 0.08).abs() < 1e-5, "{gap}");
        assert_eq!(drift.record(asked, Vec3::ZERO), None, "once per episode");
    }

    #[test]
    fn a_vertical_gap_counts_as_much_as_a_horizontal_one() {
        let mut drift = EpisodeDrift::default();
        let asked = Vec3::new(0.0, 0.004, 0.0);

        assert_eq!(drift.record(asked, Vec3::ZERO), None, "0.04 game units");
        let gap = drift.record(asked, Vec3::ZERO).expect("0.08 game units");
        assert!((gap - 0.08).abs() < 1e-5, "{gap}");
    }

    #[test]
    fn gaps_that_cancel_do_not_add_up_to_a_drift() {
        let mut drift = EpisodeDrift::default();
        let asked = Vec3::new(0.0, 0.0, 0.004);

        assert_eq!(drift.record(asked, Vec3::ZERO), None);
        assert_eq!(drift.record(Vec3::ZERO, asked), None);
        assert_eq!(drift.record(asked, Vec3::ZERO), None);
    }
}
