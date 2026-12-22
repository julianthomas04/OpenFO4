use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use super::*;
use crate::assets::db::animation_sounds::AnimationSoundCatalog;
use crate::assets::db::sound_catalog::SoundCatalog;
use crate::audio::file_probe::{ProbeError, SoundProbeError};
use crate::audio::lazy_resolver::LazySoundResolver;
use crate::audio::sound_resolve::LayersError;
use crate::audio::sound_resolve::SoundError;
use crate::audio::test_support::footsteps::{
    DIRT_FIRST_PERSON_FILES, DIRT_QUIET_FILE, SNEAK_FILE, STONE_FILE, all_files,
    catalog as sound_tables,
};
use crate::audio::test_support::{
    HALF_SECOND_SAMPLES, MockAudio, PeakReader, SAMPLE_RATE, SEED, SharedBuffer,
    mock_manager_settings, render_buffer, sine_flac, undecodable_flac, write_audio_file,
};
use crate::audio::{AudioError, AudioFrame, AudioSystem, MenuMusicSettings};
use crate::game_flow::Phase;

const STONE_NAME: &str = "StoneStep";
const SNEAK_NAME: &str = "SneakStep";
const COMPOUND_NAME: &str = "DirtStep";

fn catalog_of(sounds: SoundCatalog) -> AnimationSoundCatalog {
    let by_editor_id: HashMap<String, String> = [
        (STONE_NAME, "stone_sound"),
        (SNEAK_NAME, "sneak_sound"),
        (COMPOUND_NAME, "dirt_sound"),
    ]
    .into_iter()
    .map(|(name, key)| (name.to_ascii_lowercase(), key.to_owned()))
    .collect();
    AnimationSoundCatalog {
        by_editor_id,
        sounds,
    }
}

fn catalog() -> AnimationSoundCatalog {
    catalog_of(sound_tables().sounds)
}

fn install() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    for file in all_files() {
        write_audio_file(
            root.path(),
            file,
            &sine_flac(SAMPLE_RATE, HALF_SECOND_SAMPLES),
        );
    }
    root
}

/// The sounds animations play and the resolver they ask.
pub(super) struct Sounds {
    pub(super) resolver: LazySoundResolver,
    pub(super) animation: AnimationSounds,
}

impl Sounds {
    pub(super) fn sound(&mut self, name: &str) -> Vec<LayerPlay> {
        self.animation.sound(&mut self.resolver, name)
    }

    pub(super) fn try_sound(&mut self, name: &str) -> Result<Vec<LayerPlay>, AnimationSoundError> {
        AnimationSounds::try_sound(&mut self.resolver, name)
    }
}

fn sounds_of(root: &Path, catalog: AnimationSoundCatalog) -> Sounds {
    Sounds {
        resolver: LazySoundResolver::new(catalog, root.join("audio"), SEED),
        animation: AnimationSounds::default(),
    }
}

fn sounds(root: &Path) -> Sounds {
    sounds_of(root, catalog())
}

fn files(layers: &[LayerPlay]) -> Vec<&str> {
    layers.iter().map(|layer| layer.file_key.as_str()).collect()
}

mod resolving {
    use super::*;

    #[test]
    fn a_name_plays_the_file_of_the_descriptor_with_that_editor_id() {
        let root = install();
        let mut sounds = sounds(root.path());
        assert_eq!(files(&sounds.sound(STONE_NAME)), [STONE_FILE]);
        assert_eq!(files(&sounds.sound(SNEAK_NAME)), [SNEAK_FILE]);
        assert_eq!(files(&sounds.sound(STONE_NAME)), [STONE_FILE]);
    }

    #[test]
    fn the_editor_id_is_matched_ignoring_case() {
        let root = install();
        let mut sounds = sounds(root.path());
        assert_eq!(files(&sounds.sound("STONESTEP")), [STONE_FILE]);
        assert_eq!(files(&sounds.sound("stonestep")), [STONE_FILE]);
    }

    #[test]
    fn a_compound_descriptor_plays_the_children_whose_conditions_hold() {
        let root = install();
        let layers = sounds(root.path()).sound(COMPOUND_NAME);
        let played = files(&layers);
        assert_eq!(played.len(), 2, "{played:?}");
        assert!(DIRT_FIRST_PERSON_FILES.contains(&played[0]), "{played:?}");
        assert_eq!(played[1], DIRT_QUIET_FILE);
    }

    #[test]
    fn a_descriptor_with_a_positional_output_model_plays_for_the_players_own_animation() {
        let mut tables = sound_tables().sounds;
        let model = tables.output_models.get_mut("model").unwrap();
        model.output_type = 0;
        model.channels.clear();
        let root = install();
        let layers = sounds_of(root.path(), catalog_of(tables)).sound(STONE_NAME);
        assert_eq!(files(&layers), [STONE_FILE]);
    }

    #[test]
    fn a_name_that_no_descriptor_has_is_an_error() {
        let root = install();
        let error = sounds(root.path()).try_sound("NoSuchSound").unwrap_err();
        assert!(
            matches!(&error, AnimationSoundError::UnknownName(name) if name == "NoSuchSound"),
            "{error}"
        );
    }

