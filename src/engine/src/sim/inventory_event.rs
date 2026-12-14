//! What happened to the player's inventory through the world, for the sound and the HUD message.

use super::inventory::InventoryError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InventoryEvent {
    Added {
        form_key: String,
        count: u32,
    },
    Dropped {
        form_key: String,
        count: u32,
    },
    /// Units a take all moved out of a container that has its own take-all sound, which stands
    /// for their pick-up sounds.
    TakenAll {
        form_key: String,
        count: u32,
    },
    /// Units the player put into a container; they never enter the world.
    Stored {
        form_key: String,
        count: u32,
    },
}

/// Why units could not join the inventory.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ItemGrantError {
    #[error("item {form_key} has no catalog entry")]
    UnknownItem { form_key: String },
    #[error(transparent)]
    Inventory(#[from] InventoryError),
    #[error("{count} caps would overflow the {held} held")]
    CapsOverflow { held: u32, count: u32 },
}
