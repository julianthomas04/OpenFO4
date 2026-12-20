//! The sound of a stone footstep as a sound the script link tests start: half a second of audio
//! that loops on request, with the files it plays from written to a temporary folder.

use super::sounds::SoundTiming;
use crate::assets::db::animation_sounds::AnimationSoundCatalog;
use crate::audio::LazySoundResolver;
use crate::audio::test_support::footsteps::{all_files, catalog as sound_tables};
use crate::audio::test_support::{
    HALF_SECOND_SAMPLES, SAMPLE_RATE, SEED, sine_flac, write_audio_file,
};

/// The key of the sound descriptor.
pub(super) const SOUND: &str = "stone_sound";

pub(super) fn catalog(looping: bool) -> AnimationSoundCatalog {
    let mut sounds = sound_tables().sounds;
    let descriptor = sounds.descriptors.get_mut(SOUND).unwrap();
    descriptor.editor_id = Some("StoneStep".to_owned());
    if looping {
        descriptor.looping_flags = 0x0800;
    }
    AnimationSoundCatalog {
        by_editor_id: [("stonestep".to_owned(), SOUND.to_owned())].into(),
        sounds,
    }
}

/// The folder the audio files are in, and the timing of sounds without an audio device over it.
pub(super) fn timing(looping: bool) -> (tempfile::TempDir, SoundTiming) {
    let root = tempfile::tempdir().unwrap();
    for file in all_files() {
        write_audio_file(
            root.path(),
            file,
            &sine_flac(SAMPLE_RATE, HALF_SECOND_SAMPLES),
        );
    }
    let resolver = LazySoundResolver::new(catalog(looping), root.path().join("audio"), SEED);
    (root, SoundTiming::new(resolver))
}
