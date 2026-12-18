//! What the audio system records of the sounds it plays, through kira's mock backend.

use std::path::Path;
use std::time::Duration;

use super::event_log::JsonlSink;
use super::events::{AudioEvent, EventKind};
use super::item_sounds::{ItemSoundKind, ItemSounds};
use super::test_support::item_sounds::{
    PISTOL, PISTOL_PICKUP, PISTOL_PICKUP_FILE, all_files, catalog,
};
use super::test_support::{
    HALF_SECOND_SAMPLES, MockAudio, RecordedEvents, SAMPLE_RATE, SEED, memory_sink,
    mock_manager_settings, sine_flac, write_audio_file,
};
use super::{AudioError, AudioFrame, AudioSystem, MenuMusicSettings};
use crate::game_flow::Phase;

const FADE: Duration = Duration::from_millis(100);
const MENU_FILE: &str = "music/special/mus_maintheme.flac";

struct Rig {
    root: tempfile::TempDir,
    audio: MockAudio,
    recorded: RecordedEvents,
}

fn rig() -> Rig {
    rig_with_sink(true)
}

fn rig_with_sink(attached: bool) -> Rig {
    let root = tempfile::tempdir().unwrap();
    let sine = sine_flac(SAMPLE_RATE, HALF_SECOND_SAMPLES);
    for file in all_files().iter().map(String::as_str).chain([MENU_FILE]) {
        write_audio_file(root.path(), file, &sine);
    }
    let settings = MenuMusicSettings {
        enabled: true,
        file: "\\Data\\Music\\Special\\MUS_MainTheme.xwm".to_string(),
        fade: FADE,
        attenuation_millibels: 300,
    };
    let (manager_settings, _) = mock_manager_settings(SAMPLE_RATE);
    let mut audio = AudioSystem::new(manager_settings, root.path(), settings).unwrap();
    let sounds = ItemSounds::new(catalog(), &audio_dir(root.path()), SEED).unwrap();
    audio.set_item_sounds(sounds);
    let (sink, recorded) = memory_sink();
    if attached {
        audio.set_event_sink(Box::new(sink)).unwrap();
    }
    Rig {
        root,
        audio,
        recorded,
    }
}

fn audio_dir(root: &Path) -> std::path::PathBuf {
    root.join("audio")
}

fn frame(phase: Phase, seconds: f32) -> AudioFrame {
    AudioFrame {
        dt: Duration::from_secs_f32(seconds),
        ..AudioFrame::from(phase)
    }
}

#[test]
fn a_sound_effect_is_recorded_with_its_descriptor_file_mix_and_time() {
    let mut rig = rig();
    rig.audio.sync(frame(Phase::InGame, 0.25)).unwrap();

    rig.audio
        .play_item_sound(PISTOL, ItemSoundKind::PickUp)
        .unwrap();

    let [event] = rig.recorded.events().try_into().unwrap();
    assert_eq!(event.kind, EventKind::Play);
    assert_eq!(event.descriptor_form_key.as_deref(), Some(PISTOL_PICKUP));
    assert_eq!(event.file_key.as_deref(), Some(PISTOL_PICKUP_FILE));
    assert!(event.gain_db.is_some_and(f32::is_finite));
    assert_eq!(event.playback_rate, Some(1.0));
    assert_eq!(event.time_s, 0.25);
    assert_eq!(event.frame, 1);
    assert_eq!(event.position, None);
    assert_eq!(event.instance_id, None);
}

#[test]
fn the_audio_start_is_a_unix_time_in_nanoseconds() {
    let rig = rig();

    let unix_ns = rig.recorded.start().unwrap().unix_ns;

    let year_2020_ns = 1_577_836_800_000_000_000;
    assert!(unix_ns > year_2020_ns, "{unix_ns}");
}

#[test]
fn a_sound_effect_that_cannot_be_played_is_recorded_as_a_failure_and_stays_fatal() {
    let mut rig = rig();
    rig.audio.sync(Phase::InGame).unwrap();
    std::fs::remove_file(audio_dir(rig.root.path()).join(PISTOL_PICKUP_FILE)).unwrap();

    let error = rig
        .audio
        .play_item_sound(PISTOL, ItemSoundKind::PickUp)
        .unwrap_err();

    assert!(matches!(error, AudioError::SfxFile { .. }), "{error}");
    let [event] = rig.recorded.events().try_into().unwrap();
    assert_eq!(event.kind, EventKind::Fail);
    assert_eq!(event.file_key.as_deref(), Some(PISTOL_PICKUP_FILE));
    assert_eq!(event.descriptor_form_key.as_deref(), Some(PISTOL_PICKUP));
    assert_eq!(event.reason, Some(error.to_string()));
}

#[test]
fn the_menu_music_is_recorded_from_its_start_to_its_fade_out() {
    let mut rig = rig();

    rig.audio.sync(Phase::MainMenu).unwrap();
    rig.audio.sync(Phase::Loading).unwrap();

    let events = rig.recorded.events();
    let kinds: Vec<_> = events.iter().map(|event| event.kind).collect();
    assert_eq!(kinds, [EventKind::MusicStart, EventKind::MusicStop]);
    assert_eq!(events[0].file_key.as_deref(), Some(MENU_FILE));
    assert!(events[0].gain_db.is_some_and(f32::is_finite));
    assert_eq!(events[1].file_key.as_deref(), Some(MENU_FILE));
    assert_eq!(events[1].fade_s, Some(FADE.as_secs_f64()));
}

#[test]
fn music_that_cannot_be_started_is_recorded_as_a_failure_and_stays_fatal() {
    let mut rig = rig();
    std::fs::remove_file(audio_dir(rig.root.path()).join(MENU_FILE)).unwrap();

    let error = rig.audio.sync(Phase::MainMenu).unwrap_err();

    assert!(matches!(error, AudioError::MusicFile { .. }), "{error}");
    let [event] = rig.recorded.events().try_into().unwrap();
    assert_eq!(event.kind, EventKind::Fail);
    assert_eq!(event.file_key.as_deref(), Some(MENU_FILE));
    assert_eq!(event.reason, Some(error.to_string()));
}

#[test]
fn without_a_sink_sounds_play_and_nothing_is_recorded() {
    let mut rig = rig_with_sink(false);
    rig.audio.sync(Phase::MainMenu).unwrap();
    rig.audio.sync(Phase::InGame).unwrap();

    rig.audio
        .play_item_sound(PISTOL, ItemSoundKind::PickUp)
        .unwrap();

    assert_eq!(rig.recorded.kinds(), Vec::<EventKind>::new());
}

#[test]
fn a_system_with_a_json_lines_sink_writes_the_start_and_the_events_to_the_file() {
    let mut rig = rig_with_sink(false);
    let path = rig.root.path().join("events.jsonl");
    rig.audio
        .set_event_sink(Box::new(JsonlSink::create(&path).unwrap()))
        .unwrap();
    rig.audio.sync(Phase::InGame).unwrap();

    rig.audio
        .play_item_sound(PISTOL, ItemSoundKind::PickUp)
        .unwrap();

    let text = std::fs::read_to_string(&path).unwrap();
    let [start, event] = text.lines().collect::<Vec<_>>().try_into().unwrap();
    let start: serde_json::Value = serde_json::from_str(start).unwrap();
    assert_eq!(start["record"], "audio.start");
    assert!(start["unix_ns"].is_u64());
    let event: AudioEvent = serde_json::from_str(event).unwrap();
    assert_eq!(event.kind, EventKind::Play);
    assert_eq!(event.file_key.as_deref(), Some(PISTOL_PICKUP_FILE));
}
