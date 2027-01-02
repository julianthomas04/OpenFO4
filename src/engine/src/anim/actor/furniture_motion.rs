//! The displacement a furniture clip's root motion table gives the actor in one tick. The actor's
//! collision body leads everywhere else, so the table moves it only while the furniture holds the
//! swap slot.

use glam::Vec3;

use super::furniture::FurniturePhase;
use crate::anim::behavior::RootMotionStep;
use crate::anim::root_motion::RootMotion;
use crate::bethesda_space::UNITS_FROM_ENGINE;
use crate::utils::warn_once;

/// A turn of a table above this is not applied. Measured over the converted first-person furniture
/// pack, the largest turn of every table is either 0.0007 rad at most or pi, so any threshold
/// between the two sorts the data the same way; this one is a classifier, not a tolerance.
const UNAPPLIED_YAW_RADIANS: f32 = 0.05;
/// An enter clip whose table moves the body by more than this over the clip has a net
/// displacement. Measured over the same pack, the net displacement (last row less the first) of 20
/// of its 40 tables is 0.000004 game units at the most and of the other 20 it is 3.99 at the
/// least, so any threshold between them sorts the data the same way; this one is a classifier, not
/// a tolerance.
const NET_DISPLACEMENT_GAME_UNITS: f32 = 0.05;

/// The (x, up, z) displacement the tables of the clips that played this tick give the actor, in
/// the converted model's axes and engine units; zero while the furniture does not hold the slot.
/// A phase of `Ended` still counts: the tick that reaches the clip's end is the last one to move.
/// `enter_clip` is the clip the furniture's graph enters, by its name in the pack.
pub(super) fn furniture_displacement(
    steps: &[RootMotionStep],
    phase: FurniturePhase,
    enter_clip: Option<&str>,
) -> Vec3 {
    if !matches!(
        phase,
        FurniturePhase::Starting | FurniturePhase::Playing | FurniturePhase::Ended
    ) {
        return Vec3::ZERO;
    }
    let mut displacement = Vec3::ZERO;
    for step in steps {
        let Some(table) = step.clip.root_motion() else {
            continue;
        };
        let clip_name = step.clip.name();
        warn_if_the_turn_is_not_applied(clip_name, table);
        if enter_clip == Some(clip_name) {
            warn_if_the_enter_clip_moves_the_body(clip_name, table);
        }
        displacement += table.displacement_between(step.from, step.to);
    }
    displacement
}

/// Warns once per clip that its table turns the body, which is not applied.
fn warn_if_the_turn_is_not_applied(clip_name: &str, table: &RootMotion) {
    let yaw = table.largest_yaw();
    if yaw > UNAPPLIED_YAW_RADIANS {
        warn_once(&format!("furniture-root-motion-yaw:{clip_name}"), || {
            format!(
                "animation: the root motion of clip {clip_name} turns the body by up to \
                 {yaw:.3} rad; the turn is not applied"
            )
        });
    }
}

