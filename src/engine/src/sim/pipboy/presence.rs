//! Where the Pip-Boy is: down at the player's side, raised to the face, or on its way.

/// Where the Pip-Boy is. The world pauses while the Pip-Boy is open, from the accepted open on,
/// whatever the arm's progress; the arm, camera and menu keep running meanwhile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PipBoyPresence {
    #[default]
    Down,
    Raising,
    Up,
    Lowering,
}

impl PipBoyPresence {
    /// The presence once the arm was told to open (`true`) or to close the Pip-Boy.
    #[must_use]
    pub fn commanded(self, open: bool) -> Self {
        match (self, open) {
            (Self::Up, true) => Self::Up,
            (_, true) => Self::Raising,
            (Self::Down, false) => Self::Down,
            (_, false) => Self::Lowering,
        }
    }

    /// The presence once the arm reports the Pip-Boy raised; only a raise in progress ends.
    #[must_use]
    pub fn raised(self) -> Self {
        if self == Self::Raising {
            Self::Up
        } else {
            self
        }
    }

    /// The presence once the arm reports the Pip-Boy lowered; only a lowering in progress ends.
    #[must_use]
    pub fn lowered(self) -> Self {
        if self == Self::Lowering {
            Self::Down
        } else {
            self
        }
    }

    pub fn is_down(self) -> bool {
        self == Self::Down
    }

    /// Whether the arm is raising or lowering the Pip-Boy. Vanilla ignores an open or close tap
    /// meanwhile (capture `game-harness_selfanim-pipboy-timing-capture.md`: a second Tab 0.25 s
    /// into the raise and a Tab 0.15 s and 0.3 s into the lower had no effect). Those taps lay
    /// wholly inside the motion. The engine acts on the release of Tab and asks here at the
    /// release, so a Tab pressed during the motion and released after it ends acts; what vanilla
    /// does with such a press is unmeasured.
    pub fn is_moving(self) -> bool {
        matches!(self, Self::Raising | Self::Lowering)
    }
}

#[cfg(test)]
mod tests {
    use super::PipBoyPresence::{Down, Lowering, Raising, Up};

    #[test]
    fn opening_raises_from_anywhere_but_up_and_closing_lowers_from_anywhere_but_down() {
        assert_eq!(Down.commanded(true), Raising);
        assert_eq!(Lowering.commanded(true), Raising);
        assert_eq!(Raising.commanded(true), Raising);
        assert_eq!(Up.commanded(true), Up);
        assert_eq!(Up.commanded(false), Lowering);
        assert_eq!(Raising.commanded(false), Lowering);
        assert_eq!(Lowering.commanded(false), Lowering);
        assert_eq!(Down.commanded(false), Down);
    }

    #[test]
    fn only_a_raise_or_lowering_in_progress_is_moving() {
        assert!(Raising.is_moving());
        assert!(Lowering.is_moving());
        assert!(!Up.is_moving());
        assert!(!Down.is_moving());
    }

    #[test]
    fn only_the_movement_in_progress_ends_on_the_arms_report() {
        assert_eq!(Raising.raised(), Up);
        assert_eq!(Lowering.raised(), Lowering, "a late raise after a close");
        assert_eq!(Lowering.lowered(), Down);
        assert_eq!(Raising.lowered(), Raising, "a late lowering after a reopen");
        for settled in [Down, Up] {
            assert_eq!(settled.raised(), settled);
            assert_eq!(settled.lowered(), settled);
        }
    }
}
