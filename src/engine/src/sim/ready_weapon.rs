//! The "Ready/Reload" control (`$ReadyWeapon`, R by default) as far as it concerns carrying a
//! weapon: a press draws a holstered weapon, a hold holsters a drawn one. A tap on a drawn weapon
//! reloads in the original; reloading is not simulated, so it does nothing here.

use crate::anim::actor::{ActorCommand, WeaponStance};

/// How long the control must be held on a drawn weapon to holster it. Measured on the original:
/// holds of 0.40 s and less do nothing, holds of 0.45 s and more holster (capture
/// `game-harness_selfanim-weapon-motion-capture.md`, trials H, a 0.05 s grid), so the threshold
/// lies in (0.40, 0.45] and this is its first holding value.
pub(crate) const HOLSTER_HOLD_SECONDS: f32 = 0.45;

/// A press or release of the control, in the order they happened.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub(super) enum ReadyEdge {
    Pressed,
    Released,
}

#[derive(Copy, Clone, PartialEq, Debug, Default)]
pub(super) enum ReadyKey {
    #[default]
    Up,
    /// Down on a drawn weapon; `held` seconds so far.
    Holding { held: f32 },
    /// Down, and its effect is done or it has none.
    Spent,
}

impl ReadyKey {
    /// The key went down or up with the weapon in `stance`; a press on a holstered weapon draws it
    /// at once.
    pub fn edge(&mut self, edge: ReadyEdge, stance: WeaponStance) -> Option<ActorCommand> {
        match edge {
            ReadyEdge::Released => {
                *self = Self::Up;
                None
            }
            ReadyEdge::Pressed => {
                *self = Self::Spent;
                match stance {
                    WeaponStance::Holstered => Some(ActorCommand::Draw),
                    WeaponStance::Drawn => {
                        *self = Self::Holding { held: 0.0 };
                        None
                    }
                    WeaponStance::NoWeapon => None,
                }
            }
        }
    }

    /// `dt` seconds passed with the key as it is: holsters once the hold reaches the threshold.
    pub fn advance(&mut self, dt: f32, stance: WeaponStance) -> Option<ActorCommand> {
        let Self::Holding { held } = *self else {
            return None;
        };
        if stance != WeaponStance::Drawn {
            *self = Self::Spent;
            return None;
        }
        let held = held + dt;
        if held >= HOLSTER_HOLD_SECONDS {
            *self = Self::Spent;
            return Some(ActorCommand::Sheathe);
        }
        *self = Self::Holding { held };
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held_drawn_for(seconds: f32) -> Option<ActorCommand> {
        let mut key = ReadyKey::default();
        key.edge(ReadyEdge::Pressed, WeaponStance::Drawn);
        key.advance(seconds, WeaponStance::Drawn)
    }

    #[test]
    fn a_hold_of_0_40_seconds_on_a_drawn_weapon_does_nothing() {
        assert_eq!(held_drawn_for(0.40), None);
    }

    #[test]
    fn a_hold_of_0_45_seconds_on_a_drawn_weapon_holsters_it() {
        assert_eq!(held_drawn_for(0.45), Some(ActorCommand::Sheathe));
    }
}
