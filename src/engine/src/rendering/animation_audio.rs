//! Plays the sounds the player's animation plays.

use crate::audio::{AudioBackend, AudioError, AudioSystem};

/// Plays the sounds the player's animation named this frame. Without the player's body (the free
/// camera) they are dropped, as footsteps are.
pub(super) fn play_player_sounds<B: AudioBackend>(
    names: &[String],
    has_body: bool,
    audio: Option<&mut AudioSystem<B>>,
) -> Result<(), AudioError> {
    let Some(audio) = audio.filter(|_| has_body) else {
        if !names.is_empty() {
            tracing::debug!("animation sounds {names:?} dropped: no player body or no audio");
        }
        return Ok(());
    };
    names
        .iter()
        .try_for_each(|name| audio.play_animation_sound(name))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::assets::db::animation_sounds::AnimationSoundCatalog;
    use crate::audio::test_support::footsteps::{STONE_FILE, all_files, catalog};
    use crate::audio::test_support::{
        HALF_SECOND_SAMPLES, MockAudio, PeakReader, SAMPLE_RATE, SEED, mock_manager_settings,
        render_buffer, sine_flac, write_audio_file,
    };
    use crate::audio::{AudioFrame, LazySoundResolver, MenuMusicSettings};
    use crate::game_flow::Phase;

    mod playing {
        use super::*;

        const NAME: &str = "stonestep";

        fn system() -> (MockAudio, PeakReader, tempfile::TempDir) {
            let root = tempfile::tempdir().unwrap();
            for file in all_files() {
                write_audio_file(
                    root.path(),
                    file,
                    &sine_flac(SAMPLE_RATE, HALF_SECOND_SAMPLES),
                );
            }
            let (manager_settings, peak) = mock_manager_settings(SAMPLE_RATE);
            let settings = MenuMusicSettings {
                enabled: false,
                file: "\\Data\\Music\\Special\\MUS_MainTheme.xwm".to_string(),
                fade: Duration::from_millis(100),
                attenuation_millibels: 300,
            };
            let mut audio = AudioSystem::new(manager_settings, root.path(), settings).unwrap();
            let catalog = AnimationSoundCatalog {
                by_editor_id: [(NAME.to_owned(), "stone_sound".to_owned())].into(),
                sounds: catalog().sounds,
            };
            audio.set_sound_resolver(LazySoundResolver::new(
                catalog,
                root.path().join("audio"),
                SEED,
            ));
            audio.sync(AudioFrame::from(Phase::InGame)).unwrap();
            (audio, peak, root)
        }

        fn peak_after(audio: &mut MockAudio, peak: &PeakReader) -> f32 {
            for _ in 0..4 {
                render_buffer(audio);
            }
            peak.take()
        }

        #[test]
        fn the_sounds_play_while_the_player_has_a_body() {
            let (mut audio, peak, _root) = system();
            play_player_sounds(&[NAME.to_owned()], true, Some(&mut audio)).unwrap();
            assert!(peak_after(&mut audio, &peak) > 0.0, "{STONE_FILE}");
        }

        #[test]
        fn the_sounds_are_dropped_without_the_players_body() {
            let (mut audio, peak, _root) = system();
            play_player_sounds(&[NAME.to_owned()], false, Some(&mut audio)).unwrap();
            assert!(peak_after(&mut audio, &peak) <= 0.0);
        }

        #[test]
        fn without_audio_nothing_plays_and_nothing_fails() {
            let no_audio: Option<&mut MockAudio> = None;
            assert!(play_player_sounds(&[NAME.to_owned()], true, no_audio).is_ok());
        }
    }
}
