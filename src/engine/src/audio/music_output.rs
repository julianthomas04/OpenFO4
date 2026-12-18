//! The one kira sub-track every music sound plays on, and the handles of the sounds on it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use kira::sound::FromFileError;
use kira::sound::PlaybackState;
use kira::sound::streaming::{StreamingSoundData, StreamingSoundHandle};
use kira::track::{TrackBuilder, TrackHandle};
use kira::{AudioManager, Decibels, Tween};

use super::backend::AudioBackend;
use super::error::AudioError;
use super::events::{AudioEvent, AudioEventRecorder, EventKind};

pub fn fade_tween(duration: Duration) -> Tween {
    Tween {
        duration,
        ..Tween::default()
    }
}

/// How one music sound is played.
#[derive(Debug, Clone, Copy)]
pub struct SoundSettings {
    /// The whole file is the loop region when set; otherwise the sound ends with the file.
    pub looped: bool,
    pub volume: Decibels,
    pub fade_in: Duration,
}

/// Opens a converted audio file for streaming; the whole file is the loop region when `looped`.
pub fn open_stream(
    path: &Path,
    looped: bool,
) -> Result<StreamingSoundData<FromFileError>, FromFileError> {
    StreamingSoundData::from_file(path).map(|data| if looped { data.loop_region(..) } else { data })
}

/// `open_stream` for a music file, whose failure to open is fatal to the audio.
pub fn open_music_file(
    path: &Path,
    looped: bool,
) -> Result<StreamingSoundData<FromFileError>, AudioError> {
    open_stream(path, looped).map_err(|source| AudioError::MusicFile {
        path: path.to_path_buf(),
        source,
    })
}

#[derive(Debug)]
pub struct Playing {
    handle: StreamingSoundHandle<FromFileError>,
    path: PathBuf,
    file_key: String,
    /// Whether the event log has been told that the sound stopped.
    stop_recorded: bool,
}

impl Playing {
    #[cfg(test)]
    pub(super) fn file_name(&self) -> String {
        self.path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    pub fn state(&self) -> PlaybackState {
        self.handle.state()
    }

    pub fn position(&self) -> f64 {
        self.handle.position()
    }

    fn stop(&mut self, fade: Duration) {
        self.handle.stop(fade_tween(fade));
    }

    /// A decode error the stream hit while playing; fatal.
    pub fn take_error(&mut self) -> Option<AudioError> {
        self.handle
            .pop_error()
            .map(|source| AudioError::MusicStream {
                path: self.path.clone(),
                source,
            })
    }
}

pub struct MusicOutput {
    track: TrackHandle,
    audio_dir: PathBuf,
    events: AudioEventRecorder,
    /// Earlier sounds that are still fading out; their errors are polled until they stop.
    retiring: Vec<Playing>,
}

impl MusicOutput {
    pub fn new<B: AudioBackend>(
        manager: &mut AudioManager<B>,
        audio_dir: PathBuf,
    ) -> Result<Self, AudioError> {
        Ok(Self {
            track: manager.add_sub_track(TrackBuilder::new())?,
            audio_dir,
            events: AudioEventRecorder::default(),
            retiring: Vec::new(),
        })
    }

    pub fn set_events(&mut self, events: AudioEventRecorder) {
        self.events = events;
    }

    /// Starts the sound and records that it started, or why it could not.
    pub fn play(&mut self, path: &Path, settings: SoundSettings) -> Result<Playing, AudioError> {
        let file_key = self.file_key(path);
        match self.start(path, settings) {
            Ok(handle) => {
                self.events.record_with(|| {
                    AudioEvent::new(EventKind::MusicStart)
                        .with_file(&file_key)
                        .with_gain(settings.volume.0)
                        .with_rate(1.0)
                });
                Ok(Playing {
                    handle,
                    path: path.to_path_buf(),
                    file_key,
                    stop_recorded: false,
                })
            }
            Err(error) => {
                self.record_failure(&file_key, &error);
                Err(error)
            }
        }
    }

    fn start(
        &mut self,
        path: &Path,
        settings: SoundSettings,
    ) -> Result<StreamingSoundHandle<FromFileError>, AudioError> {
        let data = open_music_file(path, settings.looped)?
            .volume(settings.volume)
            .fade_in_tween(fade_tween(settings.fade_in));
        self.track
            .play(data)
            .map_err(|source| AudioError::MusicPlayback {
                path: path.to_path_buf(),
                source,
            })
    }

    /// The path below the audio folder with forward slashes, as the sound files are keyed.
    fn file_key(&self, path: &Path) -> String {
        path.strip_prefix(&self.audio_dir)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    }

    fn record_failure(&self, file_key: &str, error: &AudioError) {
        self.events.record_with(|| {
            AudioEvent::new(EventKind::Fail)
                .with_file(file_key)
                .with_reason(error)
        });
    }

    /// Fades the sound out over `fade`; the caller keeps it until it has stopped.
    pub fn stop(&mut self, sound: &mut Playing, fade: Duration) {
        let audible = sound.state() != PlaybackState::Stopped;
        sound.stop(fade);
        record_stop(&self.events, sound, audible.then_some(fade));
    }

    /// Fades the sounds out over `fade` and keeps them until they have stopped.
    pub fn fade_out(&mut self, sounds: impl IntoIterator<Item = Playing>, fade: Duration) {
        for mut sound in sounds {
            self.stop(&mut sound, fade);
            self.retiring.push(sound);
        }
    }

    /// Keeps sounds that need no stop command, such as one that ended by itself, so their errors
    /// are still polled.
    pub fn retire(&mut self, sounds: impl IntoIterator<Item = Playing>) {
        for mut sound in sounds {
            record_ended(&self.events, &mut sound);
            self.retiring.push(sound);
        }
    }

    /// Polls every sound for a decode error: the live ones given and the retiring ones. An error
    /// is recorded as a failure of the sound it came from.
    pub fn check<'a>(
        &mut self,
        live: impl IntoIterator<Item = &'a mut Playing>,
    ) -> Result<(), AudioError> {
        if let Some((file_key, error)) =
            first_error(live).or_else(|| first_error(&mut self.retiring))
        {
            self.record_failure(&file_key, &error);
            return Err(error);
        }
        for sound in &mut self.retiring {
            record_ended(&self.events, sound);
        }
        self.retiring
            .retain(|sound| sound.state() != PlaybackState::Stopped);
        Ok(())
    }
    #[cfg(test)]
    pub fn retiring_count(&self) -> usize {
        self.retiring.len()
    }
}

/// Records the stop of a sound once, with its fade; `None` for a sound that ended by itself.
fn record_stop(events: &AudioEventRecorder, sound: &mut Playing, fade: Option<Duration>) {
    if std::mem::replace(&mut sound.stop_recorded, true) {
        return;
    }
    events.record_with(|| {
        let event = AudioEvent::new(EventKind::MusicStop).with_file(&sound.file_key);
        match fade {
            Some(fade) => event.with_fade(fade),
            None => event,
        }
    });
}

fn record_ended(events: &AudioEventRecorder, sound: &mut Playing) {
    if sound.state() == PlaybackState::Stopped {
        record_stop(events, sound, None);
    }
}

fn first_error<'a>(
    sounds: impl IntoIterator<Item = &'a mut Playing>,
) -> Option<(String, AudioError)> {
    sounds.into_iter().find_map(|sound| {
        let error = sound.take_error()?;
        Some((sound.file_key.clone(), error))
    })
}
