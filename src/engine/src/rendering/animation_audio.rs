//! Loads the sound data of animations and scripts, and plays the sounds the player's animation plays.

use std::path::Path;

use crate::assets::db::DbClient;
use crate::assets::db::sound_file_loops::SoundFileLoops;
use crate::audio::{AudioBackend, AudioError, AudioSystem, LazySoundResolver};

/// The animation sounds of the database, or none: a catalog that cannot be read turns them off for
/// the run, reported once, and the game starts without them.
pub(super) fn load_animation_sounds(
    db_path: &str,
    audio_dir: &Path,
    seed: u64,
) -> Option<LazySoundResolver> {
    read_animation_sounds(DbClient::new(db_path), audio_dir, seed)
}

fn read_animation_sounds(
    db: anyhow::Result<DbClient>,
    audio_dir: &Path,
    seed: u64,
) -> Option<LazySoundResolver> {
    match db.and_then(|db| db.get_animation_sound_catalog()) {
        Ok(catalog) => Some(LazySoundResolver::new(
            catalog,
            audio_dir.to_path_buf(),
            seed,
        )),
        Err(error) => {
            tracing::error!("animation sounds are off: {error:#}");
            None
        }
    }
}

/// The loop points of the sound files, or none: a database that predates them (or that cannot be
/// read) turns the sounds of scripts off for the run, reported once, and the game starts without
/// them. The installer has to run again to extract them.
pub(super) fn load_sound_file_loops(db_path: &str) -> Option<SoundFileLoops> {
    read_sound_file_loops(DbClient::new(db_path))
}

fn read_sound_file_loops(db: anyhow::Result<DbClient>) -> Option<SoundFileLoops> {
    match db.and_then(|db| db.get_sound_file_loops()) {
        Ok(loops) => Some(loops),
        Err(error) => {
            tracing::error!("script sounds are off: {error:#}");
            None
        }
    }
}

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
    use crate::assets::db::test_support::database_with;
    use crate::audio::test_support::footsteps::{STONE_FILE, all_files, catalog};
    use crate::audio::test_support::{
        HALF_SECOND_SAMPLES, MockAudio, PeakReader, SAMPLE_RATE, SEED, mock_manager_settings,
        render_buffer, sine_flac, write_audio_file,
    };
    use crate::audio::{AudioFrame, MenuMusicSettings};
    use crate::game_flow::Phase;

    mod loading {
        use super::*;

        #[test]
        fn a_database_that_cannot_be_opened_turns_the_sounds_off() {
            let loaded = read_animation_sounds(
                Err(anyhow::anyhow!("no database")),
                Path::new("audio"),
                SEED,
            );
            assert!(loaded.is_none());
        }

        #[test]
        fn sound_tables_that_cannot_be_read_turn_the_sounds_off() {
            let db = database_with("ALTER TABLE sound_descriptors DROP COLUMN editor_id;");
            assert!(read_animation_sounds(Ok(db), Path::new("audio"), SEED).is_none());
        }

        #[test]
        fn readable_sound_tables_turn_the_sounds_on() {
            let loaded = read_animation_sounds(Ok(database_with("")), Path::new("audio"), SEED);
            assert!(loaded.is_some());
        }
    }

    mod loading_loops {
        use super::*;

        #[test]
        fn a_database_that_cannot_be_opened_turns_the_script_sounds_off() {
            assert!(read_sound_file_loops(Err(anyhow::anyhow!("no database"))).is_none());
        }

        #[test]
        fn a_database_without_the_loop_table_turns_the_script_sounds_off() {
            let db = database_with("DROP TABLE sound_file_loops;");
            assert!(read_sound_file_loops(Ok(db)).is_none());
        }

        #[test]
        fn a_database_with_the_loop_table_turns_the_script_sounds_on() {
            assert!(read_sound_file_loops(Ok(database_with(""))).is_some());
        }
    }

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
