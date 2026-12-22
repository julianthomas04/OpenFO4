//! The kira sub-track of the sound effects: plain, non-spatial one-shots from memory.

use std::path::PathBuf;

use kira::sound::Region;
use kira::sound::static_sound::StaticSoundHandle;
use kira::track::{TrackBuilder, TrackHandle};
use kira::{AudioManager, Decibels, PlaybackRate};

use super::backend::AudioBackend;
use super::decoded_files::DecodedFiles;
use super::error::AudioError;
use super::events::{AudioEvent, AudioEventRecorder, EventKind};
use super::sound_resolve::LayerPlay;

/// How one effect is played.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EffectSettings {
    pub playback_rate: f64,
    pub gain_db: f32,
}

/// How many sounds the track plays at once; a sound started beyond it is an error, not a drop of
/// another sound. It is kira's own default, named here because script sounds can start many.
pub const SFX_SOUND_CAPACITY: usize = 128;

fn effect_of(layer: &LayerPlay) -> EffectSettings {
    EffectSettings {
        playback_rate: layer.mix.playback_rate,
        gain_db: layer.mix.gain_db,
    }
}

pub struct SfxOutput {
    track: TrackHandle,
    files: DecodedFiles,
    events: AudioEventRecorder,
}

impl SfxOutput {
    pub fn new<B: AudioBackend>(
        manager: &mut AudioManager<B>,
        audio_dir: PathBuf,
        sound_capacity: usize,
    ) -> Result<Self, AudioError> {
        Ok(Self {
            track: manager
                .add_sub_track(TrackBuilder::new().sound_capacity(sound_capacity))
                .map_err(AudioError::SfxTrack)?,
            files: DecodedFiles::new(audio_dir),
            events: AudioEventRecorder::default(),
        })
    }

    pub fn set_events(&mut self, events: AudioEventRecorder) {
        self.events = events;
    }

    /// Starts the file below the audio folder and returns its handle; with a `loop_region` it
    /// repeats that region until it is stopped, otherwise it plays to its end. The first play of a
    /// file decodes it. A file that cannot be decoded or a track that cannot take another sound is
    /// an error.
    fn start(
        &mut self,
        file_key: &str,
        settings: EffectSettings,
        loop_region: Option<Region>,
    ) -> Result<StaticSoundHandle, AudioError> {
        let data = self
            .files
            .get(file_key)?
            .volume(Decibels(settings.gain_db))
            .playback_rate(PlaybackRate(settings.playback_rate))
            .loop_region(loop_region);
        self.track
            .play(data)
            .map_err(|source| AudioError::SfxPlayback {
                path: self.files.path(file_key),
                source,
            })
    }

    /// Plays one resolved layer at its own pitch and level, and records that it played or why it
    /// did not.
    pub fn play_layer(&mut self, layer: &LayerPlay) -> Result<(), AudioError> {
        let result = self
            .start(&layer.file_key, effect_of(layer), None)
            .map(drop);
        self.events.record_with(|| match &result {
            Ok(()) => AudioEvent::of_layer(EventKind::Play, layer),
            Err(error) => AudioEvent::of_layer(EventKind::Fail, layer).with_reason(error),
        });
        result
    }

    /// Starts one resolved layer as an instance the caller keeps the handle of, and records that it
    /// started (a loop as a loop) or why it did not.
    pub fn start_layer(
        &mut self,
        layer: &LayerPlay,
        loop_region: Option<Region>,
    ) -> Result<StaticSoundHandle, AudioError> {
        let kind = if loop_region.is_some() {
            EventKind::LoopStart
        } else {
            EventKind::Play
        };
        let result = self.start(&layer.file_key, effect_of(layer), loop_region);
        self.events.record_with(|| match &result {
            Ok(_) => AudioEvent::of_layer(kind, layer),
            Err(error) => AudioEvent::of_layer(EventKind::Fail, layer).with_reason(error),
        });
        result
    }

    pub fn record_with(&self, build: impl FnOnce() -> AudioEvent) {
        self.events.record_with(build);
    }

    #[cfg(test)]
    pub fn decoded_count(&self) -> usize {
        self.files.len()
    }
}
