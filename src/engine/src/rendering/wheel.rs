//! The mouse wheel as every list and menu of the game reads it: its travel in wheel lines and the
//! selection step of whole lines.

use winit::event::MouseScrollDelta;

/// How many pixels of a touchpad scroll count as one wheel line. Assumption, unmeasured: a
/// touchpad was not tried in the original.
const PIXELS_PER_LINE: f32 = 40.0;

/// The wheel's travel in lines, positive away from the user.
pub fn wheel_lines(delta: MouseScrollDelta) -> f32 {
    match delta {
        MouseScrollDelta::LineDelta(_, lines) => lines,
        MouseScrollDelta::PixelDelta(pixels) => pixels.y as f32 / PIXELS_PER_LINE,
    }
}

/// How many rows `lines` whole wheel lines (positive away from the user) move a list's
/// selection down. Measured in the original for the quick-loot list, job `cl_quick`: one stack
/// per notch, a notch towards the user moving down. Assumption, unmeasured, pending vanilla
/// capture: the transfer screen's lists move the same way.
pub fn selection_step(lines: i32) -> i32 {
    lines.saturating_neg()
}

#[cfg(test)]
mod tests {
    use winit::dpi::PhysicalPosition;

    use super::*;

    #[test]
    fn wheel_lines_pass_through_and_pixels_become_lines() {
        assert!((wheel_lines(MouseScrollDelta::LineDelta(0.0, 2.0)) - 2.0).abs() < 1e-6);
        let pixels = MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, -80.0));
        assert!((wheel_lines(pixels) + 2.0).abs() < 1e-6);
    }

    #[test]
    fn the_wheel_away_from_the_user_moves_towards_the_first_row() {
        assert_eq!(selection_step(1), -1);
        assert_eq!(selection_step(-3), 3);
    }
}
