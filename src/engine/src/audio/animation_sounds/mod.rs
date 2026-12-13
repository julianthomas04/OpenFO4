//! The sounds an animation plays: a `SoundPlay.<EditorId>` annotation names a sound descriptor by
//! its editor id, and the sound plays at the listener.
//!
//! A clip can name any descriptor, so `AnimationSounds` checks the files of a descriptor when it
//! is first played, not at startup. A name that cannot be played (it names no descriptor, or a
//! compound or looping one, or a file that cannot be read) is warned about once and silent from
//! then on; an animation's data must not stop the game.

#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::path::PathBuf;

use super::file_probe::{ProbeError, probe_sounds};
use super::sound_mix::SourcePlacement;
pub use super::sound_resolve::LayerPlay;
use super::sound_resolve::{SoundError, reachable_sounds, resolve_one_shot_placed};
use crate::assets::db::animation_sounds::AnimationSoundCatalog;
use crate::random::SplitMix64;

/// An animation sound belongs to the player's body: it has no direction and no distance.
const PLACEMENT: SourcePlacement = SourcePlacement::AtListener;

/// The tracing target of everything the animation sounds decide.
pub const LOG_TARGET: &str = "openfo4::audio::animation_sounds";

#[derive(Debug, thiserror::Error)]
pub enum AnimationSoundError {
    #[error("no sound descriptor has the editor id {0}")]
    UnknownName(String),
    #[error(transparent)]
    Resolve(#[from] SoundError),
    #[error(transparent)]
    Probe(#[from] ProbeError),
}

pub struct AnimationSounds {
    catalog: AnimationSoundCatalog,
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
            audio_dir,
            rng: SplitMix64::new(seed),
            missing_files: HashSet::new(),
            probed: HashSet::new(),
            silenced: HashSet::new(),
        }
    }

    /// The sound the descriptor with the editor id `name` plays; `None` when the name cannot be
    /// played (warned once per name) or every file of the descriptor is absent from the install.
    pub fn sound(&mut self, name: &str) -> Option<LayerPlay> {
        if self.silenced.contains(name) {
            return None;
        }
        match self.try_sound(name) {
            Ok(layer) => layer,
            Err(error) => {
                tracing::warn!(target: LOG_TARGET, "animation sound {name} is silent: {error}");
                self.silenced.insert(name.to_owned());
                None
            }
        }
    }

    fn try_sound(&mut self, name: &str) -> Result<Option<LayerPlay>, AnimationSoundError> {
        let key = self
            .catalog
            .by_editor_id
            .get(name)
            .ok_or_else(|| AnimationSoundError::UnknownName(name.to_owned()))?;
        if !self.probed.contains(key) {
            let sounds = reachable_sounds(&self.catalog.sounds, [key.as_str()])?;
            self.missing_files
                .extend(probe_sounds("animation sound", &sounds, &self.audio_dir)?);
            self.probed.insert(key.clone());
        }
        Ok(resolve_one_shot_placed(
            &self.catalog.sounds,
            key,
            &self.missing_files,
            PLACEMENT,
            &mut self.rng,
        )?)
    }
}
