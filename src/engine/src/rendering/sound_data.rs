//! Loads the sound data of animations and scripts from the database.

use std::path::Path;

use crate::assets::db::DbClient;
use crate::assets::db::sound_file_loops::SoundFileLoops;
use crate::audio::LazySoundResolver;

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::test_support::database_with;
    use crate::audio::test_support::SEED;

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
}
