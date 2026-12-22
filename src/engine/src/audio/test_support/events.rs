use std::sync::{Arc, Mutex, PoisonError};

use crate::audio::events::{
    AudioEvent, AudioEventSink, AudioGap, AudioStart, EventKind, EventSinkError,
};

#[derive(Default)]
struct Recorded {
    start: Option<AudioStart>,
    events: Vec<AudioEvent>,
    gaps: Vec<AudioGap>,
}

/// An event sink that keeps what it is given in memory.
pub struct MemorySink(Arc<Mutex<Recorded>>);

/// Reads what a [`MemorySink`] was given.
#[derive(Clone)]
pub struct RecordedEvents(Arc<Mutex<Recorded>>);

pub fn memory_sink() -> (MemorySink, RecordedEvents) {
    let shared = Arc::new(Mutex::new(Recorded::default()));
    (MemorySink(shared.clone()), RecordedEvents(shared))
}

fn lock(shared: &Mutex<Recorded>) -> std::sync::MutexGuard<'_, Recorded> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

impl AudioEventSink for MemorySink {
    fn begin(&mut self, start: AudioStart) -> Result<(), EventSinkError> {
        lock(&self.0).start = Some(start);
        Ok(())
    }

    fn record(&mut self, event: &AudioEvent) -> Result<(), EventSinkError> {
        lock(&self.0).events.push(event.clone());
        Ok(())
    }

    fn record_gap(&mut self, gap: &AudioGap) -> Result<(), EventSinkError> {
        lock(&self.0).gaps.push(*gap);
        Ok(())
    }
}

impl RecordedEvents {
    pub fn start(&self) -> Option<AudioStart> {
        lock(&self.0).start.clone()
    }

    pub fn events(&self) -> Vec<AudioEvent> {
        lock(&self.0).events.clone()
    }

    pub fn gaps(&self) -> Vec<AudioGap> {
        lock(&self.0).gaps.clone()
    }

    pub fn kinds(&self) -> Vec<EventKind> {
        lock(&self.0)
            .events
            .iter()
            .map(|event| event.kind)
            .collect()
    }
}
