//! Turns a sound descriptor of the catalog into something to play: the file below the audio folder
//! and its gain, for a one-shot with its pitch as well. Pure: the catalog, the files known to be
//! absent and the random source are inputs, nothing is logged or remembered.
//!
//! `resolve_one_shot` and `resolve_loop` take a single standard sound and leave its conditions to
//! the caller. `resolve_layers` walks a compound descriptor: it plays every child whose conditions
//! hold, and a standard sound plays itself when its own conditions hold.

#![allow(
    clippy::implicit_hasher,
    reason = "the maps are the catalog's and the file probe's default-hasher collections"
)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

use super::distance_gain::{DistanceGain, DistanceGainError};
use super::events::DescriptorId;
pub use super::file_probe::{SoundFileInfo, SoundFileState, SoundFiles};
use super::menu_pause::{MenuPause, menu_pause_of};
use super::sound_mix::{FileChannels, LayerMix, MixError, SourcePlacement, is_looping};
use crate::assets::db::sound_catalog::{
    COMPOUND_DESCRIPTOR, DistanceAttenuation, STANDARD_DESCRIPTOR_TYPE, SoundCatalog,
    SoundDescriptor, SoundOutputModel,
};
use crate::assets::layout::{AudioKeyError, audio_key};
use crate::conditions::{ConditionContext, ConditionError, evaluate};
use crate::random::RandomSource;

/// One sound to start: the file below the audio folder and how it plays.
#[derive(Debug, Clone, PartialEq)]
pub struct LayerPlay {
    /// The standard descriptor the layer was resolved from.
    pub descriptor: DescriptorId,
    pub file_key: String,
    pub mix: LayerMix,
}

#[derive(Debug, Clone, thiserror::Error, PartialEq)]
pub enum SoundError {
    #[error("the sound catalog has no {kind} {key}")]
    UnknownRecord { kind: &'static str, key: String },
    #[error("sound descriptor {descriptor} has the unsupported type {descriptor_type:08X}")]
    UnsupportedDescriptor {
        descriptor: String,
        descriptor_type: u32,
    },
    #[error("sound file {0} was not probed; its channel count is unknown")]
    UnprobedFile(String),
    #[error("sound file {0} has no usable length")]
    UnusableLength(String),
    #[error("sound {0} loops; it was asked to play once")]
    Looping(String),
    #[error("sound {0} lists no sound file")]
    NoSoundFiles(String),
    #[error("sound {0} names no output model")]
    NoOutputModel(String),
    #[error("sound file path of {descriptor} is unusable: {source}")]
    FilePath {
        descriptor: String,
        source: AudioKeyError,
    },
    #[error(
        "the database predates the extraction of the attenuation of sound output model {0}; run the installer again"
    )]
    AttenuationNotExtracted(String),
    #[error("sound {descriptor}, output model {model}: {source}")]
    Distance {
        descriptor: String,
        model: String,
        source: DistanceGainError,
    },
    #[error("sound {descriptor}: {source}")]
    Mix {
        descriptor: String,
        source: MixError,
    },
}

/// Every file of the catalog's descriptors as the probe reports a mono file, except the missing.
#[cfg(test)]
pub fn mono_files_of(sounds: &SoundCatalog, missing: &[&str]) -> SoundFiles {
    SoundFiles::new(
        sounds
            .descriptors
            .values()
            .flat_map(|descriptor| descriptor_file_keys(descriptor).unwrap())
            .map(|key| {
                let state = if missing.contains(&key.as_str()) {
                    SoundFileState::Missing
                } else {
                    SoundFileState::Present(SoundFileInfo {
                        channels: 1,
                        sample_rate: 48_000,
                        frames: 4_800,
                    })
                };
                (key, state)
            }),
    )
}
fn lookup<'a, T>(
    map: &'a HashMap<String, T>,
    kind: &'static str,
    key: &str,
) -> Result<&'a T, SoundError> {
    map.get(key).ok_or_else(|| SoundError::UnknownRecord {
        kind,
        key: key.to_string(),
    })
}

pub fn lookup_descriptor<'a>(
    sounds: &'a SoundCatalog,
    key: &str,
) -> Result<&'a SoundDescriptor, SoundError> {
    lookup(&sounds.descriptors, "sound descriptor", key)
}

/// The file keys of the descriptor's sound files, in record order.
pub fn descriptor_file_keys(descriptor: &SoundDescriptor) -> Result<Vec<String>, SoundError> {
    descriptor
        .sound_files
        .iter()
        .map(|file| {
            audio_key(file).map_err(|source| SoundError::FilePath {
                descriptor: descriptor.form_key.clone(),
                source,
            })
        })
        .collect()
}

/// The sound the standard descriptor `key` plays once. `None` when every file of it is missing.
pub fn resolve_one_shot(
    sounds: &SoundCatalog,
    key: &str,
    files: &SoundFiles,
    rng: &mut dyn RandomSource,
) -> Result<Option<LayerPlay>, SoundError> {
    resolve_one_shot_placed(sounds, key, files, SourcePlacement::Speakers, rng)
}

