use std::collections::HashMap;
use std::path::Path;

use super::*;
use crate::audio::file_probe::ProbeError;
use crate::audio::test_support::footsteps::{SNEAK_FILE, STONE_FILE, catalog as sound_tables};
use crate::audio::test_support::{
    HALF_SECOND_SAMPLES, SAMPLE_RATE, SEED, SharedBuffer, sine_flac, write_audio_file,
};

const STONE_NAME: &str = "StoneStep";
const SNEAK_NAME: &str = "SneakStep";
const COMPOUND_NAME: &str = "DirtStep";

fn catalog() -> AnimationSoundCatalog {
    let sounds = sound_tables().sounds;
    let by_editor_id: HashMap<String, String> = [
        (STONE_NAME, "stone_sound"),
        (SNEAK_NAME, "sneak_sound"),
        (COMPOUND_NAME, "dirt_sound"),
    ]
    .into_iter()
    .map(|(name, key)| (name.to_owned(), key.to_owned()))
    .collect();
    AnimationSoundCatalog {
        by_editor_id,
        sounds,
    }
}

fn install() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    for file in [STONE_FILE, SNEAK_FILE] {
        write_audio_file(
            root.path(),
            file,
            &sine_flac(SAMPLE_RATE, HALF_SECOND_SAMPLES),
        );
    }
    root
}

fn sounds(root: &Path) -> AnimationSounds {
    AnimationSounds::new(catalog(), root.join("audio"), SEED)
}

#[test]
fn a_name_plays_the_file_of_the_descriptor_with_that_editor_id() {
    let root = install();
    let mut sounds = sounds(root.path());
    assert_eq!(sounds.sound(STONE_NAME).unwrap().file_key, STONE_FILE);
    assert_eq!(sounds.sound(SNEAK_NAME).unwrap().file_key, SNEAK_FILE);
    assert_eq!(sounds.sound(STONE_NAME).unwrap().file_key, STONE_FILE);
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
fn a_compound_descriptor_is_an_error() {
    let root = install();
    let error = sounds(root.path()).try_sound(COMPOUND_NAME).unwrap_err();
    assert!(
        matches!(
            error,
            AnimationSoundError::Resolve(SoundError::UnsupportedDescriptor { .. })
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
        matches!(error, AnimationSoundError::Probe(ProbeError::Open { .. })),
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
    assert_eq!(sounds.sound(STONE_NAME), None);
    assert_eq!(sounds.sound(STONE_NAME), None);
    let logged = log.drain();
    assert_eq!(logged.matches(STONE_FILE).count(), 1, "{logged}");
    assert!(sounds.sound(SNEAK_NAME).is_some());
}

#[test]
fn a_name_that_cannot_be_played_is_warned_about_once() {
    let root = install();
    let mut sounds = sounds(root.path());
    let log = SharedBuffer::default();
    let _guard = log.capture("openfo4::audio::animation_sounds=warn");
    for _ in 0..3 {
        assert_eq!(sounds.sound("NoSuchSound"), None);
    }
    let logged = log.drain();
    assert_eq!(logged.lines().count(), 1, "{logged}");
    assert!(logged.contains("NoSuchSound"), "{logged}");
}
