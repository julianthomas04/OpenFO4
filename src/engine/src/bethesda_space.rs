//! Bethesda (Creation Engine) coordinates to engine space. Bethesda space is
//! Z-up in game units; the engine is Y-up with one engine unit = 10 game units.
//! Every placement, light and authored ragdoll pose goes through these, so they
//! agree on one convention.

use glam::{Quat, Vec3};
use std::f32::consts::{FRAC_PI_2, PI, TAU};

/// Engine units per Bethesda game unit.
pub const UNITS_TO_ENGINE: f32 = 0.1;

/// Bethesda game units per engine unit.
pub const UNITS_FROM_ENGINE: f32 = 10.0;

/// Engine units per metre of the game world, the Havok metre: it is 1 / 0.0142875 = 69.99 game
/// units, 6.999 engine units (one engine unit is about 14.3 cm), and this is the 7 that collision
/// geometry is baked with. Every constant stated in metres converts through it.
///
/// Rapier is tuned for metre-scale worlds and keeps its internal tolerances (contact margin,
/// sleep thresholds, CCD) right at other scales through `IntegrationParameters.length_unit`, so
/// it must be told the world is this many times metre-scale.
pub const ENGINE_UNITS_PER_METER: f32 = 7.0;

/// A Bethesda vector `(x, y, z)` with its axes mapped to engine axes, unscaled.
pub fn axes_to_engine(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, z, -y)
}

/// An engine vector with its axes mapped back to Bethesda axes, unscaled.
pub fn axes_from_engine(v: Vec3) -> Vec3 {
    Vec3::new(v.x, -v.z, v.y)
}

/// An engine position or offset in Bethesda game units.
pub fn position_from_engine(v: Vec3) -> Vec3 {
    axes_from_engine(v) * UNITS_FROM_ENGINE
}

/// A Bethesda position or offset in engine units.
pub fn position_to_engine(x: f32, y: f32, z: f32) -> Vec3 {
    axes_to_engine(x, y, z) * UNITS_TO_ENGINE
}

/// Engine-space rotation of Bethesda Euler angles (radians), as REFR rotations
/// and XRGD ragdoll bone rotations store them.
pub fn rotation_to_engine(x: f32, y: f32, z: f32) -> Quat {
    Quat::from_rotation_x(-x) * Quat::from_rotation_z(y) * Quat::from_rotation_y(-z)
}

/// Compass heading in degrees for an engine camera yaw (radians, `forward = (cos, _, sin)`):
/// Bethesda north (+Y, engine -Z) is 0, increasing clockwise, rounded to 0.1 and in `[0, 360)`.
/// For readouts; the compass strip takes [`exact_compass_heading_degrees`].
pub fn compass_heading_degrees(yaw: f32) -> f32 {
    let rounded = (exact_compass_heading_degrees(yaw) * 10.0).round() / 10.0;
    if rounded >= 360.0 { 0.0 } else { rounded }
}

/// [`compass_heading_degrees`] without the rounding, so a slow turn moves the compass strip
/// smoothly instead of in steps of 0.1 degree.
pub fn exact_compass_heading_degrees(yaw: f32) -> f32 {
    compass_degrees((yaw + FRAC_PI_2).to_degrees())
}

/// [`exact_compass_heading_degrees`] in an interior, whose north is turned by the Z rotation of
/// its `NorthMarker` (`north_rotation_degrees`, 0 without one): the angle minus that rotation.
/// Measured in the original in `CambridgePD01` (rotation 300, residual 0.09 degrees); the
/// prediction for `ConcordMuseum01` (137.29) is still to be captured.
pub fn interior_compass_heading_degrees(yaw: f32, north_rotation_degrees: f32) -> f32 {
    compass_degrees(exact_compass_heading_degrees(yaw) - north_rotation_degrees)
}

/// Compass bearing in degrees from engine-space point `from` to point `to`, in the convention of
/// [`exact_compass_heading_degrees`] (north 0, clockwise, unrounded, in `[0, 360)`); height is
/// ignored. Coincident horizontal positions have no direction and read 0.
pub fn compass_bearing_degrees(from: Vec3, to: Vec3) -> f32 {
    let east = to.x - from.x;
    let north = from.z - to.z;
    compass_degrees(east.atan2(north).to_degrees())
}

/// Signed angle in degrees from a compass `heading` to a `bearing`, in `(-180, 180]`: positive
/// when the bearing lies clockwise (to the right) of the heading, 180 straight behind.
pub fn relative_bearing_degrees(bearing: f32, heading: f32) -> f32 {
    let turn = (bearing - heading).rem_euclid(360.0);
    if turn > 180.0 { turn - 360.0 } else { turn }
}