/// `resolve_one_shot` for a source with the stated placement.
pub fn resolve_one_shot_placed(
    sounds: &SoundCatalog,
    key: &str,
    files: &SoundFiles,
    placement: SourcePlacement,
    rng: &mut dyn RandomSource,
) -> Result<Option<LayerPlay>, SoundError> {
    let descriptor = standard_descriptor(sounds, key)?;
    one_shot_layer_placed(sounds, descriptor, files, placement, rng)
}

/// The sound the standard descriptor `key` plays in a loop: its file, at the constant pitch and
/// gain of a sound without variance. `None` when every file of it is missing. Whether the
/// descriptor's looping flags are set is not checked: the caller decides to loop it.
pub fn resolve_loop(
    sounds: &SoundCatalog,
    key: &str,
    files: &SoundFiles,
    rng: &mut dyn RandomSource,
) -> Result<Option<LayerPlay>, SoundError> {
    let descriptor = standard_descriptor(sounds, key)?;
    let model = output_model(sounds, descriptor)?;
    let Some(file_key) = pick_file(descriptor, files, rng)? else {
        return Ok(None);
    };
    let channels = file_channels(descriptor, files, &file_key)?;
    let mix = LayerMix::steady(descriptor, model, &sounds.categories, channels)
        .map_err(|source| mix_error(descriptor, source))?;
    Ok(Some(LayerPlay {
        descriptor: DescriptorId::of(descriptor),
        file_key,
        mix,
    }))
}

/// Draw order: the file, then the pitch variance, then the volume variance. `None` when every
/// file of the descriptor is missing.
pub fn one_shot_layer(
    sounds: &SoundCatalog,
    descriptor: &SoundDescriptor,
    files: &SoundFiles,
    rng: &mut dyn RandomSource,
) -> Result<Option<LayerPlay>, SoundError> {
    one_shot_layer_placed(sounds, descriptor, files, SourcePlacement::Speakers, rng)
}

