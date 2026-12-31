//! The furniture the player is in, as the scripts' natives (`Actor.GetSitState`,
//! `ObjectReference.IsFurnitureInUse`) read it.

/// Where the player is in a furniture interaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FurniturePhase {
    /// Moving into the furniture and playing its entry.
    Entering,
    /// In the furniture.
    Seated,
    /// Playing the exit, not yet free of the furniture.
    Leaving,
}

/// The furniture the player occupies: the key of its reference and the phase of the interaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerFurniture {
    pub reference: String,
    pub phase: FurniturePhase,
}

/// Whether the player occupies a furniture reference, changed only by the sim's furniture commands.
#[derive(Debug, Default)]
pub(super) struct FurnitureOccupancy(Option<PlayerFurniture>);

impl FurnitureOccupancy {
    pub(super) fn current(&self) -> Option<PlayerFurniture> {
        self.0.clone()
    }

    /// The player sits in `reference`; refused with a warning while they occupy furniture. True
    /// when they sat.
    pub(super) fn sit(&mut self, reference: String) -> bool {
        if let Some(occupied) = &self.0 {
            tracing::warn!(
                "sim: sitting in furniture {reference} refused: the player is in furniture {}",
                occupied.reference
            );
            return false;
        }
        self.0 = Some(PlayerFurniture {
            reference,
            phase: FurniturePhase::Seated,
        });
        true
    }

    /// The reference the player occupies, in any phase.
    pub(super) fn reference(&self) -> Option<&str> {
        self.0.as_ref().map(|occupied| occupied.reference.as_str())
    }

    /// The seated player starts to leave; refused with a warning in any other phase.
    pub(super) fn begin_exit(&mut self) {
        match &mut self.0 {
            Some(occupied) if occupied.phase == FurniturePhase::Seated => {
                occupied.phase = FurniturePhase::Leaving;
            }
            Some(occupied) => tracing::warn!(
                "sim: the furniture exit refused: the player is {:?} furniture {}",
                occupied.phase,
                occupied.reference
            ),
            None => {
                tracing::warn!("sim: the furniture exit refused: the player is in no furniture");
            }
        }
    }

    /// The player is free of the furniture they occupied; a warning when they occupied none.
    pub(super) fn leave(&mut self) {
        if self.0.take().is_none() {
            tracing::warn!("sim: leaving furniture refused: the player is in no furniture");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::test_support::SharedBuffer;
    use crate::sim::{EyeHeights, PlayerMovement, SimCommand, SimWorld, WorldClock};

    const POD: &str = "04A011:Fallout4.esm";
    const OTHER: &str = "0FCAEE:Fallout4.esm";

    fn warnings_of(run: impl FnOnce()) -> Vec<String> {
        let log = SharedBuffer::default();
        let guard = log.capture("warn");
        run();
        drop(guard);
        log.drain()
            .lines()
            .filter(|line| line.contains("WARN"))
            .map(str::to_owned)
            .collect()
    }

    fn seated_in(reference: &str) -> PlayerFurniture {
        PlayerFurniture {
            reference: reference.to_owned(),
            phase: FurniturePhase::Seated,
        }
    }

    fn sim() -> SimWorld {
        SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        )
    }

    #[test]
    fn the_sim_holds_no_furniture_until_the_player_sits_and_none_after_leaving() {
        let mut sim = sim();
        assert_eq!(sim.player_furniture(), None);

        sim.apply(SimCommand::SitInFurniture {
            reference: POD.to_owned(),
        });
        let seated = sim.player_furniture();
        sim.apply(SimCommand::LeaveFurniture);

        assert_eq!(seated, Some(seated_in(POD)));
        assert_eq!(sim.player_furniture(), None);
    }

    #[test]
    fn sitting_while_seated_keeps_the_first_furniture_and_warns_naming_both() {
        let mut occupancy = FurnitureOccupancy::default();
        assert!(occupancy.sit(POD.to_owned()));

        let warnings = warnings_of(|| assert!(!occupancy.sit(OTHER.to_owned())));

        assert_eq!(occupancy.current(), Some(seated_in(POD)));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].ends_with(&format!(
                "sim: sitting in furniture {OTHER} refused: the player is in furniture {POD}"
            )),
            "{warnings:?}"
        );
    }

    #[test]
    fn the_exit_moves_the_seated_player_to_leaving_in_the_same_furniture() {
        let mut sim = sim();
        sim.apply(SimCommand::SitInFurniture {
            reference: POD.to_owned(),
        });

        sim.apply(SimCommand::BeginFurnitureExit);

        assert_eq!(
            sim.player_furniture(),
            Some(PlayerFurniture {
                reference: POD.to_owned(),
                phase: FurniturePhase::Leaving,
            })
        );
    }

    #[test]
    fn an_exit_while_leaving_or_without_furniture_changes_nothing_and_warns() {
        let mut occupancy = FurnitureOccupancy::default();
        let without = warnings_of(|| occupancy.begin_exit());
        assert!(occupancy.sit(POD.to_owned()));
        occupancy.begin_exit();
        let leaving = occupancy.current();

        let again = warnings_of(|| occupancy.begin_exit());

        assert_eq!(occupancy.current(), leaving);
        assert_eq!(without.len(), 1, "{without:?}");
        assert!(
            without[0].ends_with("sim: the furniture exit refused: the player is in no furniture"),
            "{without:?}"
        );
        assert_eq!(again.len(), 1, "{again:?}");
        assert!(
            again[0].ends_with(&format!(
                "sim: the furniture exit refused: the player is Leaving furniture {POD}"
            )),
            "{again:?}"
        );
    }

    #[test]
    fn leaving_without_furniture_changes_nothing_and_warns() {
        let mut occupancy = FurnitureOccupancy::default();

        let warnings = warnings_of(|| occupancy.leave());

        assert_eq!(occupancy.current(), None);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].ends_with("sim: leaving furniture refused: the player is in no furniture"),
            "{warnings:?}"
        );
    }
}