/// `degrees` wrapped into `[0, 360)`; `rem_euclid` alone returns 360 for a tiny negative angle.
fn compass_degrees(degrees: f32) -> f32 {
    let wrapped = degrees.rem_euclid(360.0);
    if wrapped >= 360.0 { 0.0 } else { wrapped }
}

/// Engine camera yaw (radians) that faces a Bethesda Z rotation (radians): rotation 0 faces
/// north (+Y, engine -Z), and the compass forward `(sin z, cos z)` in Bethesda space is
/// `(sin z, 0, -cos z)` in engine space, so `yaw = z - PI/2`.
pub fn yaw_from_rotation_z(rotation_z: f32) -> f32 {
    rotation_z - FRAC_PI_2
}

/// The Bethesda Z rotation (radians) whose facing reads as `degrees` on the compass: the exact
/// inverse of [`compass_heading_degrees`] after [`yaw_from_rotation_z`].
pub fn rotation_z_from_compass_heading_degrees(degrees: f32) -> f32 {
    degrees.to_radians()
}

/// The rotation about the vertical axis (radians, 0 faces engine -Z) that faces the horizontal
/// direction of `direction`; `None` for a vertical one.
pub fn yaw_towards(direction: Vec3) -> Option<f32> {
    let horizontal = direction.with_y(0.0).try_normalize()?;
    Some((-horizontal.x).atan2(-horizontal.z))
}

/// The signed angle from `from` to `to` by the shorter way, in `-PI..PI`.
pub fn yaw_difference(from: f32, to: f32) -> f32 {
    (to - from + PI).rem_euclid(TAU) - PI
}

/// `yaw` turned towards `target` by the shorter way, by at most `most` radians.
pub fn turn_yaw_towards(yaw: f32, target: f32, most: f32) -> f32 {
    yaw + yaw_difference(yaw, target).clamp(-most, most)
}

/// Ray casting with the boundary counted as inside.
pub fn polygon_contains(polygon: &[(f32, f32)], point: (f32, f32)) -> bool {
    let (px, py) = (f64::from(point.0), f64::from(point.1));
    let mut inside = false;
    for (index, &(ax, ay)) in polygon.iter().enumerate() {
        let (bx, by) = polygon[(index + 1) % polygon.len()];
        let (ax, ay, bx, by) = (f64::from(ax), f64::from(ay), f64::from(bx), f64::from(by));
        if on_segment((ax, ay), (bx, by), (px, py)) {
            return true;
        }
        if (ay > py) != (by > py) && px < (bx - ax) * (py - ay) / (by - ay) + ax {
            inside = !inside;
        }
    }
    inside
}

