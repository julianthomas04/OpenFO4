//! Sound records played once at the listener, without direction or distance: the one path every
//! non-positional one-shot takes (an item picked up or put down, a container opening, a menu's
//! sounds). Startup probes the files the descriptors can reach and rehearses each descriptor once,
//! so unusable data fails there and never mid-game. A source file the game never shipped is absent
//! from the install; it is logged once and left out, and a sound left with no file is silent.

use std::collections::HashSet;
use std::path::Path;

use super::file_probe::{ProbeError, probe_sounds};
use super::sound_mix::SourcePlacement;
use super::sound_resolve::{LayerPlay, SoundError, reachable_sounds, resolve_one_shot_placed};
use crate::assets::db::sound_catalog::SoundCatalog;
use crate::random::SplitMix64;

/// The sound plays at the listener: no direction, no distance.
const PLACEMENT: SourcePlacement = SourcePlacement::AtListener;

/// A compound, looping or output-model-less descriptor surfaces as `Resolve(SoundError::..)`
/// (`UnsupportedDescriptor`, `Looping`, `NoOutputModel`); looping is `sound_mix::is_looping`
/// (`looping_flags` 1 and 2 are not looping).
#[derive(Debug, thiserror::Error)]
pub enum OneShotSoundError {
    #[error(transparent)]
    Resolve(#[from] SoundError),
    #[error(transparent)]
    Probe(#[from] ProbeError),
}

/// The descriptors of a catalog, ready to play once each.
pub struct OneShotSounds {
    sounds: SoundCatalog,
    rng: SplitMix64,
    missing_files: HashSet<String>,
}

impl OneShotSounds {
    /// Probes every file the descriptors `roots` of `sounds` can reach, logging absent ones as
    /// `label`, and rehearses each root once.
    pub fn new(
        sounds: SoundCatalog,
        roots: &[&str],
        label: &str,
        audio_dir: &Path,
        seed: u64,
    ) -> Result<Self, OneShotSoundError> {
        let reachable = reachable_sounds(&sounds, roots.iter().copied())?;
        let missing_files = probe_sounds(label, &reachable, audio_dir)?;
        let mut rng = SplitMix64::new(seed);
        for root in roots {
            resolve_one_shot_placed(&sounds, root, &missing_files, PLACEMENT, &mut rng)?;
        }
        Ok(Self {
            sounds,
            rng,
            missing_files,
        })
    }

    /// What the descriptor `key` plays this time; `None` when every file of it is absent.
    pub fn layer(&mut self, key: &str) -> Result<Option<LayerPlay>, SoundError> {
        resolve_one_shot_placed(
            &self.sounds,
            key,
            &self.missing_files,
            PLACEMENT,
            &mut self.rng,
        )
    }
}