/// Warns once per clip that the clip that brings the player into the seat moves the body from
/// where the seat puts it. The engine puts the player on the seat's marker and then plays the
/// clip's table from there; where the original's clip starts relative to the marker is not
/// confirmed, so the body ends that far from the marker.
fn warn_if_the_enter_clip_moves_the_body(clip_name: &str, table: &RootMotion) {
    let net = table.net_displacement() * UNITS_FROM_ENGINE;
    if net.length() > NET_DISPLACEMENT_GAME_UNITS {
        warn_once(&format!("furniture-root-motion-enter:{clip_name}"), || {
            format!(
                "animation: clip {clip_name} brings the player into the furniture and its root \
                 motion table moves the body by ({:.2}, {:.2}, {:.2}) game units (right, up, \
                 backward) over the clip; where the clip starts relative to the seat's marker is \
                 not confirmed",
                net.x, net.y, net.z
            )
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::anim::clip::{Clip, Cycle};
    use crate::audio::test_support::SharedBuffer;

    /// x grows 0, 1, 3 with z 0, -2, -2 over a second; the middle row also lifts by `up` and turns
    /// by `yaw`, which the last row undoes.
    fn clip(name: &str, up: f32, yaw: f32) -> Arc<Clip> {
        with_table(
            name,
            RootMotion::new(
                0.5,
                &[
                    0.0, 0.0, 0.0, 0.0, //
                    1.0, up, -2.0, yaw, //
                    3.0, 0.0, -2.0, 0.0,
                ],
            )
            .unwrap(),
        )
    }

    fn with_table(name: &str, table: RootMotion) -> Arc<Clip> {
        Arc::new(plain_clip(name).with_root_motion(Some(table)))
    }

    fn plain_clip(name: &str) -> Clip {
        Clip::new(name.to_owned(), 1.0, Cycle::Clamp, Vec::new(), Vec::new()).unwrap()
    }

    fn step(clip: &Arc<Clip>, from: f32, to: f32) -> RootMotionStep {
        RootMotionStep {
            clip: Arc::clone(clip),
            from,
            to,
        }
    }

    fn played(clip: &Arc<Clip>, from: f32, to: f32, enter_clip: Option<&str>) -> Vec3 {
        furniture_displacement(&[step(clip, from, to)], FurniturePhase::Playing, enter_clip)
    }

    #[test]
    fn a_clip_that_played_moves_the_actor_by_its_table_while_the_furniture_holds_the_slot() {
        let clip = clip("holds-the-slot", 0.0, 0.0);
        for phase in [
            FurniturePhase::Starting,
            FurniturePhase::Playing,
            FurniturePhase::Ended,
        ] {
            let moved = furniture_displacement(&[step(&clip, 0.0, 0.5)], phase, None);

            assert_eq!(moved, Vec3::new(1.0, 0.0, -2.0), "{phase:?}");
        }
    }

    #[test]
    fn a_clip_moves_no_actor_when_the_furniture_does_not_hold_the_slot() {
        let clip = clip("does-not-hold-the-slot", 1.0, 0.0);
        for phase in [FurniturePhase::Inactive, FurniturePhase::Failed] {
            let moved = furniture_displacement(&[step(&clip, 0.0, 0.5)], phase, None);

            assert_eq!(moved, Vec3::ZERO, "{phase:?}");
        }
    }

    #[test]
    fn no_clip_played_means_no_move() {
        assert_eq!(
            furniture_displacement(&[], FurniturePhase::Playing, None),
            Vec3::ZERO
        );
    }

    #[test]
    fn a_clip_that_held_its_end_moves_nothing() {
        let clip = clip("held-end", 1.0, 0.0);

        let moved = furniture_displacement(&[step(&clip, 1.0, 1.0)], FurniturePhase::Ended, None);

        assert_eq!(moved, Vec3::ZERO);
    }

    #[test]
    fn the_total_over_ticks_is_the_tables_whole_displacement() {
        let clip = clip("whole-total", 0.0, 0.0);
        let times = [0.0, 0.1, 0.35, 0.5, 0.8, 1.0];

        let total: Vec3 = times
            .windows(2)
            .map(|pair| played(&clip, pair[0], pair[1], None))
            .sum();

        assert!(
            total.abs_diff_eq(Vec3::new(3.0, 0.0, -2.0), 1e-6),
            "{total}"
        );
    }

    #[test]
    fn the_up_column_of_the_table_lifts_the_actor_and_the_way_down_lowers_it_again() {
        let clip = clip("lifts-and-lowers", 1.0, 0.0);

        let rising = played(&clip, 0.0, 0.5, None);
        let falling = played(&clip, 0.5, 1.0, None);

        assert_eq!(rising, Vec3::new(1.0, 1.0, -2.0));
        assert_eq!(falling, Vec3::new(2.0, -1.0, 0.0));
    }

    #[test]
    fn a_table_that_turns_the_body_warns_once_for_its_clip_that_the_turn_is_not_applied_and_lifts_it_all_the_same()
     {
        let clip = clip("turns-and-rises", 1.0, 3.0);
        let log = SharedBuffer::default();
        let guard = log.capture("warn");

        let first = played(&clip, 0.0, 0.5, None);
        let second = played(&clip, 0.5, 1.0, None);
        drop(guard);

        assert_eq!(first + second, Vec3::new(3.0, 0.0, -2.0));
        assert_eq!(first.y, 1.0);
        let warnings = log.drain();
        assert_eq!(warnings.matches("WARN").count(), 1, "{warnings}");
        assert!(warnings.contains("turns-and-rises"), "{warnings}");
        assert!(warnings.contains("3.000 rad"), "{warnings}");
        assert!(warnings.contains("turn is not applied"), "{warnings}");
        assert!(!warnings.contains("lift"), "{warnings}");
    }

    #[test]
    fn a_table_that_only_turns_the_body_warns_once_for_its_clip() {
        let clip = clip("only-turns", 0.0, 3.0);
        let log = SharedBuffer::default();
        let guard = log.capture("warn");

        played(&clip, 0.0, 0.5, None);
        played(&clip, 0.5, 1.0, None);
        drop(guard);

        let warnings = log.drain();
        assert_eq!(warnings.matches("WARN").count(), 1, "{warnings}");
        assert!(warnings.contains("only-turns"), "{warnings}");
        assert!(warnings.contains("3.000 rad"), "{warnings}");
        assert!(warnings.contains("turn is not applied"), "{warnings}");
    }

    #[test]
    fn every_clip_whose_table_turns_the_body_warns_for_itself() {
        let first = clip("first-turner", 0.0, 3.0);
        let second = clip("second-turner", 0.0, 3.0);
        let log = SharedBuffer::default();
        let guard = log.capture("warn");

        furniture_displacement(
            &[step(&first, 0.0, 0.5), step(&second, 0.0, 0.5)],
            FurniturePhase::Playing,
            None,
        );
        drop(guard);

        let warnings = log.drain();
        assert_eq!(warnings.matches("WARN").count(), 2, "{warnings}");
        assert!(warnings.contains("first-turner"), "{warnings}");
        assert!(warnings.contains("second-turner"), "{warnings}");
    }

    #[test]
    fn the_steps_of_one_tick_add_up() {
        let clip = clip("two-steps", 0.0, 0.0);

        let moved = furniture_displacement(
            &[step(&clip, 0.0, 0.5), step(&clip, 0.5, 1.0)],
            FurniturePhase::Playing,
            None,
        );

        assert_eq!(moved, Vec3::new(3.0, 0.0, -2.0));
    }

    #[test]
    fn a_clip_without_a_table_leaves_the_table_of_the_next_step_in_the_tick_alone() {
        let plain = Arc::new(plain_clip("no-table"));
        let tabled = clip("after-no-table", 0.0, 0.0);

        let moved = furniture_displacement(
            &[step(&plain, 0.0, 0.5), step(&tabled, 0.0, 0.5)],
            FurniturePhase::Playing,
            None,
        );

        assert_eq!(moved, Vec3::new(1.0, 0.0, -2.0));
    }

    #[test]
    fn a_table_that_only_lifts_the_body_warns_of_nothing() {
        let clip = clip("only-lifts", 125.0, 0.0);
        let log = SharedBuffer::default();
        let guard = log.capture("warn");

        played(&clip, 0.0, 1.0, None);
        drop(guard);

        assert_eq!(log.drain(), "");
    }

    #[test]
    fn a_table_that_turns_the_body_by_a_hair_warns_of_nothing() {
        let clip = clip("turns-by-a-hair", 0.0, 0.04);
        let log = SharedBuffer::default();
        let guard = log.capture("warn");

        played(&clip, 0.0, 1.0, None);
        drop(guard);

        assert_eq!(log.drain(), "");
    }

    #[test]
    fn the_clip_that_brings_the_player_in_warns_once_that_its_start_is_unconfirmed_and_still_moves_the_body()
     {
        let clip = clip("enters-with-a-net", 1.0, 0.0);
        let log = SharedBuffer::default();
        let guard = log.capture("warn");

        let first = played(&clip, 0.0, 0.5, Some("enters-with-a-net"));
        let second = played(&clip, 0.5, 1.0, Some("enters-with-a-net"));
        drop(guard);

        assert_eq!(first + second, Vec3::new(3.0, 0.0, -2.0));
        let warnings = log.drain();
        assert_eq!(warnings.matches("WARN").count(), 1, "{warnings}");
        assert!(warnings.contains("enters-with-a-net"), "{warnings}");
        assert!(warnings.contains("not confirmed"), "{warnings}");
        assert!(warnings.contains("30.00, 0.00, -20.00"), "{warnings}");
    }

    #[test]
    fn a_clip_other_than_the_enter_clip_does_not_warn_of_an_unconfirmed_start() {
        let clip = clip("not-the-enter-clip", 0.0, 0.0);
        let log = SharedBuffer::default();
        let guard = log.capture("warn");

        played(&clip, 0.0, 1.0, Some("another-clip"));
        played(&clip, 0.0, 1.0, None);
        drop(guard);

        assert_eq!(log.drain(), "");
    }

    #[test]
    fn an_enter_clip_that_ends_where_it_starts_warns_of_nothing() {
        let table = RootMotion::new(0.5, &[0.0; 12]).unwrap();
        let clip = with_table("enters-in-place", table);
        let log = SharedBuffer::default();
        let guard = log.capture("warn");

        played(&clip, 0.0, 1.0, Some("enters-in-place"));
        drop(guard);

        assert_eq!(log.drain(), "");
    }
}
