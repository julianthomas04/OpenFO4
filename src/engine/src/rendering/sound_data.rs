//! Loads the sound data of animations and scripts from the database.

use std::path::Path;

use super::voice_lines::LineFailureLog;
use crate::assets::db::DbClient;
use crate::assets::db::sound_file_loops::SoundFileLoops;
use crate::assets::db::voice_files::VoiceLineData;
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

pub(super) fn load_voice_lines(db_path: &str) -> Option<VoiceLineData> {
    read_voice_lines(DbClient::new(db_path))
}

pub(super) struct VoiceResources {
    pub(super) data: Option<VoiceLineData>,
    pub(super) failures: LineFailureLog,
}

pub(super) fn load_voice_resources(db_path: &str) -> VoiceResources {
    VoiceResources {
        data: load_voice_lines(db_path),
        failures: LineFailureLog::default(),
    }
}

fn read_voice_lines(db: anyhow::Result<DbClient>) -> Option<VoiceLineData> {
    match db.and_then(|db| db.get_voice_lines()) {
        Ok(lines) => Some(lines),
        Err(error) => {
            tracing::error!("scene voice data unavailable: {error:#}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::test_support::database_with;
    use crate::audio::test_support::SEED;

    #[test]
    fn a_database_with_the_voice_file_table_turns_the_spoken_lines_on() {
        assert!(read_voice_lines(Ok(voice_db(true))).is_some());
    }

    #[test]
    fn a_database_without_the_voice_file_table_turns_the_spoken_lines_off() {
        assert!(read_voice_lines(Ok(voice_db(false))).is_none());
    }

    #[test]
    fn voice_resources_load_neutral_database() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("neutral.db");
        let conn = rusqlite::Connection::open(&path).unwrap();
        crate::assets::db::voice_files::tests::voice_tables(&conn);
        conn.execute_batch("PRAGMA journal_mode=WAL;").unwrap();
        drop(conn);

        let voice = load_voice_resources(path.to_str().unwrap());

        assert!(voice.data.is_some_and(|data| {
            data.files.file_key("info-key", "speaker-key", 2) == Ok("clip-a")
        }));
        assert!(voice.failures.is_empty());
    }

    fn voice_db(with_files: bool) -> DbClient {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        if with_files {
            crate::assets::db::voice_files::tests::voice_tables(&conn);
        }
        DbClient::from_connection(conn).unwrap()
    }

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
