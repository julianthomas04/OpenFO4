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

/// The furniture the player occupies and, once they asked to leave it, the view direction the
/// exit's root motion is turned onto.
///
/// `exit_heading` is `Some` if and only if `furniture.phase` is `Leaving`: `begin_exit` writes
/// both in one accepted step, `sit` builds a record in `Seated`, and `leave` drops the record
/// with whatever it holds.
#[derive(Debug)]
struct Occupied {
    furniture: PlayerFurniture,
    exit_heading: Option<f32>,
}

/// Whether the player occupies a furniture reference, changed only by the sim's furniture commands.
#[derive(Debug, Default)]
pub(super) struct FurnitureOccupancy(Option<Occupied>);

impl FurnitureOccupancy {
    pub(super) fn current(&self) -> Option<PlayerFurniture> {
        self.0.as_ref().map(|occupied| occupied.furniture.clone())
    }

    /// The player sits in `reference`; refused with a warning while they occupy furniture. True
    /// when they sat.
    pub(super) fn sit(&mut self, reference: String) -> bool {
        if let Some(occupied) = &self.0 {
            tracing::warn!(
                "sim: sitting in furniture {reference} refused: the player is in furniture {}",
                occupied.furniture.reference
            );
            return false;
        }
        self.0 = Some(Occupied {
            furniture: PlayerFurniture {
                reference,
                phase: FurniturePhase::Seated,
            },
            exit_heading: None,
        });
        true
    }

    /// The reference the player occupies, in any phase.
    pub(super) fn reference(&self) -> Option<&str> {
        self.0
            .as_ref()
            .map(|occupied| occupied.furniture.reference.as_str())
    }

    /// The seated player starts to leave with the view looking along `heading`, which the exit's
    /// root motion keeps to until the player is free; refused with a warning in any other phase.
    pub(super) fn begin_exit(&mut self, heading: f32) {
        match &mut self.0 {
            Some(occupied) if occupied.furniture.phase == FurniturePhase::Seated => {
                occupied.furniture.phase = FurniturePhase::Leaving;
                occupied.exit_heading = Some(heading);
            }
            Some(occupied) => tracing::warn!(
                "sim: the furniture exit refused: the player is {:?} furniture {}",
                occupied.furniture.phase,
                occupied.furniture.reference
            ),
            None => {
                tracing::warn!("sim: the furniture exit refused: the player is in no furniture");
            }
        }
    }

    /// The direction a root motion table is turned onto: the one the exit started with while the
    /// player leaves, the `live` view otherwise.
    pub(super) fn table_heading(&self, live: f32) -> f32 {
        let held = self.0.as_ref().and_then(|occupied| {
            debug_assert_eq!(
                occupied.exit_heading.is_some(),
                occupied.furniture.phase == FurniturePhase::Leaving
            );
            occupied.exit_heading
        });
        held.unwrap_or(live)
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
    /// Three distinct view directions, so that no assertion can hold by two of them being equal.
    const LIVE: f32 = 3.0;
    const HEADING: f32 = 2.0;
    const OTHER_HEADING: f32 = 1.0;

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
    fn the_player_is_in_furniture_through_the_exit_and_not_after_the_leave() {
        let mut sim = sim();
        sim.apply(SimCommand::SitInFurniture {
            reference: POD.to_owned(),
        });
        sim.apply(SimCommand::BeginFurnitureExit);

        let leaving = sim.player_furniture();
        sim.apply(SimCommand::LeaveFurniture);

        assert!(leaving.is_some());
        assert_eq!(
            leaving,
            Some(PlayerFurniture {
                reference: POD.to_owned(),
                phase: FurniturePhase::Leaving,
            })
        );
        assert_eq!(sim.player_furniture(), None);
    }

    #[test]
    fn an_exit_while_leaving_or_without_furniture_changes_nothing_and_warns() {
        let mut occupancy = FurnitureOccupancy::default();
        let without = warnings_of(|| occupancy.begin_exit(HEADING));
        assert!(occupancy.sit(POD.to_owned()));
        occupancy.begin_exit(HEADING);
        let leaving = occupancy.current();

        let again = warnings_of(|| occupancy.begin_exit(OTHER_HEADING));

        assert_eq!(occupancy.current(), leaving);
        assert_eq!(occupancy.table_heading(LIVE), HEADING);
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

    fn leaving_in(reference: &str) -> PlayerFurniture {
        PlayerFurniture {
            reference: reference.to_owned(),
            phase: FurniturePhase::Leaving,
        }
    }

    #[test]
    fn the_table_heading_is_the_live_view_until_an_exit_is_accepted_and_the_requests_after() {
        let mut occupancy = FurnitureOccupancy::default();
        assert_eq!(occupancy.table_heading(LIVE), LIVE);
        assert!(occupancy.sit(POD.to_owned()));
        assert_eq!(occupancy.table_heading(LIVE), LIVE);

        occupancy.begin_exit(HEADING);

        assert_eq!(occupancy.table_heading(LIVE), HEADING);
    }

    #[test]
    fn a_refused_sit_during_the_exit_keeps_the_heading_and_the_phase_of_the_exit() {
        let mut occupancy = FurnitureOccupancy::default();
        assert!(occupancy.sit(POD.to_owned()));
        occupancy.begin_exit(HEADING);

        let warnings = warnings_of(|| assert!(!occupancy.sit(OTHER.to_owned())));

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(occupancy.current(), Some(leaving_in(POD)));
        assert_eq!(occupancy.table_heading(LIVE), HEADING);
    }

    #[test]
    fn a_new_stay_after_the_leave_holds_no_exit_heading() {
        let mut occupancy = FurnitureOccupancy::default();
        assert!(occupancy.sit(POD.to_owned()));
        occupancy.begin_exit(HEADING);
        occupancy.leave();

        assert!(occupancy.sit(POD.to_owned()));

        assert_eq!(occupancy.table_heading(LIVE), LIVE);
    }

    #[test]
    fn the_occupancy_reads_hold_through_the_exit_and_end_at_the_leave() {
        let mut occupancy = FurnitureOccupancy::default();
        assert!(occupancy.sit(POD.to_owned()));
        assert_eq!(occupancy.reference(), Some(POD));

        occupancy.begin_exit(HEADING);

        assert_eq!(occupancy.reference(), Some(POD));
        assert_eq!(occupancy.current(), Some(leaving_in(POD)));
        assert_eq!(occupancy.table_heading(LIVE), HEADING);

        occupancy.leave();

        assert_eq!(occupancy.reference(), None);
        assert_eq!(occupancy.current(), None);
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
