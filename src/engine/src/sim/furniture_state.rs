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
