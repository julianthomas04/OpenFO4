use kira::backend::{Backend, Renderer};

use crate::audio::AudioBackend;
use crate::audio::backend::StreamError;

/// A backend whose device never opens, for the path of a machine without audio.
pub struct NoDeviceBackend;

impl Backend for NoDeviceBackend {
    type Settings = ();
    type Error = ();

    fn setup(_settings: (), _internal_buffer_size: usize) -> Result<(Self, u32), ()> {
        Err(())
    }

    fn start(&mut self, _renderer: Renderer) -> Result<(), ()> {
        Ok(())
    }
}

impl AudioBackend for NoDeviceBackend {
    fn describe_setup_error(_error: &()) -> String {
        "there is no audio device".to_string()
    }

    fn pop_stream_error(&mut self) -> Option<StreamError> {
        None
    }

    fn stream_errors_discarded(&self) -> u64 {
        0
    }
}
