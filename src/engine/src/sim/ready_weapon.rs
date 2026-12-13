//! The "Ready/Reload" control (`$ReadyWeapon`, R by default) as far as it concerns carrying a
//! weapon: a press draws a holstered weapon, a hold holsters a drawn one. A tap on a drawn weapon
//! reloads in the original; reloading is not simulated, so it does nothing here.

use crate::anim::actor::{ActorCommand, WeaponStance};

/// How long the control must be held on a drawn weapon to holster it. Assumption: the game data
/// holds no such setting and the original's value is not yet measured (vanilla capture trials
/// H1-H5 are pending); replace with the measured threshold.
pub(crate) const HOLSTER_HOLD_SECONDS: f32 = 0.5;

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
