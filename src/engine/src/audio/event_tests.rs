//! What the audio system records of the sounds it plays, through kira's mock backend.

use std::path::{Path, PathBuf};
use std::time::Duration;

use kira::backend::mock::{MockBackend, MockBackendSettings};
use kira::track::MainTrackBuilder;
use kira::{AudioManager, AudioManagerSettings};

use super::clock::AudioClock;
use super::event_log::JsonlSink;
use super::events::{AudioEvent, AudioEventRecorder, EventKind};
use super::item_sounds::{ItemSoundKind, ItemSounds};
use super::test_support::item_sounds::{
    PISTOL, PISTOL_PICKUP, PISTOL_PICKUP_FILE, all_files, catalog,
};
use super::test_support::{
    HALF_SECOND_SAMPLES, MockAudio, RecordedEvents, SAMPLE_RATE, SEED, memory_sink, render,
    render_buffer, render_manager_buffer, sine_flac, write_audio_file,
};
use super::wav_tap::{self, WavTapHandle};
use super::{AudioError, AudioFrame, AudioSystem, MenuMusicSettings};
use crate::game_flow::Phase;

const FADE: Duration = Duration::from_millis(100);
const MENU_FILE: &str = "music/special/mus_maintheme.flac";
const BUFFER_FRAMES: u64 = 128;

struct Rig {
    root: tempfile::TempDir,
    audio: MockAudio,
    recorded: RecordedEvents,
    clock: AudioClock,
}

fn menu_settings() -> MenuMusicSettings {
    MenuMusicSettings {
        enabled: true,
        file: "\\Data\\Music\\Special\\MUS_MainTheme.xwm".to_string(),
        fade: FADE,
        attenuation_millibels: 300,
    }
}

fn clocked_settings(
    tap: Option<wav_tap::WavTapBuilder>,
) -> (AudioManagerSettings<MockBackend>, AudioClock) {
    let (clock_effect, clock) = AudioClock::new();
    let mut main_track = MainTrackBuilder::new().with_effect(clock_effect);
    if let Some(tap) = tap {
        main_track.add_effect(tap);
    }
    let settings = AudioManagerSettings {
        backend_settings: MockBackendSettings {
            sample_rate: SAMPLE_RATE,
        },
        main_track_builder: main_track,
        ..AudioManagerSettings::default()
    };
    (settings, clock)
}

fn rig() -> Rig {
    rig_with(true, None)
}

fn rig_with(attached: bool, tap: Option<wav_tap::WavTapBuilder>) -> Rig {
    let root = tempfile::tempdir().unwrap();
    let sine = sine_flac(SAMPLE_RATE, HALF_SECOND_SAMPLES);
    for file in all_files().iter().map(String::as_str).chain([MENU_FILE]) {
        write_audio_file(root.path(), file, &sine);
    }
    let (manager_settings, clock) = clocked_settings(tap);
    let mut audio = AudioSystem::new(manager_settings, root.path(), menu_settings()).unwrap();
    let sounds = ItemSounds::new(catalog(), &audio_dir(root.path()), SEED).unwrap();
    audio.set_item_sounds(sounds);
    let (sink, recorded) = memory_sink();
    if attached {
        audio.set_event_sink(Box::new(sink), clock.clone());
    }
    render_buffer(&mut audio);
    Rig {
        root,
        audio,
        recorded,
        clock,
    }
}

fn audio_dir(root: &Path) -> PathBuf {
    root.join("audio")
}

fn frame(phase: Phase, seconds: f32) -> AudioFrame {
    AudioFrame {
        dt: Duration::from_secs_f32(seconds),
        ..AudioFrame::from(phase)
    }
}