    #[test]
    fn a_descriptor_of_an_unsupported_type_is_an_error() {
        let mut tables = sound_tables().sounds;
        tables
            .descriptors
            .get_mut("stone_sound")
            .unwrap()
            .descriptor_type = 7;
        let root = install();
        let error = sounds_of(root.path(), catalog_of(tables))
            .try_sound(STONE_NAME)
            .unwrap_err();
        assert!(
            matches!(
                error,
                AnimationSoundError::Resolve(LayersError::Sound(
                    SoundError::UnsupportedDescriptor { .. }
                ))
            ),
            "{error}"
        );
    }

    #[test]
    fn a_file_whose_header_cannot_be_opened_is_an_error() {
        let root = install();
        write_audio_file(root.path(), STONE_FILE, &[]);
        let error = sounds(root.path()).try_sound(STONE_NAME).unwrap_err();
        assert!(
            matches!(
                error,
                AnimationSoundError::Probe(SoundProbeError::Probe(ProbeError::Open { .. }))
            ),
            "{error}"
        );
    }

    #[test]
    fn a_descriptor_whose_files_are_all_absent_is_silent_and_logged_once() {
        let root = install();
        std::fs::remove_file(root.path().join("audio").join(STONE_FILE)).unwrap();
        let mut sounds = sounds(root.path());
        let log = SharedBuffer::default();
        let _guard = log.capture("openfo4=warn");
        assert_eq!(sounds.sound(STONE_NAME), []);
        assert_eq!(sounds.sound(STONE_NAME), []);
        let logged = log.drain();
        assert_eq!(logged.matches(STONE_FILE).count(), 1, "{logged}");
        assert_ne!(sounds.sound(SNEAK_NAME), []);
    }

    #[test]
    fn a_name_that_cannot_be_played_is_warned_about_once() {
        let root = install();
        let mut sounds = sounds(root.path());
        let log = SharedBuffer::default();
        let _guard = log.capture("openfo4::audio::animation_sounds=warn");
        for _ in 0..3 {
            assert_eq!(sounds.sound("NoSuchSound"), []);
        }
        let logged = log.drain();
        assert_eq!(logged.lines().count(), 1, "{logged}");
        assert!(logged.contains("NoSuchSound"), "{logged}");
    }
}

mod playback {
    use super::*;

    fn settings() -> MenuMusicSettings {
        MenuMusicSettings {
            enabled: false,
            file: "\\Data\\Music\\Special\\MUS_MainTheme.xwm".to_string(),
            fade: Duration::from_millis(100),
            attenuation_millibels: 300,
        }
    }

    fn system(root: &tempfile::TempDir, with_sounds: bool) -> (MockAudio, PeakReader) {
        let (manager_settings, peak) = mock_manager_settings(SAMPLE_RATE);
        let mut audio = AudioSystem::new(manager_settings, root.path(), settings()).unwrap();
        if with_sounds {
            audio.set_sound_resolver(sounds(root.path()).resolver);
        }
        (audio, peak)
    }

    fn peak_after_playing(audio: &mut MockAudio, peak: &PeakReader, phase: Phase) -> f32 {
        audio.sync(AudioFrame::from(phase)).unwrap();
        peak.take();
        audio.play_animation_sound(STONE_NAME).unwrap();
        for _ in 0..4 {
            render_buffer(audio);
        }
        peak.take()
    }

    #[test]
    fn gameplay_phases_play_and_every_other_phase_drops_the_sound() {
        let cases = [
            (Phase::MainMenu, false),
            (Phase::SpawnSelect, false),
            (Phase::Loading, false),
            (Phase::Revealing, true),
            (Phase::InGame, true),
        ];
        for (phase, plays) in cases {
            let root = install();
            let (mut audio, peak) = system(&root, true);
            let heard = peak_after_playing(&mut audio, &peak, phase);
            assert_eq!(heard > 0.0, plays, "{phase:?} peaked at {heard}");
        }
    }

    #[test]
    fn a_system_without_animation_sounds_drops_the_sound() {
        let root = install();
        let (mut audio, peak) = system(&root, false);
        assert!(peak_after_playing(&mut audio, &peak, Phase::InGame) <= 0.0);
    }

    #[test]
    fn a_name_that_cannot_be_played_is_silent_and_not_an_error() {
        let root = install();
        let (mut audio, peak) = system(&root, true);
        audio.sync(AudioFrame::from(Phase::InGame)).unwrap();
        peak.take();
        audio.play_animation_sound("NoSuchSound").unwrap();
        render_buffer(&mut audio);
        assert!(peak.take() <= 0.0);
    }

    #[test]
    fn a_file_that_cannot_be_decoded_is_fatal() {
        let root = install();
        write_audio_file(
            root.path(),
            STONE_FILE,
            &undecodable_flac(SAMPLE_RATE, HALF_SECOND_SAMPLES),
        );
        let (mut audio, _peak) = system(&root, true);
        audio.sync(AudioFrame::from(Phase::InGame)).unwrap();
        let error = audio.play_animation_sound(STONE_NAME).unwrap_err();
        assert!(matches!(error, AudioError::SfxFile { .. }), "{error}");
    }
}
