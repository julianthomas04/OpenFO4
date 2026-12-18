//! The player controls an `InputEnableLayer` can switch off, and sets of them.

/// One control of the player, as the functions of `InputEnableLayer` name them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlayerControl {
    Movement,
    Fighting,
    CamSwitch,
    Looking,
    Sneaking,
    Menu,
    Activate,
    JournalTabs,
    Vats,
    Favorites,
    Running,
    Jumping,
    Sprinting,
    ZKey,
    FastTravel,
}

impl PlayerControl {
    pub const ALL: [Self; 15] = [
        Self::Movement,
        Self::Fighting,
        Self::CamSwitch,
        Self::Looking,
        Self::Sneaking,
        Self::Menu,
        Self::Activate,
        Self::JournalTabs,
        Self::Vats,
        Self::Favorites,
        Self::Running,
        Self::Jumping,
        Self::Sprinting,
        Self::ZKey,
        Self::FastTravel,
    ];

    const fn bit(self) -> u16 {
        1 << self as u16
    }
}

/// A set of player controls.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ControlSet(u16);

impl ControlSet {
    pub const NONE: Self = Self(0);

    pub fn of(controls: impl IntoIterator<Item = PlayerControl>) -> Self {
        controls.into_iter().fold(Self::NONE, Self::with)
    }

    #[must_use]
    pub const fn with(self, control: PlayerControl) -> Self {
        Self(self.0 | control.bit())
    }

    #[must_use]
    pub const fn without(self, control: PlayerControl) -> Self {
        Self(self.0 & !control.bit())
    }

    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[must_use]
    pub const fn minus(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    pub const fn contains(self, control: PlayerControl) -> bool {
        self.0 & control.bit() != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn iter(self) -> impl Iterator<Item = PlayerControl> {
        PlayerControl::ALL
            .into_iter()
            .filter(move |&control| self.contains(control))
    }
}

#[cfg(test)]
mod tests {
    use super::{ControlSet, PlayerControl};

    #[test]
    fn every_control_has_a_bit_of_its_own() {
        let all = ControlSet::of(PlayerControl::ALL);

        assert_eq!(all.iter().count(), PlayerControl::ALL.len());
        for control in PlayerControl::ALL {
            let only = ControlSet::NONE.with(control);
            assert_eq!(only.iter().collect::<Vec<_>>(), [control]);
            assert!(only.without(control).is_empty());
        }
    }

    #[test]
    fn union_and_minus_work_per_control() {
        let moving = ControlSet::of([PlayerControl::Movement, PlayerControl::Looking]);
        let looking = ControlSet::NONE.with(PlayerControl::Looking);

        assert_eq!(
            moving.minus(looking),
            ControlSet::NONE.with(PlayerControl::Movement)
        );
        assert_eq!(moving.union(looking), moving);
    }
}