/// `one_shot_layer` for a source with the stated placement.
pub fn one_shot_layer_placed(
    sounds: &SoundCatalog,
    descriptor: &SoundDescriptor,
    files: &SoundFiles,
    placement: SourcePlacement,
    rng: &mut dyn RandomSource,
) -> Result<Option<LayerPlay>, SoundError> {
    if is_looping(descriptor) {
        return Err(SoundError::Looping(descriptor.form_key.clone()));
    }
    let model = output_model(sounds, descriptor)?;
    let Some(file_key) = pick_file(descriptor, files, rng)? else {
        return Ok(None);
    };
    let channels = file_channels(descriptor, files, &file_key)?;
    let mix = LayerMix::draw_placed(
        descriptor,
        model,
        &sounds.categories,
        channels,
        placement,
        rng,
    )
    .map_err(|source| mix_error(descriptor, source))?;
    Ok(Some(LayerPlay {
        descriptor: DescriptorId::of(descriptor),
        file_key,
        mix,
    }))
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum LayersError {
    #[error("sound descriptor {0} contains itself")]
    Cycle(String),
    #[error(transparent)]
    Condition(#[from] ConditionError),
    #[error(transparent)]
    Sound(#[from] SoundError),
}

/// The layers the descriptor `key` plays once. Its compound children are walked depth first in
/// record order, and a descriptor whose conditions fail plays nothing, children included. Every
/// layer is a standard sound and picks its own file and variance. A layer whose files are all
/// missing plays nothing, so the result is empty when no layer plays.
pub fn resolve_layers(
    sounds: &SoundCatalog,
    ctx: &dyn ConditionContext,
    key: &str,
    files: &SoundFiles,
    rng: &mut dyn RandomSource,
) -> Result<Vec<LayerPlay>, LayersError> {
    resolve_layers_placed(sounds, ctx, key, files, SourcePlacement::Speakers, rng)
}

/// `resolve_layers` for sources with the stated placement.
pub fn resolve_layers_placed(
    sounds: &SoundCatalog,
    ctx: &dyn ConditionContext,
    key: &str,
    files: &SoundFiles,
    placement: SourcePlacement,
    rng: &mut dyn RandomSource,
) -> Result<Vec<LayerPlay>, LayersError> {
    let mut layers = Vec::new();
    walk_standard_descriptors(sounds, ctx, key, &mut Vec::new(), &mut |descriptor| {
        layers.extend(one_shot_layer_placed(
            sounds, descriptor, files, placement, rng,
        )?);
        Ok(())
    })?;
    Ok(layers)
}

/// One layer of a sound that starts as an instance: its mix is steady when its descriptor loops.
#[derive(Debug, Clone, PartialEq)]
pub struct InstanceLayer {
    pub play: LayerPlay,
    pub looping: bool,
    /// How the level falls with the distance from the listener; for a positioned source whose
    /// output model has an attenuation record, else `None`.
    pub distance_gain: Option<DistanceGain>,
    /// How a menu pauses the layer; `None` when it plays through menus.
    pub menu_pause: Option<MenuPause>,
}

/// How long a sound plays before it ends by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundLength {
    Finite(Duration),
    /// At least one layer loops, so the sound ends only when it is stopped.
    Looping,
}

impl SoundLength {
    pub fn seconds(self) -> Option<f32> {
        match self {
            Self::Finite(duration) => Some(duration.as_secs_f32()),
            Self::Looping => None,
        }
    }
}

#[cfg(test)]
#[test]
fn sound_length_returns_finite_seconds() {
    assert_eq!(
        SoundLength::Finite(Duration::from_millis(750)).seconds(),
        Some(0.75)
    );
    assert_eq!(SoundLength::Looping.seconds(), None);
}

/// The length of a sound that starts as `layers`: that of its longest layer, each file as long as
/// its frames at the layer's playback rate.
pub fn length_of_layers(
    layers: &[InstanceLayer],
    files: &SoundFiles,
) -> Result<SoundLength, SoundError> {
    if layers.iter().any(|layer| layer.looping) {
        return Ok(SoundLength::Looping);
    }
    let mut longest = Duration::ZERO;
    for layer in layers {
        let file_key = &layer.play.file_key;
        let info = files
            .info(file_key)
            .ok_or_else(|| SoundError::UnprobedFile(file_key.clone()))?;
        let seconds =
            info.frames as f64 / f64::from(info.sample_rate) / layer.play.mix.playback_rate;
        let length = Duration::try_from_secs_f64(seconds)
            .map_err(|_| SoundError::UnusableLength(file_key.clone()))?;
        longest = longest.max(length);
    }
    Ok(SoundLength::Finite(longest))
}

/// The layers of the descriptor `key`, walked as `resolve_layers_placed` walks them, for a sound
/// that starts as an instance: a layer whose descriptor loops takes the steady pitch and gain of
/// a loop (no variance) and says it loops, any other layer draws its variance as a one-shot does.
pub fn resolve_instance_layers(
    sounds: &SoundCatalog,
    ctx: &dyn ConditionContext,
    key: &str,
    files: &SoundFiles,
    placement: SourcePlacement,
    rng: &mut dyn RandomSource,
) -> Result<Vec<InstanceLayer>, LayersError> {
    let mut layers = Vec::new();
    walk_standard_descriptors(sounds, ctx, key, &mut Vec::new(), &mut |descriptor| {
        layers.extend(instance_layer(sounds, descriptor, files, placement, rng)?);
        Ok(())
    })?;
    Ok(layers)
}

fn instance_layer(
    sounds: &SoundCatalog,
    descriptor: &SoundDescriptor,
    files: &SoundFiles,
    placement: SourcePlacement,
    rng: &mut dyn RandomSource,
) -> Result<Option<InstanceLayer>, SoundError> {
    let model = output_model(sounds, descriptor)?;
    let Some(file_key) = pick_file(descriptor, files, rng)? else {
        return Ok(None);
    };
    let channels = file_channels(descriptor, files, &file_key)?;
    let looping = is_looping(descriptor);
    let mix = if looping {
        LayerMix::steady_placed(descriptor, model, &sounds.categories, channels, placement)
    } else {
        LayerMix::draw_placed(
            descriptor,
            model,
            &sounds.categories,
            channels,
            placement,
            rng,
        )
    }
    .map_err(|source| mix_error(descriptor, source))?;
    let distance_gain = distance_gain_of(descriptor, model, placement)?;
    let menu_pause = menu_pause_of(category_of(descriptor)?, &sounds.categories)
        .map_err(|source| mix_error(descriptor, source))?;
    Ok(Some(InstanceLayer {
        play: LayerPlay {
            descriptor: DescriptorId::of(descriptor),
            file_key,
            mix,
        },
        looping,
        distance_gain,
        menu_pause,
    }))
}

pub fn file_instance_layer(
    sounds: &SoundCatalog,
    file_key: &str,
    model_key: &str,
    category_key: &str,
    files: &SoundFiles,
    placement: SourcePlacement,
) -> Result<InstanceLayer, SoundError> {
    let model = lookup(&sounds.output_models, "sound output model", model_key)?;
    let descriptor = file_descriptor(file_key, model_key, category_key);
    let channels = file_channels(&descriptor, files, file_key)?;
    let mix = LayerMix::steady_placed(&descriptor, model, &sounds.categories, channels, placement)
        .map_err(|source| mix_error(&descriptor, source))?;
    let distance_gain = distance_gain_of(&descriptor, model, placement)?;
    let menu_pause = menu_pause_of(category_key, &sounds.categories)
        .map_err(|source| mix_error(&descriptor, source))?;
    Ok(InstanceLayer {
        play: LayerPlay {
            descriptor: DescriptorId::of(&descriptor),
            file_key: file_key.to_owned(),
            mix,
        },
        looping: false,
        distance_gain,
        menu_pause,
    })
}

fn file_descriptor(file_key: &str, model_key: &str, category_key: &str) -> SoundDescriptor {
    SoundDescriptor {
        form_key: file_key.to_owned(),
        editor_id: None,
        descriptor_type: STANDARD_DESCRIPTOR_TYPE,
        base_descriptor: None,
        freq_shift_pct: 0,
        freq_variance_pct: 0,
        priority: 0,
        db_variance: 0,
        static_attenuation_centidb: 0,
        looping_flags: 0,
        category: Some(category_key.to_owned()),
        output_model: Some(model_key.to_owned()),
        sound_files: Vec::new(),
        children: Vec::new(),
        conditions: Vec::new(),
    }
}

#[cfg(test)]
#[test]
fn file_layer_uses_model_and_category() {
    use crate::audio::test_support::scene_voice::{
        CATEGORY, CATEGORY_GAIN, FILE, MODEL, MODEL_DB, catalog,
    };

    let files = SoundFiles::new([(
        FILE.to_owned(),
        SoundFileState::Present(SoundFileInfo {
            channels: 1,
            sample_rate: 8000,
            frames: 8000,
        }),
    )]);
    let layer = file_instance_layer(
        &catalog(false).sounds,
        FILE,
        MODEL,
        CATEGORY,
        &files,
        SourcePlacement::AtListener,
    )
    .unwrap();
    let expected = 20.0 * CATEGORY_GAIN.log10() - MODEL_DB;

    assert!((layer.play.mix.gain_db - expected).abs() < 0.001);
}

fn category_of(descriptor: &SoundDescriptor) -> Result<&str, SoundError> {
    descriptor.category.as_deref().ok_or_else(|| {
        mix_error(
            descriptor,
            MixError::NoCategory(descriptor.form_key.clone()),
        )
    })
}

/// The fall of level with distance of a positioned source; none for any other, and none for a model
/// whose flags do not say it attenuates with distance. A model whose attenuation was never
/// extracted is an error: the sound would play without it unnoticed.
fn distance_gain_of(
    descriptor: &SoundDescriptor,
    model: &SoundOutputModel,
    placement: SourcePlacement,
) -> Result<Option<DistanceGain>, SoundError> {
    if placement != SourcePlacement::Positioned {
        return Ok(None);
    }
    match &model.distance_attenuation {
        DistanceAttenuation::NotExtracted => {
            Err(SoundError::AttenuationNotExtracted(model.form_key.clone()))
        }
        DistanceAttenuation::Absent => Ok(None),
        DistanceAttenuation::Data(data) if !data.attenuates_with_distance => Ok(None),
        DistanceAttenuation::Data(data) => {
            DistanceGain::from_attenuation(data)
                .map(Some)
                .map_err(|source| SoundError::Distance {
                    descriptor: descriptor.form_key.clone(),
                    model: model.form_key.clone(),
                    source,
                })
        }
    }
}

/// Calls `visit` for every standard descriptor that plays when `key` is played: its compound
/// children are walked depth first in record order, and a descriptor whose conditions fail plays
/// nothing, children included.
fn walk_standard_descriptors(
    sounds: &SoundCatalog,
    ctx: &dyn ConditionContext,
    key: &str,
    path: &mut Vec<String>,
    visit: &mut dyn FnMut(&SoundDescriptor) -> Result<(), SoundError>,
) -> Result<(), LayersError> {
    if path.iter().any(|ancestor| ancestor == key) {
        return Err(LayersError::Cycle(key.to_string()));
    }
    let descriptor = lookup_descriptor(sounds, key)?;
    if !evaluate(&descriptor.conditions, ctx)? {
        return Ok(());
    }
    match descriptor.descriptor_type {
        COMPOUND_DESCRIPTOR => {
            path.push(key.to_string());
            for child in &descriptor.children {
                walk_standard_descriptors(sounds, ctx, child, path, visit)?;
            }
            path.pop();
            Ok(())
        }
        STANDARD_DESCRIPTOR_TYPE => Ok(visit(descriptor)?),
        descriptor_type => Err(SoundError::UnsupportedDescriptor {
            descriptor: key.to_string(),
            descriptor_type,
        }
        .into()),
    }
}

/// A sound with files that some roots can reach, and those files below the audio folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReachableSound {
    pub descriptor: String,
    pub file_keys: Vec<String>,
}

/// Every sound with files that the descriptors `roots` reach through compound children, whatever
/// their conditions, ordered by descriptor key.
pub fn reachable_sounds<'a>(
    sounds: &'a SoundCatalog,
    roots: impl IntoIterator<Item = &'a str>,
) -> Result<Vec<ReachableSound>, SoundError> {
    let mut pending: Vec<&str> = roots.into_iter().collect();
    let mut seen = HashSet::new();
    let mut reachable = BTreeMap::new();
    while let Some(key) = pending.pop() {
        if !seen.insert(key) {
            continue;
        }
        let descriptor = lookup_descriptor(sounds, key)?;
        pending.extend(descriptor.children.iter().map(String::as_str));
        if !descriptor.sound_files.is_empty() {
            reachable.insert(key.to_string(), descriptor_file_keys(descriptor)?);
        }
    }
    Ok(reachable
        .into_iter()
        .map(|(descriptor, file_keys)| ReachableSound {
            descriptor,
            file_keys,
        })
        .collect())
}