#[test]
fn a_sound_effect_is_recorded_with_its_descriptor_file_mix_and_clock() {
    let mut rig = rig();
    rig.audio.sync(frame(Phase::InGame, 0.25)).unwrap();
    for _ in 0..10 {
        render_buffer(&mut rig.audio);
    }

    rig.audio
        .play_item_sound(PISTOL, ItemSoundKind::PickUp)
        .unwrap();

    let [event] = rig.recorded.events().try_into().unwrap();
    assert_eq!(event.kind, EventKind::Play);
    assert_eq!(event.descriptor_form_key.as_deref(), Some(PISTOL_PICKUP));
    assert_eq!(event.file_key.as_deref(), Some(PISTOL_PICKUP_FILE));
    assert!(event.gain_db.is_some_and(f32::is_finite));
    assert_eq!(event.playback_rate, Some(1.0));
    assert_eq!(event.sample_frame, 11 * BUFFER_FRAMES);
    assert_eq!(
        event.time_s,
        Some((11 * BUFFER_FRAMES) as f64 / f64::from(SAMPLE_RATE))
    );
    assert_eq!(event.frame, 1);
    assert_eq!(event.position, None);
    assert_eq!(event.instance_id, None);
}

#[test]
fn the_audio_start_carries_the_unix_time_of_the_first_block_and_the_sample_rate() {
    let mut rig = rig();
    render_buffer(&mut rig.audio);
    rig.audio.sync(Phase::InGame).unwrap();

    rig.audio
        .play_item_sound(PISTOL, ItemSoundKind::PickUp)
        .unwrap();

    let start = rig.recorded.start().unwrap();
    let year_2020_ns = 1_577_836_800_000_000_000;
    assert!(start.unix_ns.unwrap() > year_2020_ns, "{start:?}");
    assert_eq!(start.sample_rate, Some(SAMPLE_RATE));
    assert_eq!(start.unix_ns, rig.clock.start_unix_ns());
}

