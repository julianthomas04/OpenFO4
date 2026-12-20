//! Scenes: the runner of the Dialogue, Timer and Start Scene actions of the quests' scenes. Plain
//! data over the scene catalog; the script side reaches it through the `SimWorld` methods in
//! `world.rs`, carries out the stages and fragments it reports and lends it the line port.

mod dialogue;
pub mod lines;
mod runner;
#[cfg(test)]
mod tests;
mod world;

pub use lines::{
    LinePlayer, LineSource, SoundWaitEnd, SoundWaitToken, UnwiredLines, VoiceLineRequest,
};
pub use runner::{PhaseEdge, SceneError, SceneRunner, SceneStep};
pub use world::{SceneActor, SceneWorld, StepFollowUp};