fn standard_descriptor<'a>(
    sounds: &'a SoundCatalog,
    key: &str,
) -> Result<&'a SoundDescriptor, SoundError> {
    let descriptor = lookup_descriptor(sounds, key)?;
    if descriptor.descriptor_type == STANDARD_DESCRIPTOR_TYPE {
        Ok(descriptor)
    } else {
        Err(SoundError::UnsupportedDescriptor {
            descriptor: key.to_string(),
            descriptor_type: descriptor.descriptor_type,
        })
    }
}

fn output_model<'a>(
    sounds: &'a SoundCatalog,
    descriptor: &SoundDescriptor,
) -> Result<&'a SoundOutputModel, SoundError> {
    let name = &descriptor.form_key;
    if descriptor.sound_files.is_empty() {
        return Err(SoundError::NoSoundFiles(name.clone()));
    }
    let model = descriptor
        .output_model
        .as_ref()
        .ok_or_else(|| SoundError::NoOutputModel(name.clone()))?;
    lookup(&sounds.output_models, "sound output model", model)
}

fn pick_file(
    descriptor: &SoundDescriptor,
    files: &SoundFiles,
    rng: &mut dyn RandomSource,
) -> Result<Option<String>, SoundError> {
    let mut playable = descriptor_file_keys(descriptor)?;
    playable.retain(|file_key| !files.is_missing(file_key));
    if playable.is_empty() {
        return Ok(None);
    }
    Ok(Some(playable.swap_remove(rng.below(playable.len()))))
}

