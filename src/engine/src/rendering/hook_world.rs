//! What the developer hooks wait for before they act on the world.

use crate::game_flow::GameFlow;
use crate::sim::SimWorld;

/// The world as a developer hook needs it: the player stands in it and a load has revealed it,
/// which happens only once the scripts are released.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct HookWorld {
    pub player_spawned: bool,
    pub revealed: bool,
}

impl HookWorld {
    pub(super) fn of(sim: &SimWorld, flow: &GameFlow) -> Self {
        Self {
            player_spawned: sim.player_eye().is_some(),
            revealed: flow.world_revealed(),
        }
    }

    pub(super) fn is_ready(self) -> bool {
        self.player_spawned && self.revealed
    }
}

#[cfg(test)]
pub(super) const READY: HookWorld = HookWorld {
    player_spawned: true,
    revealed: true,
};

#[cfg(test)]
pub(super) const SPAWNED_BEFORE_THE_REVEAL: HookWorld = HookWorld {
    player_spawned: true,
    revealed: false,
};
