//! Fixtures for the audio tests: a FLAC writer, a peak meter and a driver for kira's mock
//! backend. Shared with the integration tests through the `test-support` feature.

mod audio_files;
pub mod catalog;
mod events;
mod flac;
pub mod footsteps;
pub mod item_sounds;
mod log_capture;
mod meter;
mod mock_audio;
mod no_device;
#[cfg(test)]
pub mod scene_voice;
pub mod weather;

pub use audio_files::write_audio_file;
pub use events::{MemorySink, RecordedEvents, memory_sink};
pub use flac::{
    flac_of_samples, sine_flac, sine_flac_stating_no_length, stereo_sine_flac, undecodable_flac,
};
pub use log_capture::SharedBuffer;
pub use meter::{PeakMeterBuilder, PeakReader, peak_meter};
pub use mock_audio::{
    MockAudio, mock_manager_settings, peak_when_heard, render, render_buffer, render_manager,
    render_manager_buffer, render_manager_paced, render_paced, wait_until,
};
pub use no_device::NoDeviceBackend;

pub const SAMPLE_RATE: u32 = 8000;
/// Half a second of audio at `SAMPLE_RATE`.
pub const HALF_SECOND_SAMPLES: u32 = 4000;
/// Buffers rendered after a fade-in so the meter reads the settled level.
pub const SETTLED_BUFFERS: usize = 8;
pub const SEED: u64 = 7;
