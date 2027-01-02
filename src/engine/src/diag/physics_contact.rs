use glam::{Quat, Vec3};

use crate::bethesda_space::{axes_from_engine, position_from_engine};
use crate::diag::frame::wrap_degrees;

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
