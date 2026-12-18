//! The record of what the engine plays: one `AudioEvent` per sound started, stopped or failed, in
//! the order and at the audio-clock time it happened. Where the events go is a sink's business
//! (`AudioEventSink`); without a sink nothing is built and nothing is written.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, SystemTimeError, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::sound_resolve::LayerPlay;
use crate::assets::db::sound_catalog::SoundDescriptor;

const NANOS_PER_SECOND: f64 = 1_000_000_000.0;

/// What happened to a sound. More kinds are added as the engine learns to do more; readers match
/// on the name and skip kinds they do not know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum EventKind {
    /// A one-shot sound started.
    Play,
    /// A looping sound started.
    LoopStart,
    /// A sound that is not music was stopped.
    Stop,
    /// A playing sound moves to a new gain.
    Volume,
    MusicStart,
    /// A music sound stopped, by a fade out or by reaching its end.
    MusicStop,
    /// A sound could not be started, kept playing or decoded.
    Fail,
}

/// The sound descriptor a sound was resolved from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DescriptorId {
    pub form_key: String,
    pub editor_id: Option<String>,
}

impl DescriptorId {
    pub fn new(form_key: impl Into<String>, editor_id: Option<String>) -> Self {
        Self {
            form_key: form_key.into(),
            editor_id,
        }
    }

    pub fn of(descriptor: &SoundDescriptor) -> Self {
        Self::new(descriptor.form_key.clone(), descriptor.editor_id.clone())
    }
}

/// One thing the engine did with a sound. Every field a kind does not use stays `None` and is left
/// out of the written record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioEvent {
    /// The audio clock, in seconds, when the event was recorded; the clock advances once per
    /// frame, so every event of a frame has the same time.
    pub time_s: f64,
    /// How many frames the audio had run when the event was recorded; 0 before the first.
    pub frame: u64,
    pub kind: EventKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub descriptor_editor_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub descriptor_form_key: Option<String>,
    /// The sound file below the audio folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gain_db: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playback_rate: Option<f64>,
    /// Where the sound is in the world; set for sounds that have a position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[f32; 3]>,
    /// The id a script or the engine knows the playing sound by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<u64>,
    /// The form key of the reference the sound comes from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<String>,
    /// Why a sound failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The fade a stop took, in seconds; a stop without it was no fade, or the sound ended itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade_s: Option<f64>,
}

impl AudioEvent {
    /// An event with its time and frame still to be set by the recorder.
    pub fn new(kind: EventKind) -> Self {
        Self {
            time_s: 0.0,
            frame: 0,
            kind,
            descriptor_editor_id: None,
            descriptor_form_key: None,
            file_key: None,
            gain_db: None,
            playback_rate: None,
            position: None,
            instance_id: None,
            source_ref: None,
            reason: None,
            fade_s: None,
        }
    }

    /// An event of `kind` for a resolved layer: its descriptor, file, gain and pitch.
    pub fn of_layer(kind: EventKind, layer: &LayerPlay) -> Self {
        Self::new(kind)
            .with_descriptor(&layer.descriptor)
            .with_file(&layer.file_key)
            .with_gain(layer.mix.gain_db)
            .with_rate(layer.mix.playback_rate)
    }

    #[must_use]
    pub fn with_descriptor(mut self, descriptor: &DescriptorId) -> Self {
        self.descriptor_editor_id.clone_from(&descriptor.editor_id);
        self.descriptor_form_key = Some(descriptor.form_key.clone());
        self
    }

    #[must_use]
    pub fn with_file(mut self, file_key: &str) -> Self {
        self.file_key = Some(file_key.to_string());
        self
    }

    #[must_use]
    pub fn with_gain(mut self, gain_db: f32) -> Self {
        self.gain_db = Some(gain_db);
        self
    }

    #[must_use]
    pub fn with_rate(mut self, playback_rate: f64) -> Self {
        self.playback_rate = Some(playback_rate);
        self
    }

    #[must_use]
    pub fn with_fade(mut self, fade: Duration) -> Self {
        self.fade_s = Some(fade.as_secs_f64());
        self
    }

    #[must_use]
    pub fn with_reason(mut self, reason: &impl ToString) -> Self {
        self.reason = Some(reason.to_string());
        self
    }
}

/// When the audio clock was at zero, as Unix time, for lining the events up with a recording made
/// beside the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioStart {
    pub unix_ns: u64,
}

impl AudioStart {
    pub fn now() -> Result<Self, EventSinkError> {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        Ok(Self {
            unix_ns: u64::try_from(nanos).map_err(|_| EventSinkError::ClockRange)?,
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum EventSinkError {
    #[error("cannot write the audio event log {path}: {source}")]
    Io { path: PathBuf, source: io::Error },
    #[error("cannot encode an audio event: {0}")]
    Encode(#[from] serde_json::Error),
    #[error("the system clock is before the Unix epoch: {0}")]
    Clock(#[from] SystemTimeError),
    #[error("the Unix time in nanoseconds does not fit in 64 bits")]
    ClockRange,
}

/// Where the events go. `begin` is called once, before the first event.
pub trait AudioEventSink: Send {
    fn begin(&mut self, start: AudioStart) -> Result<(), EventSinkError>;
    fn record(&mut self, event: &AudioEvent) -> Result<(), EventSinkError>;
}

struct Shared {
    sink: Mutex<Box<dyn AudioEventSink>>,
    clock_ns: AtomicU64,
    frame: AtomicU64,
    failures: AtomicU64,
}

impl Drop for Shared {
    fn drop(&mut self) {
        let failures = *self.failures.get_mut();
        if failures > 0 {
            tracing::error!("{failures} audio events could not be written");
        }
    }
}

/// What every place that starts or stops a sound reports to. Cloning gives another handle to the
/// same sink; the default recorder has no sink and does nothing.
#[derive(Clone, Default)]
pub struct AudioEventRecorder {
    shared: Option<Arc<Shared>>,
}

impl AudioEventRecorder {
    /// A recorder that writes to `sink`, with the audio clock at zero now.
    pub fn new(mut sink: Box<dyn AudioEventSink>) -> Result<Self, EventSinkError> {
        sink.begin(AudioStart::now()?)?;
        Ok(Self {
            shared: Some(Arc::new(Shared {
                sink: Mutex::new(sink),
                clock_ns: AtomicU64::new(0),
                frame: AtomicU64::new(0),
                failures: AtomicU64::new(0),
            })),
        })
    }

    /// Sets the audio clock and counts one more frame; call once per frame.
    pub fn advance(&self, clock: Duration) {
        if let Some(shared) = &self.shared {
            let nanos = u64::try_from(clock.as_nanos()).unwrap_or(u64::MAX);
            shared.clock_ns.store(nanos, Ordering::Relaxed);
            shared.frame.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Records the event `build` makes, stamped with the clock and the frame. Without a sink
    /// `build` is not called. A write that fails is logged, the first one in full.
    pub fn record_with(&self, build: impl FnOnce() -> AudioEvent) {
        let Some(shared) = &self.shared else {
            return;
        };
        let mut event = build();
        event.time_s = shared.clock_ns.load(Ordering::Relaxed) as f64 / NANOS_PER_SECOND;
        event.frame = shared.frame.load(Ordering::Relaxed);
        let result = shared
            .sink
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .record(&event);
        if let Err(error) = result
            && shared.failures.fetch_add(1, Ordering::Relaxed) == 0
        {
            tracing::error!("cannot record audio events, later failures are only counted: {error}");
        }
    }
}
