//! The sounds an animation plays: a `SoundPlay.<EditorId>` annotation names a sound descriptor by
//! its editor id, and the sound plays like a footstep does: a compound descriptor plays its
//! children whose conditions hold (see `sound_resolve::resolve_layers`), the conditions answered
//! by a fresh world.
//!
//! A clip can name any descriptor, so the `LazySoundResolver` that `AnimationSounds` asks checks
//! the files of a descriptor when it is first played, not at startup. A name that cannot be played
//! (it names no descriptor, or a looping one, or a file that cannot be read) is warned about once
//! and silent from then on; an animation's data must not stop the game.

#[cfg(test)]
mod real_install;
#[cfg(test)]
mod tests;

use std::collections::HashSet;

use super::lazy_resolver::LazySoundResolver;
pub use super::lazy_resolver::SoundResolveError as AnimationSoundError;
use super::sound_mix::SourcePlacement;
pub use super::sound_resolve::LayerPlay;

/// The animation is the player's own: its sounds have no direction and no distance, and a
/// positional (HRTF) output model, which has no speaker matrix, mixes for such a source.
const PLACEMENT: SourcePlacement = SourcePlacement::AtListener;

/// The tracing target of everything the animation sounds decide.
pub const LOG_TARGET: &str = "openfo4::audio::animation_sounds";

#[derive(Default)]
pub struct AnimationSounds {
    /// Names that failed and were warned about.
    silenced: HashSet<String>,
}

impl AnimationSounds {
    /// The layers the descriptor with the editor id `name` plays (editor ids are matched ignoring
    /// case, see `AnimationSoundCatalog`); empty when the name cannot be played (warned once per
    /// name) or every file of the descriptor is absent from the install.
    pub fn sound(&mut self, resolver: &mut LazySoundResolver, name: &str) -> Vec<LayerPlay> {
        if self.silenced.contains(name) {
            return Vec::new();
        }
        match Self::try_sound(resolver, name) {
            Ok(layers) => {
                tracing::debug!(
                    target: LOG_TARGET,
                    "animation sound {name} plays {} (at the listener, sfx bus)",
                    layers
                        .iter()
                        .map(|layer| format!(
                            "{} at {:.1} dB, rate {:.2}",
                            layer.file_key, layer.mix.gain_db, layer.mix.playback_rate
                        ))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                layers
            }
            Err(error) => {
                tracing::warn!(target: LOG_TARGET, "animation sound {name} is silent: {error}");
                self.silenced.insert(name.to_owned());
                Vec::new()
            }
        }
    }

    pub(super) fn try_sound(
        resolver: &mut LazySoundResolver,
        name: &str,
    ) -> Result<Vec<LayerPlay>, AnimationSoundError> {
        resolver.layers_of_name(name, PLACEMENT)
    }
}
