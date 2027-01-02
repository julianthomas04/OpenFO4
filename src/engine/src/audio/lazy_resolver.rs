//! Turns the sound descriptors of the whole catalog into something to play, one descriptor at a
//! time: the files a descriptor can reach are checked the first time it is asked for, not at
//! startup, because a clip or a script can name any descriptor.
//!
//! One resolver serves every caller that names descriptors freely (animations, scripts), so the
//! catalog is held once and a file is probed once.

use std::collections::{BTreeSet, HashSet};
use std::path::{Component, Path, PathBuf};

use super::file_probe::{SoundFiles, SoundProbeError, probe_sound_file, probe_sounds};
use super::sound_mix::SourcePlacement;
use super::sound_resolve::{
    InstanceLayer, LayerPlay, LayersError, SoundError, SoundLength, file_instance_layer,
    length_of_layers, reachable_sounds, resolve_instance_layers, resolve_layers_placed,
};
use crate::assets::db::animation_sounds::AnimationSoundCatalog;
use crate::conditions::FreshWorldContext;
use crate::random::SplitMix64;

const PROBE_LABEL: &str = "sound";

#[derive(Debug, thiserror::Error)]
pub enum SoundResolveError {
    #[error("no sound descriptor has the editor id {0}")]
    UnknownName(String),
    #[error(transparent)]
    Resolve(#[from] LayersError),
    #[error(transparent)]
    Probe(#[from] SoundProbeError),
    #[error("the sound file {0} is missing from the install")]
    MissingFile(String),
    #[error("invalid converted sound file key {0}")]
    InvalidFileKey(String),
}

impl From<SoundError> for SoundResolveError {
    fn from(error: SoundError) -> Self {
        Self::Resolve(error.into())
    }
}

pub struct LazySoundResolver {
    catalog: AnimationSoundCatalog,
    context: FreshWorldContext,
    audio_dir: PathBuf,
    rng: SplitMix64,
    files: SoundFiles,
    /// Descriptors whose files were probed.
    probed: HashSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileTiming {
    pub length: SoundLength,
    pub pauses_in_menus: bool,
}

impl LazySoundResolver {
    /// `audio_dir` is where the converted sound files live.
    pub fn new(catalog: AnimationSoundCatalog, audio_dir: PathBuf, seed: u64) -> Self {
        Self {
            catalog,
            context: FreshWorldContext::new(0.0, []),
            audio_dir,
            rng: SplitMix64::new(seed),
            files: SoundFiles::default(),
            probed: HashSet::new(),
        }
    }

    /// What the probe found for every file of every descriptor asked for so far.
    pub fn files(&self) -> &SoundFiles {
        &self.files
    }

    /// The form key of the descriptor with the editor id `name`, matched ignoring case.
    pub fn form_key_of(&self, name: &str) -> Result<&str, SoundResolveError> {
        self.catalog
            .by_editor_id
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
            .ok_or_else(|| SoundResolveError::UnknownName(name.to_owned()))
    }

    /// The layers the descriptor with the editor id `name` plays once, as `layers` does.
    pub fn layers_of_name(
        &mut self,
        name: &str,
        placement: SourcePlacement,
    ) -> Result<Vec<LayerPlay>, SoundResolveError> {
        let key = self.form_key_of(name)?.to_owned();
        self.layers(&key, placement)
    }

    /// The layers the descriptor `key` plays once: a compound plays every child whose conditions
    /// hold (see `sound_resolve::resolve_layers_placed`), the conditions answered by a fresh
    /// world.
    pub fn layers(
        &mut self,
        key: &str,
        placement: SourcePlacement,
    ) -> Result<Vec<LayerPlay>, SoundResolveError> {
        self.probe(key)?;
        Ok(resolve_layers_placed(
            &self.catalog.sounds,
            &self.context,
            key,
            &self.files,
            placement,
            &mut self.rng,
        )?)
    }

    /// The layers the descriptor with the editor id `name` starts as one instance: like
    /// `layers_of_name`, but a layer whose descriptor loops is steady and says it loops.
    pub fn instance_layers_of_name(
        &mut self,
        name: &str,
        placement: SourcePlacement,
    ) -> Result<Vec<InstanceLayer>, SoundResolveError> {
        let key = self.form_key_of(name)?.to_owned();
        self.probe(&key)?;
        Ok(resolve_instance_layers(
            &self.catalog.sounds,
            &self.context,
            &key,
            &self.files,
            placement,
            &mut self.rng,
        )?)
    }

    pub fn file_instance_layer(
        &mut self,
        file_key: &str,
        model_key: &str,
        category_key: &str,
        placement: SourcePlacement,
    ) -> Result<InstanceLayer, SoundResolveError> {
        self.probe_file(file_key)?;
        if self.files.is_missing(file_key) {
            return Err(SoundResolveError::MissingFile(file_key.to_owned()));
        }
        Ok(file_instance_layer(
            &self.catalog.sounds,
            file_key,
            model_key,
            category_key,
            &self.files,
            placement,
        )?)
    }

    pub fn timing_of_file(
        &mut self,
        file_key: &str,
        model_key: &str,
        category_key: &str,
    ) -> Result<FileTiming, SoundResolveError> {
        let layer = self.file_instance_layer(
            file_key,
            model_key,
            category_key,
            SourcePlacement::AtListener,
        )?;
        Ok(FileTiming {
            length: length_of_layers(std::slice::from_ref(&layer), &self.files)?,
            pauses_in_menus: layer.menu_pause.is_some(),
        })
    }

    /// The editor id of the descriptor `key`, when it has one.
    pub fn editor_id_of(&self, key: &str) -> Option<&str> {
        self.catalog
            .sounds
            .descriptors
            .get(key)?
            .editor_id
            .as_deref()
    }

    /// How long the descriptor with the editor id `name` plays at the listener, as one draw of its
    /// layers; for the callers that need a length without playing.
    pub fn length_of_name(&mut self, name: &str) -> Result<SoundLength, SoundResolveError> {
        let layers = self.instance_layers_of_name(name, SourcePlacement::AtListener)?;
        Ok(length_of_layers(&layers, &self.files)?)
    }

    /// The files of the descriptor with the editor id `name`, and of the descriptors it reaches,
    /// that the probe found missing from the install, in file key order.
    pub fn missing_files_of_name(&mut self, name: &str) -> Result<Vec<String>, SoundResolveError> {
        let key = self.form_key_of(name)?.to_owned();
        self.probe(&key)?;
        let missing: BTreeSet<String> = reachable_sounds(&self.catalog.sounds, [key.as_str()])?
            .into_iter()
            .flat_map(|sound| sound.file_keys)
            .filter(|file_key| self.files.is_missing(file_key))
            .collect();
        Ok(missing.into_iter().collect())
    }

    fn probe_file(&mut self, file_key: &str) -> Result<(), SoundResolveError> {
        if self.files.info(file_key).is_some() || self.files.is_missing(file_key) {
            return Ok(());
        }
        let path = Path::new(file_key);
        if file_key.is_empty()
            || file_key.contains(['\\', ':'])
            || path
                .components()
                .any(|part| !matches!(part, Component::Normal(_)))
        {
            return Err(SoundResolveError::InvalidFileKey(file_key.to_owned()));
        }
        let state = probe_sound_file(PROBE_LABEL, &self.audio_dir.join(path))?;
        self.files
            .extend(SoundFiles::new([(file_key.to_owned(), state)]));
        Ok(())
    }

    fn probe(&mut self, key: &str) -> Result<(), SoundResolveError> {
        if self.probed.contains(key) {
            return Ok(());
        }
        let sounds = reachable_sounds(&self.catalog.sounds, [key])?;
        self.files
            .extend(probe_sounds(PROBE_LABEL, &sounds, &self.audio_dir)?);
        self.probed.insert(key.to_owned());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::test_support::scene_voice::{CATEGORY, FILE, MODEL, VoiceAudio};

    #[test]
    fn file_layer_rejects_missing_file() {
        let fixture = VoiceAudio::new();
        let mut resolver = fixture.resolver(false);
        let key = "generated/absent.flac";
        let layer = resolver.file_instance_layer(key, MODEL, CATEGORY, SourcePlacement::AtListener);

        assert!(matches!(layer, Err(SoundResolveError::MissingFile(file)) if file == key));
    }

    #[test]
    fn generated_file_resolves_successfully() {
        let fixture = VoiceAudio::new();
        let mut resolver = fixture.resolver(false);
        let layer =
            resolver.file_instance_layer(FILE, MODEL, CATEGORY, SourcePlacement::AtListener);

        assert!(matches!(layer, Ok(layer) if layer.play.file_key == FILE));
        assert_eq!(
            resolver.files().info(FILE).map(|info| info.channels),
            Some(1)
        );
    }

    #[test]
    fn file_timing_preserves_duration_and_pause() {
        let fixture = VoiceAudio::new();
        let mut resolver = fixture.resolver(true);
        let timing = resolver.timing_of_file(FILE, MODEL, CATEGORY).unwrap();

        assert_eq!(
            timing,
            FileTiming {
                length: SoundLength::Finite(std::time::Duration::from_secs(1)),
                pauses_in_menus: true,
            }
        );
    }
}
