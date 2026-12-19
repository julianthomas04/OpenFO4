//! The audio events as a file of JSON lines. The first line is the audio start (`audio.start`,
//! the Unix time of the first rendered block and the sample rate, see `audio::clock`), every other
//! line one event (`event`) or one gap of the mix recording (`audio.gap`, see `audio::wav_tap`).

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::events::{AudioEvent, AudioEventSink, AudioGap, AudioStart, EventSinkError};

#[derive(Serialize)]
#[serde(tag = "record")]
enum Line<'a> {
    #[serde(rename = "audio.start")]
    Start(AudioStart),
    #[serde(rename = "event")]
    Event(&'a AudioEvent),
    #[serde(rename = "audio.gap")]
    Gap(&'a AudioGap),
}

pub struct JsonlSink {
    path: PathBuf,
    file: File,
}

impl JsonlSink {
    /// Creates the file, replacing one that is there.
    pub fn create(path: &Path) -> Result<Self, EventSinkError> {
        let file = File::create(path).map_err(|source| EventSinkError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Ok(Self {
            path: path.to_path_buf(),
            file,
        })
    }

    /// One write per line, so a line is never cut in two and what was recorded survives a crash.
    fn write_line(&mut self, line: &Line) -> Result<(), EventSinkError> {
        let mut bytes = serde_json::to_vec(line)?;
        bytes.push(b'\n');
        self.file
            .write_all(&bytes)
            .map_err(|source| EventSinkError::Io {
                path: self.path.clone(),
                source,
            })
    }
}

impl AudioEventSink for JsonlSink {
    fn begin(&mut self, start: AudioStart) -> Result<(), EventSinkError> {
        self.write_line(&Line::Start(start))
    }

    fn record(&mut self, event: &AudioEvent) -> Result<(), EventSinkError> {
        self.write_line(&Line::Event(event))
    }

    fn record_gap(&mut self, gap: &AudioGap) -> Result<(), EventSinkError> {
        self.write_line(&Line::Gap(gap))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::audio::events::{DescriptorId, EventKind};

    fn read_lines(path: &Path) -> Vec<Value> {
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn the_first_line_is_the_audio_start_and_events_follow_one_per_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        let mut sink = JsonlSink::create(&path).unwrap();
        let mut play = AudioEvent::new(EventKind::Play);
        play.time_s = Some(1.5);
        play.frame = 90;

        sink.begin(AudioStart {
            unix_ns: Some(42),
            sample_rate: Some(8000),
            note: None,
        })
        .unwrap();
        sink.record(&play).unwrap();
        sink.record(&AudioEvent::new(EventKind::MusicStop)).unwrap();

        let lines = read_lines(&path);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0]["record"], "audio.start");
        assert_eq!(lines[0]["unix_ns"], 42);
        assert_eq!(lines[0]["sample_rate"], 8000);
        assert_eq!(lines[1]["record"], "event");
        assert_eq!(lines[1]["kind"], "play");
        assert_eq!(lines[2]["kind"], "music_stop");
    }

    #[test]
    fn a_gap_is_one_line_with_its_position_and_length() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        let mut sink = JsonlSink::create(&path).unwrap();

        sink.record_gap(&AudioGap {
            sample_frame: 62880,
            frames: 1200,
        })
        .unwrap();

        let lines = read_lines(&path);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0]["record"], "audio.gap");
        assert_eq!(lines[0]["sample_frame"], 62880);
        assert_eq!(lines[0]["frames"], 1200);
    }

    #[test]
    fn an_event_survives_the_round_trip_and_unused_fields_are_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        let mut sink = JsonlSink::create(&path).unwrap();
        let mut event = AudioEvent::new(EventKind::LoopStart)
            .with_descriptor(&DescriptorId::new(
                "0016D8:Fallout4.esm",
                Some("OBJLever".into()),
            ))
            .with_file("sound/fx/obj/lever.flac")
            .with_gain(-12.5)
            .with_rate(0.75);
        event.sample_frame = 26_000;
        event.time_s = Some(3.25);
        event.frame = 195;
        event.position = Some([1.0, -2.0, 3.5]);
        event.instance_id = Some(7);
        event.source_ref = Some("00ABCD:Fallout4.esm".to_string());

        sink.record(&event).unwrap();

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("reason"), "{text}");
        assert!(!text.contains("fade_s"), "{text}");
        let parsed: AudioEvent = serde_json::from_str(text.trim_end()).unwrap();
        assert_eq!(parsed, event);
    }

    #[test]
    fn a_file_that_cannot_be_created_is_an_error_naming_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing").join("events.jsonl");

        let error = JsonlSink::create(&path).err().unwrap();

        assert!(
            matches!(&error, EventSinkError::Io { path: named, .. } if *named == path),
            "{error}"
        );
    }
}
