//! An actor animated by its behavior graphs: locomotion signals and commands in, a pose and typed
//! animation events out ([`ActorAnimator`]). Independent of who the actor is; the first-person
//! player's graph family and assets are in [`first_person`].

mod animator;
mod bindings;
pub mod first_person;
mod furniture;
pub mod furniture_entry;
mod furniture_motion;
mod inputs;
mod loadout;
mod locomotion;
mod outputs;
mod swap;
#[cfg(test)]
pub(crate) mod tests;

pub use animator::{ActorAnimator, AnimatorAssets, AnimatorError};
pub use bindings::{
    AnnotationBindings, GraphBindings, LocomotionBindings, LookBindings, PipboyBindings,
    WeaponBindings,
};
pub use furniture::{EXIT_REQUEST_EVENT, FORCE_FIRST_PERSON, FurniturePhase, forces_first_person};
pub use inputs::{ActorCommand, LocomotionSignals};
#[cfg(test)]
pub(crate) use loadout::TRANSITION_TIMEOUT_SECONDS;
pub use outputs::{ActorEvent, FootMark, WeaponStance};
