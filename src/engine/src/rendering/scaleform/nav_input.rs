//! The input a menu's widgets react to, after the menu has mapped keys and the pointer into its
//! stage.

use egui::{Pos2, Vec2};

use super::hint_bar::HintKey;

/// Navigation input after key mapping; positions and deltas are in stage pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NavInput {
    Up,
    Down,
    PrevSubTab,
    NextSubTab,
    Hint(HintKey),
    /// A favourites-wheel slot key (`0..12`), pressed after the favourite key.
    Slot(u8),
    PointerMoved(Pos2),
    Clicked(Pos2),
    /// The left button went up; positioned at the last known pointer, even outside the window.
    Released(Pos2),
    /// The Scaleform wheel delta: [`crate::rendering::pipboy::input::WHEEL_DELTA_PER_LINE`] per
    /// wheel line, positive away from the user.
    Scrolled(f32),
    /// The pointer moved by `delta` while `button` was held.
    Dragged {
        delta: Vec2,
        button: PointerButton,
    },
    /// The button that drove a drag went up.
    DragEnded(PointerButton),
    /// The cursor left the window or the window lost focus: no pointer position, no drag.
    PointerLeft,
}

/// The mouse button that drives a drag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerButton {
    Primary,
    Secondary,
}
