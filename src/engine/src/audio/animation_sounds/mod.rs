//! The sounds an animation plays: a `SoundPlay.<EditorId>` annotation names a sound descriptor by
//! its editor id, and the sound plays like a footstep does: a compound descriptor plays its
//! children whose conditions hold (see `sound_resolve::resolve_layers`), the conditions answered
//! by a fresh world.
//!
//! A clip can name any descriptor, so `AnimationSounds` checks the files of a descriptor when it
//! is first played, not at startup. A name that cannot be played (it names no descriptor, or a
//! looping one, or a file that cannot be read) is warned about once and silent from
//! then on; an animation's data must not stop the game.

#[cfg(test)]
mod real_install;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::path::PathBuf;

use super::file_probe::{ProbeError, probe_sounds};
use super::sound_mix::SourcePlacement;
pub use super::sound_resolve::LayerPlay;
use super::sound_resolve::{LayersError, reachable_sounds, resolve_layers_placed};
use crate::assets::db::animation_sounds::AnimationSoundCatalog;
use crate::conditions::FreshWorldContext;
use crate::random::SplitMix64;

/// The animation is the player's own: its sounds have no direction and no distance, and a
/// positional (HRTF) output model, which has no speaker matrix, mixes for such a source.
const PLACEMENT: SourcePlacement = SourcePlacement::AtListener;

/// The tracing target of everything the animation sounds decide.
pub const LOG_TARGET: &str = "openfo4::audio::animation_sounds";

#[derive(Debug, thiserror::Error)]
pub enum AnimationSoundError {
    #[error("no sound descriptor has the editor id {0}")]
    UnknownName(String),
    #[error(transparent)]
    Resolve(#[from] LayersError),
    #[error(transparent)]
    Probe(#[from] ProbeError),
}

pub struct AnimationSounds {
    catalog: AnimationSoundCatalog,
    context: FreshWorldContext,
    audio_dir: PathBuf,
    rng: SplitMix64,
    missing_files: HashSet<String>,
    /// Descriptors whose files were probed.
    probed: HashSet<String>,
    /// Names that failed and were warned about.
    silenced: HashSet<String>,
}

impl AnimationSounds {
    /// `audio_dir` is where the converted sound files live.
    pub fn new(catalog: AnimationSoundCatalog, audio_dir: PathBuf, seed: u64) -> Self {
        Self {
            catalog,
            context: FreshWorldContext::new(0.0, []),
            audio_dir,
            rng: SplitMix64::new(seed),
            missing_files: HashSet::new(),
            probed: HashSet::new(),
            silenced: HashSet::new(),
        }
    }

    /// The layers the descriptor with the editor id `name` plays (editor ids are matched ignoring
    /// case, see `AnimationSoundCatalog`); empty when the name cannot be played (warned once per
    /// name) or every file of the descriptor is absent from the install.
    pub fn sound(&mut self, name: &str) -> Vec<LayerPlay> {
        if self.silenced.contains(name) {
            return Vec::new();
        }
        match self.try_sound(name) {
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

    fn try_sound(&mut self, name: &str) -> Result<Vec<LayerPlay>, AnimationSoundError> {
        let key = self
            .catalog
            .by_editor_id
            .get(&name.to_ascii_lowercase())
            .ok_or_else(|| AnimationSoundError::UnknownName(name.to_owned()))?;
        if !self.probed.contains(key) {
            let sounds = reachable_sounds(&self.catalog.sounds, [key.as_str()])
                .map_err(LayersError::from)?;
            self.missing_files
                .extend(probe_sounds("animation sound", &sounds, &self.audio_dir)?);
            self.probed.insert(key.clone());
        }
        Ok(resolve_layers_placed(
            &self.catalog.sounds,
            &self.context,
            key,
            &self.missing_files,
            PLACEMENT,
            &mut self.rng,
        )?)
    }
}
