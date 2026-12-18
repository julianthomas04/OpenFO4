//! The audio clock: how many sample frames the main track has rendered, counted on the audio
//! thread. Events and the WAV recording are both stamped in these frames, so the two line up
//! sample for sample, whatever the game's own frame times are.
//!
//! The clock also keeps the Unix time of the first rendered chunk and the sample rate, so
//! `start_unix_ns + frame / sample_rate` is the wall time a frame was rendered at. kira renders
//! one device callback as several chunks, and the time is taken at the first of them, so it can
//! be off by up to one device callback. Two more errors are not measured here: the output latency between a block being rendered and
//! being heard (at least one backend buffer), and, for an event, the command latency between the
//! engine asking for a sound and the next block that starts it (up to one backend buffer).

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use kira::Frame;
use kira::effect::{Effect, EffectBuilder};
use kira::info::Info;

#[derive(Default)]
struct ClockState {
    frames: AtomicU64,
    sample_rate: AtomicU32,
    /// 0 until the first block is rendered.
    start_unix_ns: AtomicU64,
}

/// Reads the audio clock. Cloning gives another reader of the same clock.
#[derive(Clone, Default)]
pub struct AudioClock(Arc<ClockState>);

impl AudioClock {
    /// The clock and the effect that drives it; the effect goes first on the main track.
    pub fn new() -> (ClockBuilder, Self) {
        let clock = Self::default();
        (ClockBuilder(clock.clone()), clock)
    }

    /// A clock that has started at the given rate without any effect driving it, for tests of
    /// what is stamped by a clock.
    #[cfg(any(test, feature = "test-support"))]
    pub fn started(sample_rate: u32) -> Self {
        let clock = Self::default();
        clock.0.sample_rate.store(sample_rate, Ordering::Relaxed);
        clock.0.start_unix_ns.store(1, Ordering::Release);
        clock
    }

    /// The sample frames rendered so far.
    pub fn frames(&self) -> u64 {
        self.0.frames.load(Ordering::Acquire)
    }

    /// `None` until the backend has told the rate.
    pub fn sample_rate(&self) -> Option<u32> {
        Some(self.0.sample_rate.load(Ordering::Relaxed)).filter(|rate| *rate > 0)
    }

    /// The Unix time in nanoseconds at which the first block was rendered; `None` until it was.
    pub fn start_unix_ns(&self) -> Option<u64> {
        Some(self.0.start_unix_ns.load(Ordering::Acquire)).filter(|ns| *ns > 0)
    }

    /// `frames` in seconds; `None` while the rate is not known.
    pub fn seconds(&self, frames: u64) -> Option<f64> {
        self.sample_rate()
            .map(|rate| frames as f64 / f64::from(rate))
    }
}

pub struct ClockBuilder(AudioClock);

impl EffectBuilder for ClockBuilder {
    type Handle = ();

    fn build(self) -> (Box<dyn Effect>, Self::Handle) {
        (Box::new(ClockEffect(self.0)), ())
    }
}

struct ClockEffect(AudioClock);

impl Effect for ClockEffect {
    fn init(&mut self, sample_rate: u32, _internal_buffer_size: usize) {
        self.0.0.sample_rate.store(sample_rate, Ordering::Relaxed);
    }

    fn on_change_sample_rate(&mut self, sample_rate: u32) {
        self.0.0.sample_rate.store(sample_rate, Ordering::Relaxed);
    }

    fn process(&mut self, input: &mut [Frame], _dt: f64, _info: &Info) {
        let state = &self.0.0;
        if state.start_unix_ns.load(Ordering::Relaxed) == 0 {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .and_then(|elapsed| u64::try_from(elapsed.as_nanos()).ok())
                .unwrap_or(1)
                .max(1);
            state.start_unix_ns.store(nanos, Ordering::Release);
        }
        state
            .frames
            .fetch_add(input.len() as u64, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use kira::backend::mock::MockBackendSettings;
    use kira::track::MainTrackBuilder;
    use kira::{AudioManager, AudioManagerSettings};

    use super::*;
    use crate::audio::test_support::{SAMPLE_RATE, render_manager_buffer};

    #[test]
    fn the_clock_counts_the_rendered_frames_and_knows_the_rate_and_the_first_block() {
        let (builder, clock) = AudioClock::new();
        let settings = AudioManagerSettings {
            backend_settings: MockBackendSettings {
                sample_rate: SAMPLE_RATE,
            },
            main_track_builder: MainTrackBuilder::new().with_effect(builder),
            ..AudioManagerSettings::default()
        };
        let mut manager = AudioManager::new(settings).unwrap();
        assert_eq!((clock.frames(), clock.start_unix_ns()), (0, None));
        let before = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();

        render_manager_buffer(&mut manager);
        render_manager_buffer(&mut manager);

        let after = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        assert_eq!(clock.sample_rate(), Some(SAMPLE_RATE));
        assert_eq!(clock.frames() % 128, 0);
        assert!(clock.frames() >= 256);
        let start = u128::from(clock.start_unix_ns().unwrap());
        assert!((before.as_nanos()..=after.as_nanos()).contains(&start));
        assert_eq!(
            clock.seconds(u64::from(SAMPLE_RATE)),
            Some(1.0),
            "one second of frames"
        );
    }
}
