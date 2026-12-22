//! The record of what the engine plays: one `AudioEvent` per sound started, stopped or failed, in
//! the order and at the audio-clock time it happened. Where the events go is a sink's business
//! (`AudioEventSink`); without a sink nothing is built and nothing is written.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::clock::AudioClock;
use super::sound_resolve::LayerPlay;
use crate::assets::db::sound_catalog::SoundDescriptor;

/// What happened to a sound. Kinds are added as the engine learns to do more; a reader of the
/// written file has to skip a kind it does not know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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

/// The sound descriptor a sound was resolved from. The keys are shared, so that copying the
/// identity along with a resolved sound, every frame for a weather loop, allocates nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DescriptorId {
    pub form_key: Arc<str>,
    pub editor_id: Option<Arc<str>>,
}

impl DescriptorId {
    pub fn new(form_key: impl Into<Arc<str>>, editor_id: Option<Arc<str>>) -> Self {
        Self {
            form_key: form_key.into(),
            editor_id,
        }
    }

    pub fn of(descriptor: &SoundDescriptor) -> Self {
        Self::new(
            descriptor.form_key.as_str(),
            descriptor.editor_id.as_deref().map(Arc::from),
        )
    }
}

/// One thing the engine did with a sound. Every field a kind does not use stays `None` and is left
/// out of the written record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioEvent {
    /// The sample frames the audio had rendered when the event was recorded (see
    /// `audio::clock`): the sound starts in the block that follows, so this is early by up to
    /// one backend buffer. The same count indexes the frames of the WAV recording.
    pub sample_frame: u64,
    /// `sample_frame` in seconds; `None` while the sample rate is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_s: Option<f64>,
    /// How many game frames the audio had run when the event was recorded; 0 before the first.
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
    /// An event with its clock fields still to be set by the recorder.
    pub fn new(kind: EventKind) -> Self {
        Self {
            sample_frame: 0,
            time_s: None,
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

    /// A sound that failed: the file and why, to which the caller adds what else it knows.
    pub fn failed(file_key: &str, reason: &impl ToString) -> Self {
        Self::new(EventKind::Fail)
            .with_file(file_key)
            .with_reason(reason)
    }

    #[must_use]
    pub fn with_descriptor(mut self, descriptor: &DescriptorId) -> Self {
        self.descriptor_editor_id = descriptor.editor_id.as_deref().map(str::to_string);
        self.descriptor_form_key = Some(descriptor.form_key.to_string());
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

/// The reference of the clock the events are stamped by, written once, before the first event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioStart {
    /// The Unix time in nanoseconds at which the first chunk was rendered (see `audio::clock`);
    /// `None` only when `note` says why.
    pub unix_ns: Option<u64>,
    pub sample_rate: Option<u32>,
    /// Set when the reference could not be given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// A stretch of the audio the mix recording could not capture and holds as silence instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioGap {
    /// The audio clock's sample frame where the stretch begins.
    pub sample_frame: u64,
    pub frames: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum EventSinkError {
    #[error("cannot write the audio event log {path}: {source}")]
    Io { path: PathBuf, source: io::Error },
    #[error("cannot encode an audio event: {0}")]
    Encode(#[from] serde_json::Error),
}

/// Where the events go. `begin` is called once, before the first event.
pub trait AudioEventSink: Send {
    fn begin(&mut self, start: AudioStart) -> Result<(), EventSinkError>;
    fn record(&mut self, event: &AudioEvent) -> Result<(), EventSinkError>;
    fn record_gap(&mut self, gap: &AudioGap) -> Result<(), EventSinkError>;
}

/// How many events wait for the first rendered chunk. The game starts its music on its first
/// frame, before the backend has rendered anything, so a few events normally wait for a few
/// milliseconds; more than this means the audio is not rendering at all.
const MAX_WAITING_EVENTS: usize = 1024;

const NO_BLOCK_NOTE: &str = "the audio had rendered nothing when the recording ended";

struct SinkState {
    sink: Box<dyn AudioEventSink>,
    begun: bool,
    /// Events recorded before the clock started, in order.
    waiting: Vec<AudioEvent>,
    /// Events that did not fit in `waiting`.
    lost: u64,
}

impl SinkState {
    fn new(sink: Box<dyn AudioEventSink>) -> Self {
        Self {
            sink,
            begun: false,
            waiting: Vec::new(),
            lost: 0,
        }
    }

    /// Begins the sink once the clock has started, or when `force` is set with the reason the
    /// clock never did, and writes the events that waited.
    fn begin_if_ready(&mut self, clock: &AudioClock, failures: &AtomicU64, force: bool) {
        let unix_ns = clock.start_unix_ns();
        if self.begun || (!force && unix_ns.is_none()) {
            return;
        }
        self.begun = true;
        let start = AudioStart {
            unix_ns,
            sample_rate: clock.sample_rate(),
            note: unix_ns.is_none().then(|| NO_BLOCK_NOTE.to_string()),
        };
        note(failures, self.sink.begin(start));
        if self.lost > 0 {
            tracing::error!(
                "{} audio events were lost: the audio rendered nothing while {MAX_WAITING_EVENTS} \
                 events were recorded",
                self.lost
            );
        }
        for event in std::mem::take(&mut self.waiting) {
            note(failures, self.sink.record(&event));
        }
    }
}

/// Counts a failed write and logs the first one in full.
fn note(failures: &AtomicU64, result: Result<(), EventSinkError>) {
    if let Err(error) = result
        && failures.fetch_add(1, Ordering::Relaxed) == 0
    {
        tracing::error!("cannot record audio events, later failures are only counted: {error}");
    }
}

struct Shared {
    sink: Mutex<SinkState>,
    clock: AudioClock,
    frame: AtomicU64,
    failures: AtomicU64,
}

impl Drop for Shared {
    fn drop(&mut self) {
        let state = self.sink.get_mut().unwrap_or_else(PoisonError::into_inner);
        state.begin_if_ready(&self.clock, &self.failures, true);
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
    /// A recorder that writes to `sink`, stamping events by `clock`. The sink is begun, with the
    /// clock's reference, once the clock has started; events wait until then.
    pub fn new(sink: Box<dyn AudioEventSink>, clock: AudioClock) -> Self {
        Self {
            shared: Some(Arc::new(Shared {
                sink: Mutex::new(SinkState::new(sink)),

                clock,
                frame: AtomicU64::new(0),
                failures: AtomicU64::new(0),
            })),
        }
    }

    /// Counts one more game frame, and lets the events that wait out if the clock has started;
    /// call once per frame.
    pub fn advance(&self) {
        if let Some(shared) = &self.shared {
            shared.frame.fetch_add(1, Ordering::Relaxed);
            let mut state = shared.sink.lock().unwrap_or_else(PoisonError::into_inner);
            state.begin_if_ready(&shared.clock, &shared.failures, false);
        }
    }

    /// Records a gap of the mix recording. Gaps are found while the recording is written, so they
    /// do not follow the events in time; they carry the sample frame to be sorted by.
    pub fn record_gap(&self, gap: AudioGap) {
        let Some(shared) = &self.shared else {
            return;
        };
        let mut state = shared.sink.lock().unwrap_or_else(PoisonError::into_inner);
        state.begin_if_ready(&shared.clock, &shared.failures, false);
        if state.begun {
            note(&shared.failures, state.sink.record_gap(&gap));
        } else {
            state.lost += 1;
        }
    }

    /// Records the event `build` makes, stamped with the audio clock and the game frame. Without
    /// a sink `build` is not called. A write that fails is logged, the first one in full.
    pub fn record_with(&self, build: impl FnOnce() -> AudioEvent) {
        let Some(shared) = &self.shared else {
            return;
        };
        let mut event = build();
        event.sample_frame = shared.clock.frames();
        event.time_s = shared.clock.seconds(event.sample_frame);
        event.frame = shared.frame.load(Ordering::Relaxed);
        let mut state = shared.sink.lock().unwrap_or_else(PoisonError::into_inner);
        state.begin_if_ready(&shared.clock, &shared.failures, false);
        if state.begun {
            note(&shared.failures, state.sink.record(&event));
        } else if state.waiting.len() < MAX_WAITING_EVENTS {
            state.waiting.push(event);
        } else {
            state.lost += 1;
        }
    }
}
