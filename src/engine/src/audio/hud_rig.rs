//! An audio system in the world with a catalog that names the sound descriptors of the HUD
//! events, for the tests that listen to what the HUD plays.

use std::collections::HashMap;
use std::time::Duration;

use crate::assets::db::animation_sounds::AnimationSoundCatalog;
use crate::assets::db::sound_file_loops::SoundFileLoops;
use crate::audio::test_support::footsteps::{all_files, catalog as sound_tables};
use crate::audio::test_support::{
    HALF_SECOND_SAMPLES, MockAudio, PeakReader, SAMPLE_RATE, SEED, mock_manager_settings, render,
    sine_flac, write_audio_file,
};
use crate::audio::{AudioFrame, AudioSystem, LazySoundResolver, MenuMusicSettings};
use crate::game_flow::Phase;

pub struct Rig {
    pub audio: MockAudio,
    peak: PeakReader,
    _root: tempfile::TempDir,
}

/// A system whose catalog names every descriptor of `named` and plays a stone file for each.
pub fn rig(named: &[&str]) -> Rig {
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

/// The peak level of the next tenth of a second.
pub fn peak_over(rig: &mut Rig) -> f32 {
    rig.peak.take();
    render(&mut rig.audio, SAMPLE_RATE, Duration::from_millis(100));
    rig.peak.take()
}
