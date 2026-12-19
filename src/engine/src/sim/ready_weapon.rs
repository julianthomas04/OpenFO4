//! The "Ready/Reload" control (`$ReadyWeapon`, R by default) as far as it concerns carrying a
//! weapon: a hold holsters a drawn one, and a tap draws a holstered one when the key is released.
//! A tap on a drawn weapon reloads in the original; reloading is not simulated, so it does
//! nothing here.

use crate::anim::actor::{ActorCommand, WeaponStance};

/// How long the control must be held to act on the weapon. Measured on the original, holsters:
/// holds of 0.40 s and less do nothing, holds of 0.45 s and more holster (capture
/// `game-harness_selfanim-weapon-motion-capture.md`, trials H, a 0.05 s grid), so the threshold
/// lies in (0.40, 0.45] and this is its first holding value. A press of a holstered weapon is a
/// tap below it: the original draws on the release (0.05 s and 0.15 s taps, -0.03 s after it).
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
    /// Down on a weapon in `stance`, below the threshold; `held` seconds so far.
    Holding { held: f32, stance: WeaponStance },
    /// Down, and its effect is done or it has none.
    Spent,
}

impl ReadyKey {
    /// The key went down or up with the weapon in `stance`; a release below the threshold draws a
    /// weapon that was holstered at the press and still is.
    pub fn edge(&mut self, edge: ReadyEdge, stance: WeaponStance) -> Option<ActorCommand> {
        match edge {
            ReadyEdge::Released => {
                let tapped_holstered = matches!(
                    *self,
                    Self::Holding {
                        stance: WeaponStance::Holstered,
                        ..
                    }
                ) && stance == WeaponStance::Holstered;
                *self = Self::Up;
                tapped_holstered.then_some(ActorCommand::Draw)
            }
            ReadyEdge::Pressed => {
                *self = match stance {
                    WeaponStance::NoWeapon => Self::Spent,
                    WeaponStance::Drawn | WeaponStance::Holstered => {
                        Self::Holding { held: 0.0, stance }
                    }
                };
                None
            }
        }
    }

    /// `dt` seconds passed with the key as it is: once the hold reaches the threshold, it holsters
    /// a weapon that was drawn at the press and draws one that was holstered.
    pub fn advance(&mut self, dt: f32, stance: WeaponStance) -> Option<ActorCommand> {
        let Self::Holding {
            held,
            stance: pressed_on,
        } = *self
        else {
            return None;
        };
        if stance != pressed_on {
            *self = Self::Spent;
            return None;
        }
        let held = held + dt;
        if held < HOLSTER_HOLD_SECONDS {
            *self = Self::Holding {
                held,
                stance: pressed_on,
            };
            return None;
        }
        *self = Self::Spent;
        match pressed_on {
            WeaponStance::Drawn => Some(ActorCommand::Sheathe),
            WeaponStance::Holstered => Some(ActorCommand::Draw),
            WeaponStance::NoWeapon => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held_for(seconds: f32, stance: WeaponStance) -> Option<ActorCommand> {
        let mut key = ReadyKey::default();
        key.edge(ReadyEdge::Pressed, stance);
        key.advance(seconds, stance)
    }

    fn tapped(seconds: f32, stance: WeaponStance) -> (Option<ActorCommand>, Option<ActorCommand>) {
        let mut key = ReadyKey::default();
        let at_press = key.edge(ReadyEdge::Pressed, stance);
        let while_down = key.advance(seconds, stance);
        let at_release = key.edge(ReadyEdge::Released, stance);
        assert_eq!(at_press, None, "the press never acts");
        (while_down, at_release)
    }

    #[test]
    fn a_hold_of_0_40_seconds_on_a_drawn_weapon_does_nothing() {
        assert_eq!(held_for(0.40, WeaponStance::Drawn), None);
    }

    #[test]
    fn a_hold_of_0_45_seconds_on_a_drawn_weapon_holsters_it() {
        assert_eq!(
            held_for(0.45, WeaponStance::Drawn),
            Some(ActorCommand::Sheathe)
        );
    }

    #[test]
    fn a_tap_on_a_holstered_weapon_draws_it_at_the_release_and_not_before() {
        assert_eq!(
            tapped(0.15, WeaponStance::Holstered),
            (None, Some(ActorCommand::Draw))
        );
    }

    #[test]
    fn a_press_and_release_within_one_step_on_a_holstered_weapon_draws_it() {
        let mut key = ReadyKey::default();
        key.edge(ReadyEdge::Pressed, WeaponStance::Holstered);
        assert_eq!(
            key.edge(ReadyEdge::Released, WeaponStance::Holstered),
            Some(ActorCommand::Draw)
        );
    }

    #[test]
    fn a_hold_on_a_holstered_weapon_draws_it_at_the_threshold_and_not_again_at_the_release() {
        let mut key = ReadyKey::default();
        key.edge(ReadyEdge::Pressed, WeaponStance::Holstered);
        assert_eq!(key.advance(0.40, WeaponStance::Holstered), None);
        assert_eq!(
            key.advance(0.05, WeaponStance::Holstered),
            Some(ActorCommand::Draw)
        );
        assert_eq!(key.advance(1.0, WeaponStance::Drawn), None);
        assert_eq!(key.edge(ReadyEdge::Released, WeaponStance::Drawn), None);
    }

    #[test]
    fn a_hold_on_a_drawn_weapon_holsters_at_the_threshold_and_nothing_follows_the_release() {
        let mut key = ReadyKey::default();
        key.edge(ReadyEdge::Pressed, WeaponStance::Drawn);
        assert_eq!(
            key.advance(HOLSTER_HOLD_SECONDS, WeaponStance::Drawn),
            Some(ActorCommand::Sheathe)
        );
        assert_eq!(key.edge(ReadyEdge::Released, WeaponStance::Holstered), None);
    }

    #[test]
    fn a_tap_on_a_drawn_weapon_does_nothing() {
        assert_eq!(tapped(0.15, WeaponStance::Drawn), (None, None));
    }

    #[test]
    fn a_release_of_a_press_that_began_on_a_drawn_weapon_does_not_draw_after_a_holster() {
        let mut key = ReadyKey::default();
        key.edge(ReadyEdge::Pressed, WeaponStance::Drawn);
        key.advance(0.1, WeaponStance::Holstered);
        assert_eq!(key.edge(ReadyEdge::Released, WeaponStance::Holstered), None);
    }

    #[test]
    fn a_press_without_a_weapon_does_nothing() {
        assert_eq!(tapped(0.15, WeaponStance::NoWeapon), (None, None));
        assert_eq!(held_for(1.0, WeaponStance::NoWeapon), None);
    }

    #[test]
    fn a_release_without_a_press_does_nothing() {
        let mut key = ReadyKey::default();
        assert_eq!(key.edge(ReadyEdge::Released, WeaponStance::Holstered), None);
    }
}