fn file_channels(
    descriptor: &SoundDescriptor,
    files: &SoundFiles,
    file_key: &str,
) -> Result<FileChannels, SoundError> {
    let info = files
        .info(file_key)
        .ok_or_else(|| SoundError::UnprobedFile(file_key.to_string()))?;
    FileChannels::of(info.channels).map_err(|source| mix_error(descriptor, source))
}

fn mix_error(descriptor: &SoundDescriptor, source: MixError) -> SoundError {
    SoundError::Mix {
        descriptor: descriptor.form_key.clone(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::conditions::{Comparand, CompareOp};
    use crate::assets::db::sound_catalog::OutputChannel;
    use crate::audio::test_support::SEED;
    use crate::audio::test_support::footsteps::{
        DIRT_FIRST_PERSON_FILES, DIRT_QUIET_FILE, STONE_FILE, catalog, compound, expected_gain_db,
        silent_running,
    };
    use crate::conditions::FreshWorldContext;
    use crate::conditions::test_support::condition;
    use crate::random::SplitMix64;

    const GAIN_TOLERANCE: f32 = 1e-4;

    fn missing_files(keys: &[&str]) -> SoundFiles {
        mono_files_of(&sounds(), keys)
    }

    fn sounds() -> SoundCatalog {
        catalog().sounds
    }

    fn modify(sounds: &mut SoundCatalog, key: &str, change: impl FnOnce(&mut SoundDescriptor)) {
        change(sounds.descriptors.get_mut(key).unwrap());
    }

    fn one_shot(sounds: &SoundCatalog, key: &str) -> Result<Option<LayerPlay>, SoundError> {
        resolve_one_shot(sounds, key, &missing_files(&[]), &mut SplitMix64::new(SEED))
    }

    fn looped(
        sounds: &SoundCatalog,
        key: &str,
        missing: &SoundFiles,
    ) -> Result<Option<LayerPlay>, SoundError> {
        resolve_loop(sounds, key, missing, &mut SplitMix64::new(SEED))
    }

    fn with_positional_model() -> SoundCatalog {
        let mut sounds = sounds();
        sounds.output_models.get_mut("model").unwrap().output_type = 0;
        sounds
            .output_models
            .get_mut("model")
            .unwrap()
            .channels
            .clear();
        sounds
    }

    fn files_with_channels(channels: u8) -> SoundFiles {
        SoundFiles::new([(
            STONE_FILE.to_string(),
            SoundFileState::Present(SoundFileInfo {
                channels,
                sample_rate: 48_000,
                frames: 4_800,
            }),
        )])
    }

    fn stone_one_shot(sounds: &SoundCatalog, files: &SoundFiles) -> Result<LayerPlay, SoundError> {
        resolve_one_shot(sounds, "stone_sound", files, &mut SplitMix64::new(SEED))
            .map(|play| play.expect("the stone file is present"))
    }

    fn with_mono_and_stereo_rows(mono_percent: i32, stereo_percent: i32) -> SoundCatalog {
        let mut sounds = sounds();
        let row = |input_channel, speaker: &str, percent| OutputChannel {
            input_channel,
            speaker: speaker.to_string(),
            percent,
        };
        sounds.output_models.get_mut("model").unwrap().channels = vec![
            row(0, "L", mono_percent),
            row(0, "R", mono_percent),
            row(1, "L", stereo_percent),
            row(1, "R", 0),
            row(2, "L", 0),
            row(2, "R", stereo_percent),
        ];
        sounds
    }

    #[test]
    fn a_stereo_file_is_mixed_through_the_stereo_rows_and_a_mono_file_through_the_mono_row() {
        let sounds = with_mono_and_stereo_rows(80, 40);

        let mono = stone_one_shot(&sounds, &files_with_channels(1)).unwrap();
        let stereo = stone_one_shot(&sounds, &files_with_channels(2)).unwrap();

        let expected_difference = 20.0 * (40.0_f32 / 80.0).log10();
        assert!(
            (stereo.mix.gain_db - mono.mix.gain_db - expected_difference).abs() < GAIN_TOLERANCE,
            "mono {} dB, stereo {} dB",
            mono.mix.gain_db,
            stereo.mix.gain_db
        );
    }

    #[test]
    fn a_file_with_more_than_two_channels_is_an_error_naming_the_sound() {
        let error = stone_one_shot(&with_mono_and_stereo_rows(80, 40), &files_with_channels(6))
            .unwrap_err();

        assert!(
            matches!(&error, SoundError::Mix { descriptor, source: MixError::UnsupportedChannelCount(6) } if descriptor == "stone_sound"),
            "{error:?}"
        );
    }

    #[test]
    fn a_file_the_probe_did_not_see_is_an_error_naming_it() {
        let unprobed = SoundFiles::default();

        assert_eq!(
            stone_one_shot(&sounds(), &unprobed),
            Err(SoundError::UnprobedFile(STONE_FILE.to_string()))
        );
        assert_eq!(
            looped(&sounds(), "stone_sound", &unprobed),
            Err(SoundError::UnprobedFile(STONE_FILE.to_string()))
        );
    }
    #[test]
    fn a_positional_model_is_an_error_for_a_caller_that_states_no_placement() {
        let error = one_shot(&with_positional_model(), "stone_sound").unwrap_err();

        assert!(
            matches!(
                &error,
                SoundError::Mix {
                    source: MixError::MissingChannel { .. },
                    ..
                }
            ),
            "{error}"
        );
    }

    #[test]
    fn a_positional_model_plays_for_a_source_stated_to_be_at_the_listener() {
        let play = resolve_one_shot_placed(
            &with_positional_model(),
            "stone_sound",
            &missing_files(&[]),
            SourcePlacement::AtListener,
            &mut SplitMix64::new(SEED),
        )
        .unwrap();

        assert!(play.is_some());
    }

    #[test]
    fn a_one_shot_plays_a_file_of_the_descriptor_at_the_mixed_level() {
        let play = one_shot(&sounds(), "stone_sound").unwrap().unwrap();

        assert_eq!(play.file_key, STONE_FILE);
        assert!((play.mix.gain_db - expected_gain_db()).abs() < GAIN_TOLERANCE);
    }

    #[test]
    fn a_one_shot_never_picks_a_missing_file_and_is_none_when_all_are_missing() {
        let sounds = sounds();
        let first = DIRT_FIRST_PERSON_FILES[0].to_string();
        let second = DIRT_FIRST_PERSON_FILES[1].to_string();

        for seed in 0..20 {
            let play = resolve_one_shot(
                &sounds,
                "dirt_1p",
                &missing_files(&[first.as_str()]),
                &mut SplitMix64::new(seed),
            )
            .unwrap()
            .unwrap();
            assert_eq!(play.file_key, second);
        }
        let none = resolve_one_shot(
            &sounds,
            "dirt_1p",
            &missing_files(&[first.as_str(), second.as_str()]),
            &mut SplitMix64::new(SEED),
        );
        assert_eq!(none, Ok(None));
    }

    #[test]
    fn a_one_shot_rejects_a_looping_descriptor() {
        let mut sounds = sounds();
        modify(&mut sounds, "stone_sound", |d| d.looping_flags = 0x0800);

        assert_eq!(
            one_shot(&sounds, "stone_sound"),
            Err(SoundError::Looping("stone_sound".to_string()))
        );
    }

    fn plays_of_a_varying_loop(freq_shift_pct: i32) -> Vec<LayerPlay> {
        let mut sounds = sounds();
        modify(&mut sounds, "stone_sound", |d| {
            d.looping_flags = 0x0800;
            d.db_variance = 6;
            d.freq_shift_pct = freq_shift_pct;
            d.freq_variance_pct = 10;
        });
        (0..20)
            .map(|seed| {
                resolve_loop(
                    &sounds,
                    "stone_sound",
                    &missing_files(&[]),
                    &mut SplitMix64::new(seed),
                )
                .unwrap()
                .unwrap()
            })
            .collect()
    }

    #[test]
    fn a_loop_plays_a_file_at_the_constant_gain_whatever_the_variance() {
        let plays = plays_of_a_varying_loop(0);

        assert!(plays.iter().all(|play| play.file_key == STONE_FILE));
        assert!(
            plays
                .iter()
                .all(|play| (play.mix.gain_db - expected_gain_db()).abs() < GAIN_TOLERANCE)
        );
    }

    #[test]
    fn a_loop_plays_at_the_frequency_shift_of_its_descriptor_whatever_the_variance() {
        let plays = plays_of_a_varying_loop(-4);

        assert!(
            plays
                .iter()
                .all(|play| (play.mix.playback_rate - 0.96).abs() < 1e-9),
            "{plays:?}"
        );
    }

    #[test]
    fn a_loop_without_a_frequency_shift_plays_at_the_pitch_of_its_file() {
        let play = looped(&sounds(), "stone_sound", &missing_files(&[]))
            .unwrap()
            .unwrap();

        assert!((play.mix.playback_rate - 1.0).abs() < 1e-12);
    }

    #[test]
    fn a_loop_whose_frequency_shift_stops_the_sound_is_an_error_naming_the_sound() {
        let mut sounds = sounds();
        modify(&mut sounds, "stone_sound", |d| d.freq_shift_pct = -100);

        let error = looped(&sounds, "stone_sound", &missing_files(&[])).unwrap_err();

        assert!(
            matches!(&error, SoundError::Mix { descriptor, source: MixError::InvalidPlaybackRate { .. } } if descriptor == "stone_sound"),
            "{error:?}"
        );
    }

    #[test]
    fn a_loop_skips_missing_files() {
        let missing = missing_files(&[STONE_FILE]);

        assert_eq!(looped(&sounds(), "stone_sound", &missing), Ok(None));
    }

    #[test]
    fn a_loop_does_not_require_the_looping_flags() {
        assert!(
            looped(&sounds(), "stone_sound", &missing_files(&[]))
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn a_compound_descriptor_is_unsupported_for_both() {
        let sounds = sounds();
        let expected = SoundError::UnsupportedDescriptor {
            descriptor: "dirt_sound".to_string(),
            descriptor_type: COMPOUND_DESCRIPTOR,
        };

        assert_eq!(one_shot(&sounds, "dirt_sound"), Err(expected.clone()));
        assert_eq!(
            looped(&sounds, "dirt_sound", &missing_files(&[])),
            Err(expected)
        );
    }

    #[test]
    fn an_unknown_descriptor_is_an_error_naming_it() {
        let expected = SoundError::UnknownRecord {
            kind: "sound descriptor",
            key: "nope".to_string(),
        };

        assert_eq!(one_shot(&sounds(), "nope"), Err(expected.clone()));
        assert_eq!(
            looped(&sounds(), "nope", &missing_files(&[])),
            Err(expected)
        );
    }

    #[test]
    fn a_loop_without_an_output_model_or_files_is_an_error() {
        let mut no_model = sounds();
        modify(&mut no_model, "stone_sound", |d| d.output_model = None);
        let mut no_files = sounds();
        modify(&mut no_files, "stone_sound", |d| d.sound_files.clear());

        assert_eq!(
            looped(&no_model, "stone_sound", &missing_files(&[])),
            Err(SoundError::NoOutputModel("stone_sound".to_string()))
        );
        assert_eq!(
            looped(&no_files, "stone_sound", &missing_files(&[])),
            Err(SoundError::NoSoundFiles("stone_sound".to_string()))
        );
    }

    #[test]
    fn a_loop_with_an_unusable_category_chain_is_an_error_naming_the_sound() {
        let mut sounds = sounds();
        sounds.categories.clear();

        let error = looped(&sounds, "stone_sound", &missing_files(&[])).unwrap_err();

        assert!(
            matches!(&error, SoundError::Mix { descriptor, source: MixError::UnknownCategory(_) } if descriptor == "stone_sound"),
            "{error:?}"
        );
    }

    fn world() -> FreshWorldContext {
        FreshWorldContext::new(0.0, [])
    }

    fn layers(
        sounds: &SoundCatalog,
        key: &str,
        missing: &SoundFiles,
    ) -> Result<Vec<LayerPlay>, LayersError> {
        resolve_layers(sounds, &world(), key, missing, &mut SplitMix64::new(SEED))
    }

    fn file_keys(layers: &[LayerPlay]) -> Vec<&str> {
        layers.iter().map(|layer| layer.file_key.as_str()).collect()
    }

    #[test]
    fn a_compound_plays_every_child_whose_conditions_hold_in_record_order() {
        let played = layers(&sounds(), "dirt_sound", &missing_files(&[])).unwrap();

        let files = file_keys(&played);
        assert_eq!(files.len(), 2, "{files:?}");
        assert!(DIRT_FIRST_PERSON_FILES.contains(&files[0]), "{files:?}");
        assert_eq!(files[1], DIRT_QUIET_FILE);
    }

    #[test]
    fn a_standard_descriptor_plays_itself() {
        let played = layers(&sounds(), "stone_sound", &missing_files(&[])).unwrap();

        assert_eq!(file_keys(&played), [STONE_FILE]);
    }

    #[test]
    fn a_descriptor_whose_conditions_fail_plays_nothing_and_neither_do_its_children() {
        let mut sounds = sounds();
        modify(&mut sounds, "dirt_sound", |d| {
            d.conditions = silent_running(1.0);
        });

        assert_eq!(
            layers(&sounds, "dirt_sound", &missing_files(&[])),
            Ok(vec![])
        );
    }

    #[test]
    fn a_compound_inside_a_compound_plays_the_layers_of_both() {
        let mut sounds = sounds();
        sounds.descriptors.insert(
            "outer".to_string(),
            compound("outer", &["dirt_sound", "stone_sound"]),
        );

        let played = layers(&sounds, "outer", &missing_files(&[])).unwrap();

        assert_eq!(played.len(), 3);
        assert_eq!(played[2].file_key, STONE_FILE);
    }

    #[test]
    fn a_compound_reached_through_two_parents_is_no_cycle_and_plays_for_each_of_them() {
        let mut sounds = sounds();
        for (parent, children) in [
            ("left", &["dirt_sound"][..]),
            ("right", &["dirt_sound"][..]),
            ("outer", &["left", "right"][..]),
        ] {
            sounds
                .descriptors
                .insert(parent.to_string(), compound(parent, children));
        }

        let played = layers(&sounds, "outer", &missing_files(&[])).unwrap();

        let files = file_keys(&played);
        assert_eq!(files.len(), 4, "{files:?}");
        assert_eq!(files[1], DIRT_QUIET_FILE);
        assert_eq!(files[3], DIRT_QUIET_FILE);
    }

    #[test]
    fn a_layer_with_every_file_missing_plays_nothing_while_its_siblings_still_play() {
        let missing = missing_files(&[DIRT_QUIET_FILE]);

        let played = layers(&sounds(), "dirt_sound", &missing).unwrap();

        assert_eq!(played.len(), 1);
        assert!(DIRT_FIRST_PERSON_FILES.contains(&played[0].file_key.as_str()));
    }

    #[test]
    fn a_compound_that_contains_itself_is_a_cycle_naming_it() {
        let mut sounds = sounds();
        modify(&mut sounds, "dirt_sound", |d| {
            d.children.push("dirt_sound".to_string());
        });

        assert_eq!(
            layers(&sounds, "dirt_sound", &missing_files(&[])),
            Err(LayersError::Cycle("dirt_sound".to_string()))
        );
    }

    #[test]
    fn a_condition_function_the_evaluator_lacks_is_an_error() {
        let mut sounds = sounds();
        modify(&mut sounds, "stone_sound", |d| {
            d.conditions = vec![condition(47, CompareOp::Equal, Comparand::Value(1.0))];
        });

        assert_eq!(
            layers(&sounds, "stone_sound", &missing_files(&[])),
            Err(LayersError::Condition(ConditionError::UnsupportedFunction(
                47
            )))
        );
    }

    #[test]
    fn a_child_the_catalog_lacks_is_an_error_naming_it() {
        let mut sounds = sounds();
        modify(&mut sounds, "dirt_sound", |d| {
            d.children.push("gone".to_string());
        });

        assert_eq!(
            layers(&sounds, "dirt_sound", &missing_files(&[])),
            Err(LayersError::Sound(SoundError::UnknownRecord {
                kind: "sound descriptor",
                key: "gone".to_string()
            }))
        );
    }

    fn reachable(sounds: &SoundCatalog, roots: &[&str]) -> Result<Vec<ReachableSound>, SoundError> {
        reachable_sounds(sounds, roots.iter().copied())
    }

    #[test]
    fn the_reachable_sounds_are_the_ones_with_files_below_the_roots_whatever_their_conditions() {
        let reachable = reachable(&sounds(), &["dirt_sound"]).unwrap();

        let listed: Vec<(&str, usize)> = reachable
            .iter()
            .map(|sound| (sound.descriptor.as_str(), sound.file_keys.len()))
            .collect();
        assert_eq!(
            listed,
            [
                ("dirt_1p", 2),
                ("dirt_3p", 1),
                ("dirt_perk", 1),
                ("dirt_quiet", 1)
            ],
            "ordered by key, without the compound that has no file of its own"
        );
    }

    #[test]
    fn a_sound_reached_by_two_roots_is_listed_once() {
        let reachable = reachable(&sounds(), &["stone_sound", "stone_sound"]).unwrap();

        assert_eq!(reachable.len(), 1);
        assert_eq!(reachable[0].file_keys, [STONE_FILE]);
    }

    #[test]
    fn an_unknown_root_is_an_error_naming_it_when_collecting_reachable_sounds() {
        assert_eq!(
            reachable(&sounds(), &["nope"]),
            Err(SoundError::UnknownRecord {
                kind: "sound descriptor",
                key: "nope".to_string()
            })
        );
    }
}