fn on_segment(a: (f64, f64), b: (f64, f64), p: (f64, f64)) -> bool {
    let cross = (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
    cross == 0.0
        && p.0 >= a.0.min(b.0)
        && p.0 <= a.0.max(b.0)
        && p.1 >= a.1.min(b.1)
        && p.1 <= a.1.max(b.1)
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    reason = "expected values are exact literals parsed or copied, not computed"
)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn assert_vec_close(actual: Vec3, expected: Vec3) {
        assert!(
            actual.abs_diff_eq(expected, 1e-5),
            "expected {expected:?}, got {actual:?}"
        );
    }

    #[test]
    fn yaw_towards_is_zero_towards_engine_minus_z_and_quarter_turns_towards_minus_x() {
        assert_eq!(yaw_towards(Vec3::NEG_Z), Some(0.0));
        assert!((yaw_towards(Vec3::NEG_X).unwrap() - FRAC_PI_2).abs() < 1e-6);
        assert!((yaw_towards(Vec3::X).unwrap() + FRAC_PI_2).abs() < 1e-6);
        assert!((yaw_towards(Vec3::Z).unwrap().abs() - PI).abs() < 1e-6);
    }

    #[test]
    fn yaw_towards_ignores_height_and_has_no_yaw_for_a_vertical_direction() {
        assert_eq!(yaw_towards(Vec3::new(0.0, 5.0, -1.0)), Some(0.0));
        assert_eq!(yaw_towards(Vec3::Y), None);
    }

    #[test]
    fn the_yaw_difference_is_the_signed_shorter_way_round() {
        assert!((yaw_difference(0.0, 1.0) - 1.0).abs() < 1e-6);
        assert!((yaw_difference(1.0, 0.0) + 1.0).abs() < 1e-6);
        assert!((yaw_difference(3.0, -3.0) - (TAU - 6.0)).abs() < 1e-5);
        assert!((yaw_difference(-3.0, 3.0) + (TAU - 6.0)).abs() < 1e-5);
    }

    #[test]
    fn turning_takes_the_shorter_way_and_at_most_the_given_step() {
        assert!((turn_yaw_towards(0.0, 1.0, 0.25) - 0.25).abs() < 1e-6);
        assert!((turn_yaw_towards(0.0, -1.0, 0.25) + 0.25).abs() < 1e-6);
        assert!((turn_yaw_towards(0.0, 0.1, 0.25) - 0.1).abs() < 1e-6);
        // From just below PI to just above -PI is a short way round, upwards.
        assert!(turn_yaw_towards(3.0, -3.0, 0.1) > 3.0);
    }

    #[test]
    fn axes_map_bethesda_z_up_to_engine_y_up_with_y_negated() {
        assert_eq!(axes_to_engine(1.0, 2.0, 3.0), Vec3::new(1.0, 3.0, -2.0));
    }

    #[test]
    fn axes_from_engine_inverts_axes_to_engine() {
        let bethesda = Vec3::new(1.0, -2.0, 3.0);
        assert_vec_close(
            axes_from_engine(axes_to_engine(bethesda.x, bethesda.y, bethesda.z)),
            bethesda,
        );
    }

    #[test]
    fn position_from_engine_inverts_position_to_engine() {
        let engine = position_to_engine(120.0, -340.0, 56.0);
        assert_vec_close(position_from_engine(engine), Vec3::new(120.0, -340.0, 56.0));
    }

    #[test]
    fn position_scales_game_units_to_tenths() {
        assert_vec_close(
            position_to_engine(100.0, 200.0, 300.0),
            Vec3::new(10.0, 30.0, -20.0),
        );
    }

    #[test]
    fn bethesda_north_is_engine_negative_z() {
        assert_vec_close(
            position_to_engine(0.0, 10.0, 0.0),
            Vec3::new(0.0, 0.0, -1.0),
        );
    }

    #[test]
    fn zero_rotation_is_identity() {
        assert!(rotation_to_engine(0.0, 0.0, 0.0).abs_diff_eq(Quat::IDENTITY, 1e-6));
    }

    #[test]
    fn heading_of_ninety_degrees_turns_north_facing_object_to_face_east() {
        let north = axes_to_engine(0.0, 1.0, 0.0);
        let east = axes_to_engine(1.0, 0.0, 0.0);
        assert_vec_close(rotation_to_engine(0.0, 0.0, FRAC_PI_2) * north, east);
    }

    #[test]
    fn positive_pitch_tilts_the_forward_axis_down() {
        let north = axes_to_engine(0.0, 1.0, 0.0);
        let down = axes_to_engine(0.0, 0.0, -1.0);
        assert_vec_close(rotation_to_engine(FRAC_PI_2, 0.0, 0.0) * north, down);
    }

    fn yaw_facing(direction: Vec3) -> f32 {
        direction.z.atan2(direction.x)
    }

    #[test]
    fn compass_heading_reads_zero_north_and_increases_clockwise() {
        let heading = |bethesda: Vec3| {
            compass_heading_degrees(yaw_facing(axes_to_engine(
                bethesda.x, bethesda.y, bethesda.z,
            )))
        };
        assert_eq!(heading(Vec3::Y), 0.0);
        assert_eq!(heading(Vec3::X), 90.0);
        assert_eq!(heading(-Vec3::Y), 180.0);
        assert_eq!(heading(-Vec3::X), 270.0);
    }

    #[test]
    fn compass_heading_wraps_into_zero_inclusive_to_360_exclusive() {
        assert_eq!(compass_heading_degrees(-FRAC_PI_2 - 1e-9), 0.0);
        assert_eq!(compass_heading_degrees(-FRAC_PI_2 - 0.0001), 0.0);
        assert_eq!(compass_heading_degrees(-FRAC_PI_2 - 0.01), 359.4);
        assert_eq!(
            compass_heading_degrees(-FRAC_PI_2 + 4.0 * std::f32::consts::TAU),
            0.0
        );
        assert_eq!(
            compass_heading_degrees(-FRAC_PI_2 - std::f32::consts::TAU),
            0.0
        );
    }

    fn assert_degrees(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() < 1e-3,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn bearing_to_the_cardinal_points_reads_the_compass_directions() {
        let from = axes_to_engine(1000.0, -2000.0, 50.0);
        let bearing =
            |dx: f32, dy: f32| compass_bearing_degrees(from, from + axes_to_engine(dx, dy, 0.0));
        assert_degrees(bearing(0.0, 5.0), 0.0);
        assert_degrees(bearing(5.0, 0.0), 90.0);
        assert_degrees(bearing(0.0, -5.0), 180.0);
        assert_degrees(bearing(-5.0, 0.0), 270.0);
        assert_degrees(bearing(5.0, 5.0), 45.0);
    }

    #[test]
    fn bearing_wraps_at_north_is_unrounded_and_ignores_height() {
        let from = Vec3::ZERO;
        let north_by = |east: f32| axes_to_engine(east, 100.0, 7000.0);
        let small = 0.01_f32.atan2(100.0).to_degrees();
        assert_degrees(
            compass_bearing_degrees(from, north_by(-0.01)),
            360.0 - small,
        );
        assert_degrees(compass_bearing_degrees(from, north_by(0.01)), small);
        assert!(compass_bearing_degrees(from, north_by(0.01)) > 0.0);
        assert_eq!(compass_bearing_degrees(from, from), 0.0);
    }

    #[test]
    fn bearing_between_game_positions_is_the_bethesda_atan_of_east_over_north() {
        let from = position_to_engine(-80768.0, 88175.0, 9000.0);
        let to = position_to_engine(-89272.0, 91369.0, 8924.0);
        let expected = (-89272.0f32 + 80768.0)
            .atan2(91369.0 - 88175.0)
            .to_degrees();
        assert_degrees(
            compass_bearing_degrees(from, to),
            expected.rem_euclid(360.0),
        );
    }

    #[test]
    fn a_heading_toward_a_point_reads_as_the_bearing_of_that_point() {
        let from = position_to_engine(0.0, 0.0, 0.0);
        let to = position_to_engine(3000.0, -4000.0, 0.0);
        let toward = (to - from).normalize();
        let heading = exact_compass_heading_degrees(yaw_facing(toward));
        assert_degrees(compass_bearing_degrees(from, to), heading);
    }

    #[test]
    fn the_exact_heading_moves_by_less_than_the_rounding_step_and_rounds_to_the_readout() {
        let yaw = -FRAC_PI_2 + 12.34_f32.to_radians();
        let exact = exact_compass_heading_degrees(yaw);
        assert_degrees(exact, 12.34);
        assert_eq!(compass_heading_degrees(yaw), 12.3);
        assert!(exact_compass_heading_degrees(yaw + 0.01_f32.to_radians()) > exact);
    }

    #[test]
    fn the_exact_heading_wraps_into_zero_inclusive_to_360_exclusive() {
        for yaw in [
            -FRAC_PI_2 - 1e-9,
            -FRAC_PI_2 - 1e-7,
            -FRAC_PI_2 + 4.0 * std::f32::consts::TAU,
        ] {
            let heading = exact_compass_heading_degrees(yaw);
            assert!((0.0..360.0).contains(&heading), "yaw {yaw}: {heading}");
        }
    }

    #[test]
    fn an_interior_heading_is_the_angle_minus_the_north_marker_rotation() {
        let facing = |degrees: f32| -FRAC_PI_2 + degrees.to_radians();
        for (angle, expected) in [(0.0, 60.0), (90.0, 150.0), (205.0, 265.0), (300.0, 0.0)] {
            assert_degrees(
                interior_compass_heading_degrees(facing(angle), 300.0),
                expected,
            );
        }
        let yaw = facing(33.3);
        assert_eq!(
            interior_compass_heading_degrees(yaw, 0.0),
            exact_compass_heading_degrees(yaw)
        );
    }

    #[test]
    fn relative_bearing_is_signed_and_wraps_at_north_and_south() {
        assert_eq!(relative_bearing_degrees(90.0, 0.0), 90.0);
        assert_eq!(relative_bearing_degrees(270.0, 0.0), -90.0);
        assert_eq!(relative_bearing_degrees(10.0, 350.0), 20.0);
        assert_eq!(relative_bearing_degrees(350.0, 10.0), -20.0);
        assert_eq!(relative_bearing_degrees(180.0, 0.0), 180.0);
        assert_eq!(relative_bearing_degrees(0.0, 180.0), 180.0);
        assert_eq!(relative_bearing_degrees(0.0, 0.0), 0.0);
    }

    proptest! {
        #[test]
        fn a_point_straight_ahead_has_a_relative_bearing_of_zero(
            yaw in -7.0f32..7.0,
            distance in 1_000.0f32..50_000.0,
            from in prop::array::uniform3(-100_000.0f32..100_000.0),
        ) {
            let from = Vec3::from(from);
            let ahead = from + Vec3::new(yaw.cos(), 0.0, yaw.sin()) * distance;
            let heading = exact_compass_heading_degrees(yaw);
            let relative = relative_bearing_degrees(compass_bearing_degrees(from, ahead), heading);
            // A coordinate up to 150 000 is rounded to 2^-6 at most, so each of the two ground
            // coordinates of `ahead` is off by 2^-7 and the direction by about 0.02 / distance
            // radians: at the shortest distance here 0.0012 degrees, far inside the tolerance.
            prop_assert!(relative.abs() <= 0.1, "relative {relative}");
        }

        #[test]
        fn a_relative_bearing_stays_in_the_half_open_half_circle(
            bearing in 0.0f32..360.0,
            heading in 0.0f32..360.0,
        ) {
            let relative = relative_bearing_degrees(bearing, heading);
            prop_assert!(relative > -180.0 && relative <= 180.0, "relative {relative}");
        }

        #[test]
        fn a_bearing_is_a_compass_degree_in_range(
            from in prop::array::uniform3(-100_000.0f32..100_000.0),
            to in prop::array::uniform3(-100_000.0f32..100_000.0),
        ) {
            let bearing = compass_bearing_degrees(Vec3::from(from), Vec3::from(to));
            prop_assert!((0.0..360.0).contains(&bearing), "bearing {bearing}");
        }
    }

    proptest! {
        #[test]
        fn rotation_preserves_vector_length_for_arbitrary_angles(
            angles in prop::array::uniform3(-7.0f32..7.0),
            v in prop::array::uniform3(-100.0f32..100.0),
        ) {
            let q = rotation_to_engine(angles[0], angles[1], angles[2]);
            let vector = Vec3::from(v);
            prop_assert!(((q * vector).length() - vector.length()).abs() < 1e-3);
        }

        #[test]
        fn heading_alone_never_changes_height(
            heading in -7.0f32..7.0,
            v in prop::array::uniform3(-100.0f32..100.0),
        ) {
            let vector = axes_to_engine(v[0], v[1], v[2]);
            let turned = rotation_to_engine(0.0, 0.0, heading) * vector;
            prop_assert!((turned.y - vector.y).abs() < 1e-3);
        }
    }

    #[test]
    fn a_compass_heading_survives_the_round_trip_through_a_rotation() {
        for tenths in 0..3600 {
            let degrees = tenths as f32 / 10.0;
            let yaw = yaw_from_rotation_z(rotation_z_from_compass_heading_degrees(degrees));
            assert_eq!(compass_heading_degrees(yaw), degrees);
        }
    }

    const SQUARE: [(f32, f32); 4] = [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)];

    #[test]
    fn polygon_inside_outside_and_edges() {
        assert!(polygon_contains(&SQUARE, (50.0, 50.0)));
        assert!(!polygon_contains(&SQUARE, (150.0, 50.0)));
        assert!(!polygon_contains(&SQUARE, (50.0, -0.5)));
        assert!(polygon_contains(&SQUARE, (100.0, 50.0)));
        assert!(polygon_contains(&SQUARE, (50.0, 0.0)));
        assert!(polygon_contains(&SQUARE, (0.0, 0.0)));
    }

    #[test]
    fn concave_polygon_excludes_its_notch() {
        let u_shape = [
            (0.0, 0.0),
            (30.0, 0.0),
            (30.0, 70.0),
            (70.0, 70.0),
            (70.0, 0.0),
            (100.0, 0.0),
            (100.0, 100.0),
            (0.0, 100.0),
        ];
        assert!(!polygon_contains(&u_shape, (50.0, 30.0)));
        assert!(polygon_contains(&u_shape, (50.0, 85.0)));
        assert!(polygon_contains(&u_shape, (10.0, 30.0)));
        assert!(polygon_contains(&u_shape, (90.0, 30.0)));
    }

    #[test]
    fn an_empty_polygon_contains_nothing() {
        assert!(!polygon_contains(&[], (0.0, 0.0)));
    }

    #[test]
    fn a_rotation_of_zero_faces_north_and_a_quarter_turn_faces_east() {
        assert_eq!(compass_heading_degrees(yaw_from_rotation_z(0.0)), 0.0);
        assert_eq!(
            compass_heading_degrees(yaw_from_rotation_z(FRAC_PI_2)),
            90.0
        );
    }
}