#[test]
fn an_event_and_the_recording_index_the_same_sample_frame() {
    let dir = tempfile::tempdir().unwrap();
    let wav_path = dir.path().join("mix.wav");
    let (tap, pending) = wav_tap::create(&wav_path);
    let mut rig = rig_with(true, Some(tap));
    let recording: WavTapHandle = pending.start(AudioEventRecorder::default()).unwrap();
    rig.audio.sync(Phase::InGame).unwrap();
    for _ in 0..7 {
        render_buffer(&mut rig.audio);
    }
    rig.audio
        .play_item_sound(PISTOL, ItemSoundKind::PickUp)
        .unwrap();
    for _ in 0..8 {
        render_buffer(&mut rig.audio);
    }

    recording.finish().unwrap();

    let [event] = rig.recorded.events().try_into().unwrap();
    let bytes = std::fs::read(&wav_path).unwrap();
    let samples: Vec<f32> = bytes[56..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|sample| f32::from_le_bytes(*sample))
        .collect();
    let first_sound = samples
        .as_chunks::<2>()
        .0
        .iter()
        .position(|[left, right]| left.abs() + right.abs() > 0.0)
        .expect("the sound is in the recording") as u64;
    assert!(
        (event.sample_frame..=event.sample_frame + BUFFER_FRAMES).contains(&first_sound),
        "the event says frame {}, the sound starts at frame {first_sound}",
        event.sample_frame
    );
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
fn a_faded_out_music_sound_that_then_ends_is_recorded_as_stopped_once() {
    let mut rig = rig();
    rig.audio.sync(Phase::MainMenu).unwrap();
    rig.audio.sync(Phase::Loading).unwrap();
    rig.audio.sync(Phase::MainMenu).unwrap();
    assert_eq!(rig.audio.retiring_music_count(), 1, "the old sound fades");

    render(&mut rig.audio, SAMPLE_RATE, FADE * 3);
    rig.audio.sync(Phase::MainMenu).unwrap();

    assert_eq!(
        rig.audio.retiring_music_count(),
        0,
        "the old sound is let go"
    );
    assert_eq!(
        rig.recorded.kinds(),
        [
            EventKind::MusicStart,
            EventKind::MusicStop,
            EventKind::MusicStart
        ]
    );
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
    let mut rig = rig_with(false, None);
    rig.audio.sync(Phase::MainMenu).unwrap();
    rig.audio.sync(Phase::InGame).unwrap();

    rig.audio
        .play_item_sound(PISTOL, ItemSoundKind::PickUp)
        .unwrap();

    assert_eq!(rig.recorded.kinds(), Vec::<EventKind>::new());
}

#[test]
fn a_system_with_a_json_lines_sink_writes_the_start_and_the_events_to_the_file() {
    let mut rig = rig_with(false, None);
    let path = rig.root.path().join("events.jsonl");
    rig.audio.set_event_sink(
        Box::new(JsonlSink::create(&path).unwrap()),
        rig.clock.clone(),
    );
    render_buffer(&mut rig.audio);
    rig.audio.sync(Phase::InGame).unwrap();

    rig.audio
        .play_item_sound(PISTOL, ItemSoundKind::PickUp)
        .unwrap();

    let text = std::fs::read_to_string(&path).unwrap();
    let [start, event] = text.lines().collect::<Vec<_>>().try_into().unwrap();
    let start: serde_json::Value = serde_json::from_str(start).unwrap();
    assert_eq!(start["record"], "audio.start");
    assert!(start["unix_ns"].is_u64());
    assert_eq!(start["sample_rate"], SAMPLE_RATE);
    let event: AudioEvent = serde_json::from_str(event).unwrap();
    assert_eq!(event.kind, EventKind::Play);
    assert_eq!(event.file_key.as_deref(), Some(PISTOL_PICKUP_FILE));
}

#[test]
fn the_start_is_written_even_when_no_event_was() {
    let mut rig = rig_with(false, None);
    let path = rig.root.path().join("events.jsonl");
    rig.audio.set_event_sink(
        Box::new(JsonlSink::create(&path).unwrap()),
        rig.clock.clone(),
    );

    drop(rig.audio);

    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(text.contains("audio.start"), "{text}");
}

mod before_the_first_block {
    use super::*;

    fn recorder_before_any_block() -> (
        AudioManager<MockBackend>,
        AudioEventRecorder,
        RecordedEvents,
    ) {
        let (settings, clock) = clocked_settings(None);
        let manager = AudioManager::new(settings).unwrap();
        let (sink, recorded) = memory_sink();
        (
            manager,
            AudioEventRecorder::new(Box::new(sink), clock),
            recorded,
        )
    }

    #[test]
    fn events_wait_for_the_first_block_and_then_follow_a_start_with_a_unix_time() {
        let (mut manager, recorder, recorded) = recorder_before_any_block();

        recorder.record_with(|| AudioEvent::new(EventKind::MusicStart));
        recorder.advance();
        assert!(recorded.start().is_none());
        assert_eq!(recorded.kinds(), Vec::<EventKind>::new());

        render_manager_buffer(&mut manager);
        recorder.advance();
        recorder.record_with(|| AudioEvent::new(EventKind::Play));

        let start = recorded.start().unwrap();
        assert!(start.unix_ns.is_some());
        assert_eq!(start.note, None);
        let events = recorded.events();
        assert_eq!(
            events.iter().map(|event| event.kind).collect::<Vec<_>>(),
            [EventKind::MusicStart, EventKind::Play]
        );
        assert_eq!(events[0].sample_frame, 0);
        assert_eq!(events[1].sample_frame, BUFFER_FRAMES);
    }

    #[test]
    fn a_recorder_dropped_before_any_block_says_why_the_start_has_no_time() {
        let (_manager, recorder, recorded) = recorder_before_any_block();
        recorder.record_with(|| AudioEvent::new(EventKind::MusicStart));

        drop(recorder);

        let start = recorded.start().unwrap();
        assert_eq!(start.unix_ns, None);
        assert!(start.note.is_some());
        assert_eq!(recorded.kinds(), [EventKind::MusicStart]);
    }

    #[test]
    fn events_beyond_the_waiting_limit_are_lost_loudly_and_the_rest_are_kept() {
        let (mut manager, recorder, recorded) = recorder_before_any_block();
        let log = super::super::test_support::SharedBuffer::default();
        let _guard = log.capture("openfo4=error");

        for _ in 0..1030 {
            recorder.record_with(|| AudioEvent::new(EventKind::Play));
        }
        render_manager_buffer(&mut manager);
        recorder.advance();

        assert_eq!(recorded.events().len(), 1024);
        let logged = log.drain();
        assert!(logged.contains("6 audio events were lost"), "{logged}");
    }
}
