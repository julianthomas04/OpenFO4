//! `AudioSystem::open_with`, the wiring behind `open_default`: what a device and the requested
//! diagnostics files do to each other.

use std::path::Path;
use std::time::Duration;

use kira::AudioManagerSettings;
use kira::backend::mock::{MockBackend, MockBackendSettings};
use kira::track::MainTrackBuilder;

use super::test_support::{
    HALF_SECOND_SAMPLES, MockAudio, NoDeviceBackend, SAMPLE_RATE, SharedBuffer, render_buffer,
    sine_flac, write_audio_file,
};
use super::{AudioDiagnostics, AudioError, AudioSystem, MenuMusicSettings};
use crate::game_flow::Phase;

const MENU_FILE: &str = "music/special/mus_maintheme.flac";

fn menu_settings(enabled: bool) -> MenuMusicSettings {
    MenuMusicSettings {
        enabled,
        file: "\\Data\\Music\\Special\\MUS_MainTheme.xwm".to_string(),
        fade: Duration::from_millis(100),
        attenuation_millibels: 300,
    }
}

fn install() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    write_audio_file(
        root.path(),
        MENU_FILE,
        &sine_flac(SAMPLE_RATE, HALF_SECOND_SAMPLES),
    );
    root
}

fn diagnostics(dir: &Path) -> AudioDiagnostics {
    AudioDiagnostics {
        event_log: Some(dir.join("events.jsonl")),
        mix_wav: Some(dir.join("mix.wav")),
    }
}

fn open_mock(
    root: &Path,
    enabled: bool,
    diagnostics: &AudioDiagnostics,
) -> Result<Option<MockAudio>, AudioError> {
    AudioSystem::open_with(
        |main_track_builder: MainTrackBuilder| AudioManagerSettings {
            backend_settings: MockBackendSettings {
                sample_rate: SAMPLE_RATE,
            },
            main_track_builder,
            ..AudioManagerSettings::<MockBackend>::default()
        },
        root,
        menu_settings(enabled),
        diagnostics,
    )
}

#[test]
fn without_a_device_no_diagnostics_file_is_created_and_the_ignoring_is_warned_about() {
    let root = install();
    let out = tempfile::tempdir().unwrap();
    let log = SharedBuffer::default();
    let _guard = log.capture("openfo4=warn");

    let audio = AudioSystem::<NoDeviceBackend>::open_with(
        |main_track_builder| AudioManagerSettings {
            main_track_builder,
            ..AudioManagerSettings::<NoDeviceBackend>::default()
        },
        root.path(),
        menu_settings(false),
        &diagnostics(out.path()),
    )
    .unwrap();

    assert!(audio.is_none());
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);
    let logged = log.drain();
    assert!(
        logged.contains("audio diagnostics ignored: no audio device"),
        "{logged}"
    );
}

#[test]
fn without_a_device_and_without_diagnostics_nothing_is_warned_about() {
    let root = install();
    let log = SharedBuffer::default();
    let _guard = log.capture("openfo4=warn");

    let audio = AudioSystem::<NoDeviceBackend>::open_with(
        |main_track_builder| AudioManagerSettings {
            main_track_builder,
            ..AudioManagerSettings::<NoDeviceBackend>::default()
        },
        root.path(),
        menu_settings(false),
        &AudioDiagnostics::default(),
    )
    .unwrap();

    assert!(audio.is_none());
    assert!(!log.drain().contains("diagnostics"));
}

#[test]
fn with_a_device_both_files_exist_once_it_is_open() {
    let root = install();
    let out = tempfile::tempdir().unwrap();
    let diagnostics = diagnostics(out.path());

    let audio = open_mock(root.path(), false, &diagnostics)
        .unwrap()
        .unwrap();

    assert!(diagnostics.mix_wav.as_ref().unwrap().exists());
    drop(audio);
    assert!(diagnostics.event_log.as_ref().unwrap().exists());
}

#[test]
fn the_files_being_written_are_named_in_the_log() {
    let root = install();
    let out = tempfile::tempdir().unwrap();
    let diagnostics = diagnostics(out.path());
    let log = SharedBuffer::default();
    let _guard = log.capture("openfo4=info");

    let _audio = open_mock(root.path(), false, &diagnostics)
        .unwrap()
        .unwrap();

    let logged = log.drain();
    assert!(logged.contains("events.jsonl"), "{logged}");
    assert!(logged.contains("mix.wav"), "{logged}");
}

#[test]
fn music_started_before_the_first_rendered_block_is_written_after_the_start_line() {
    let root = install();
    let out = tempfile::tempdir().unwrap();
    let diagnostics = diagnostics(out.path());
    let mut audio = open_mock(root.path(), true, &diagnostics).unwrap().unwrap();
    let events = diagnostics.event_log.clone().unwrap();

    audio.sync(Phase::MainMenu).unwrap();
    assert_eq!(std::fs::read_to_string(&events).unwrap(), "", "nothing yet");

    render_buffer(&mut audio);
    audio.sync(Phase::MainMenu).unwrap();

    let text = std::fs::read_to_string(&events).unwrap();
    let lines: Vec<serde_json::Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert_eq!(lines[0]["record"], "audio.start");
    assert!(lines[0]["unix_ns"].is_u64(), "{text}");
    assert_eq!(lines[0]["sample_rate"], SAMPLE_RATE);
    assert_eq!(lines[1]["kind"], "music_start");
    assert_eq!(lines[1]["sample_frame"], 0);
}

#[test]
fn an_event_log_that_cannot_be_created_is_a_startup_error() {
    let root = install();
    let out = tempfile::tempdir().unwrap();
    let diagnostics = AudioDiagnostics {
        event_log: Some(out.path().join("missing").join("events.jsonl")),
        mix_wav: None,
    };

    let error = open_mock(root.path(), false, &diagnostics).err().unwrap();

    assert!(matches!(error, AudioError::EventLog(_)), "{error}");
}

#[test]
fn a_mix_recording_that_cannot_be_created_is_a_startup_error() {
    let root = install();
    let out = tempfile::tempdir().unwrap();
    let diagnostics = AudioDiagnostics {
        event_log: None,
        mix_wav: Some(out.path().join("missing").join("mix.wav")),
    };

    let error = open_mock(root.path(), false, &diagnostics).err().unwrap();

    assert!(matches!(error, AudioError::MixRecording(_)), "{error}");
}
