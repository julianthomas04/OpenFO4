//! `AudioSystem::play_hud_event` against a catalog that names the descriptors of the HUD events.

use std::collections::HashMap;
use std::time::Duration;

use crate::assets::db::animation_sounds::AnimationSoundCatalog;
use crate::assets::db::sound_file_loops::SoundFileLoops;
use crate::audio::test_support::footsteps::{STONE_FILE, all_files, catalog as sound_tables};
use crate::audio::test_support::{
    HALF_SECOND_SAMPLES, MockAudio, PeakReader, SAMPLE_RATE, SEED, SharedBuffer,
    mock_manager_settings, render, sine_flac, write_audio_file,
};
use crate::audio::{AudioFrame, AudioSystem, HudSoundEvent, LazySoundResolver, MenuMusicSettings};
use crate::game_flow::Phase;

struct Rig {
    audio: MockAudio,
    peak: PeakReader,
    _root: tempfile::TempDir,
}

fn rig(named: &[&str]) -> Rig {
    let root = tempfile::tempdir().unwrap();
    for file in all_files() {
        write_audio_file(
            root.path(),
            file,
            &sine_flac(SAMPLE_RATE, HALF_SECOND_SAMPLES),
        );
    }
    let (manager_settings, peak) = mock_manager_settings(SAMPLE_RATE);
    let mut audio = AudioSystem::new(
        manager_settings,
        root.path(),
        MenuMusicSettings {
            enabled: false,
            file: "\\Data\\Music\\Special\\MUS_MainTheme.xwm".to_string(),
            fade: Duration::from_millis(100),
            attenuation_millibels: 300,
        },
    )
    .unwrap();
    let catalog = AnimationSoundCatalog {
        by_editor_id: named
            .iter()
            .map(|name| (name.to_ascii_lowercase(), "stone_sound".to_owned()))
            .collect::<HashMap<_, _>>(),
        sounds: sound_tables().sounds,
    };
    audio.set_sound_resolver(LazySoundResolver::new(
        catalog,
        root.path().join("audio"),
        SEED,
    ));
    audio.set_sound_loops(SoundFileLoops::default());
    audio.sync(AudioFrame::from(Phase::InGame)).unwrap();
    Rig {
        audio,
        peak,
        _root: root,
    }
}

fn peak_over(rig: &mut Rig) -> f32 {
    rig.peak.take();
    render(&mut rig.audio, SAMPLE_RATE, Duration::from_millis(100));
    rig.peak.take()
}

#[test]
fn every_event_plays_the_sound_of_its_descriptor() {
    for event in [
        HudSoundEvent::QuestStarted,
        HudSoundEvent::QuestUpdated,
        HudSoundEvent::LocationDiscovered,
    ] {
        let mut rig = rig(&[event.descriptor()]);

        rig.audio.play_hud_event(event);

        assert!(peak_over(&mut rig) > 0.0, "{event:?} ({STONE_FILE})");
    }
}

#[test]
fn an_event_whose_descriptor_is_missing_logs_once_and_does_not_fail() {
    let mut rig = rig(&["UIQuestUpdate"]);
    let log = SharedBuffer::default();
    let _guard = log.capture("openfo4=error");

    for _ in 0..3 {
        rig.audio.play_hud_event(HudSoundEvent::QuestStarted);
    }

    let logged = log.drain();
    assert_eq!(logged.lines().count(), 1, "{logged}");
    assert!(logged.contains("UIQuestNew"), "{logged}");
    assert_eq!(peak_over(&mut rig), 0.0);
}
