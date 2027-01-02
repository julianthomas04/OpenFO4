use glam::{Quat, Vec3};

use crate::diag::physics_contact::{
    ContactSource, contact_line, hinge_angle, hinge_line, player_line,
};

#[test]
fn lines_convert_units_escape_names_and_report_invalid_values() {
    assert_eq!(
        player_line(7, Vec3::new(1.0, 2.0, 3.0)),
        "physics-player: step=7 feet=(10.00,-30.00,20.00)"
    );
    assert_eq!(
        hinge_line(
            7,
            Some("a\"b"),
            2,
            None,
            Some(30.0),
            Some(Vec3::new(1.0, 2.0, 3.0))
        ),
        "physics-hinge: step=7 ref=\"a\\\"b\" joint=2 bone=none angle_deg=+30.000 axis=(1.000000,-3.000000,2.000000)"
    );
    assert_eq!(
        contact_line(
            8,
            None,
            Some("bone"),
            ContactSource::Near,
            Some(Vec3::new(1.0, 2.0, 3.0)),
            true,
            0.25
        ),
        "physics-contact: step=8 ref=none bone=\"bone\" source=near normal=(1.000000,-3.000000,2.000000) blocked=true impulse=0.250000"
    );
    assert_eq!(
        contact_line(9, None, None, ContactSource::Sweep, None, false, 0.0),
        "physics-contact: step=9 ref=none bone=none source=sweep normal=invalid blocked=false impulse=0.000000"
    );
    assert!(
        hinge_line(0, None, 0, None, None, None).contains("angle_deg=invalid axis=invalid")
    );
}

#[test]
fn hinge_uses_signed_twist_relative_to_noncoincident_rest_frames() {
    let parent = Quat::from_rotation_y(0.7);
    let frame_parent = Quat::from_rotation_z(0.3);
    let frame_child = Quat::from_rotation_y(-0.2);
    let rest_child =
        parent * frame_parent * Quat::from_rotation_x(0.4) * frame_child.conjugate();
    let angle = |child| {
        hinge_angle(parent, child, frame_parent, frame_child, parent, rest_child).unwrap()
    };
    assert!(angle(rest_child).abs() < 1e-4);
    for degrees in [-30.0_f32, 30.0] {
        let child = parent
            * frame_parent
            * Quat::from_rotation_x(0.4 + degrees.to_radians())
            * frame_child.conjugate();
        assert!((angle(child) - degrees).abs() < 1e-3);
        assert!((angle(-child) - degrees).abs() < 1e-3);
    }
    assert!(
        hinge_angle(
            parent,
            Quat::from_rotation_y(std::f32::consts::PI),
            Quat::IDENTITY,
            Quat::IDENTITY,
            Quat::IDENTITY,
            Quat::IDENTITY
        )
        .is_some()
    );
    assert!(
        hinge_angle(
            Quat::IDENTITY,
            Quat::from_xyzw(0.0, 1.0, 0.0, 0.0),
            Quat::IDENTITY,
            Quat::IDENTITY,
            Quat::IDENTITY,
            Quat::IDENTITY
        )
        .is_none()
    );
}
