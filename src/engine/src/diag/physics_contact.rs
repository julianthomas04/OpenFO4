use glam::{Quat, Vec3};

use crate::bethesda_space::{axes_from_engine, position_from_engine};

#[derive(Clone, Copy)]
pub(crate) enum ContactSource {
    Near,
    Sweep,
}

fn identity(value: Option<&str>) -> String {
    value.map_or_else(|| "none".to_owned(), |value| format!("{value:?}"))
}

fn direction(value: Option<Vec3>) -> String {
    match value.filter(|v| v.is_finite()) {
        Some(value) => {
            let v = axes_from_engine(value);
            format!("({:.6},{:.6},{:.6})", v.x, v.y, v.z)
        }
        None => "invalid".to_owned(),
    }
}

pub(crate) fn player_line(step: u64, feet: Vec3) -> String {
    let feet = position_from_engine(feet);
    format!(
        "physics-player: step={step} feet=({:.2},{:.2},{:.2})",
        feet.x, feet.y, feet.z
    )
}

pub(crate) fn hinge_line(
    step: u64,
    reference: Option<&str>,
    joint: usize,
    bone: Option<&str>,
    angle: Option<f32>,
    axis: Option<Vec3>,
) -> String {
    let reference = identity(reference);
    let bone = identity(bone);
    let angle = angle
        .filter(|a| a.is_finite())
        .map_or_else(|| "invalid".to_owned(), |a| format!("{a:+.3}"));
    let axis = direction(axis);
    format!(
        "physics-hinge: step={step} ref={reference} joint={joint} bone={bone} angle_deg={angle} axis={axis}"
    )
}

pub(crate) fn contact_line(
    step: u64,
    reference: Option<&str>,
    bone: Option<&str>,
    source: ContactSource,
    normal: Option<Vec3>,
    blocked: bool,
    impulse: f32,
) -> String {
    let reference = identity(reference);
    let bone = identity(bone);
    let source = match source {
        ContactSource::Near => "near",
        ContactSource::Sweep => "sweep",
    };
    let normal = direction(normal);
    format!(
        "physics-contact: step={step} ref={reference} bone={bone} source={source} normal={normal} blocked={blocked} impulse={impulse:.6}"
    )
}

pub(crate) fn wrap_degrees(degrees: f32) -> f32 {
    let wrapped = degrees.rem_euclid(360.0);
    if wrapped > 180.0 {
        wrapped - 360.0
    } else {
        wrapped
    }
}

fn twist(parent: Quat, child: Quat, frame_parent: Quat, frame_child: Quat) -> Option<f32> {
    let rotations = [parent, child, frame_parent, frame_child];
    if rotations
        .iter()
        .any(|q| !q.is_finite() || q.length_squared() < 1e-12)
    {
        return None;
    }
    let parent = parent.normalize() * frame_parent.normalize();
    let child = child.normalize() * frame_child.normalize();
    let relative = parent.conjugate() * child;
    if relative.x * relative.x + relative.w * relative.w < 1e-12 {
        return None;
    }
    Some(2.0 * relative.x.atan2(relative.w).to_degrees())
}

pub(crate) fn hinge_angle(
    parent: Quat,
    child: Quat,
    frame_parent: Quat,
    frame_child: Quat,
    rest_parent: Quat,
    rest_child: Quat,
) -> Option<f32> {
    let current = twist(parent, child, frame_parent, frame_child)?;
    let rest = twist(rest_parent, rest_child, frame_parent, frame_child)?;
    Some(wrap_degrees(current - rest))
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn wrap_uses_positive_180_boundary() {
        for (input, expected) in [
            (-180.0, 180.0),
            (180.0, 180.0),
            (181.0, -179.0),
            (-181.0, 179.0),
        ] {
            assert!((wrap_degrees(input) - expected).abs() < 1e-6);
        }
    }
}
