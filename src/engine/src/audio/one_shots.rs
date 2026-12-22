//! Sound records played once at the listener, without direction or distance: the one path every
//! non-positional one-shot takes (an item picked up or put down, a container opening, a menu's
//! sounds). Startup probes the files the descriptors can reach and rehearses each descriptor once,
//! so unusable data fails there and never mid-game. A source file the game never shipped is absent
//! from the install; it is logged once and left out, and a sound left with no file is silent.

use std::collections::HashSet;
use std::path::Path;

use super::file_probe::{ProbeError, SoundFiles, SoundProbeError, probe_sounds, require_directory};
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
    Probe(#[from] SoundProbeError),
}

/// The descriptors of a catalog, ready to play once each.
pub struct OneShotSounds {
    sounds: SoundCatalog,
    rng: SplitMix64,
    files: SoundFiles,
    /// Roots [`Self::each`] left out because they could not be used; they play nothing.
    left_out: HashSet<String>,
}

/// A root sound record and the label its absent files are logged with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LabelledRoot<'a> {
    pub root: &'a str,
    pub label: &'a str,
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
        let files = probe_sounds(label, &reachable, audio_dir)?;
        let mut rng = SplitMix64::new(seed);
        for root in roots {
            resolve_one_shot_placed(&sounds, root, &files, PLACEMENT, &mut rng)?;
        }
        Ok(Self {
            sounds,
            rng,
            files,
            left_out: HashSet::new(),
        })
    }

    /// Readies every root of `sounds` on its own, as [`Self::new`] readies them together: a root
    /// whose records cannot be used or whose files cannot be opened is logged and left out, and
    /// stays silent, while the others play. Only a missing audio folder fails them all.
    pub fn each(
        sounds: SoundCatalog,
        roots: &[LabelledRoot<'_>],
        audio_dir: &Path,
        seed: u64,
    ) -> Result<Self, ProbeError> {
        require_directory(audio_dir)?;
        let mut rng = SplitMix64::new(seed);
        let mut files = SoundFiles::default();
        let mut left_out = HashSet::new();
        for LabelledRoot { root, label } in roots {
            match ready_root(&sounds, root, label, audio_dir, &mut rng) {
                Ok(probed) => files.extend(probed),
                Err(error) => {
                    tracing::warn!("{label} {root} is left out and silent: {error}");
                    left_out.insert((*root).to_owned());
                }
            }
        }
        Ok(Self {
            sounds,
            rng,
            files,
            left_out,
        })
    }

    /// What the startup probe found for every file the descriptors can reach.
    pub fn sound_files(&self) -> &SoundFiles {
        &self.files
    }

    /// What the descriptor `key` plays this time; `None` when every file of it is absent or
    /// [`Self::each`] left it out.
    pub fn layer(&mut self, key: &str) -> Result<Option<LayerPlay>, SoundError> {
        if self.left_out.contains(key) {
            return Ok(None);
        }
        resolve_one_shot_placed(&self.sounds, key, &self.files, PLACEMENT, &mut self.rng)
    }
}

/// Probes the files `root` can reach and rehearses it once; what the probe learned comes back.
fn ready_root(
    sounds: &SoundCatalog,
    root: &str,
    label: &str,
    audio_dir: &Path,
    rng: &mut SplitMix64,
) -> Result<SoundFiles, OneShotSoundError> {
    let reachable = reachable_sounds(sounds, [root])?;
    let files = probe_sounds(label, &reachable, audio_dir)?;
    resolve_one_shot_placed(sounds, root, &files, PLACEMENT, rng)?;
    Ok(files)
}
