//! The player's own first-person presentation.

pub mod attachment;
pub mod body;
mod carried;
mod held_textures;
pub mod outfit;
pub mod player;
#[cfg(test)]
mod real_install;
#[cfg(test)]
pub(crate) mod test_eyes;
pub mod weapon;
