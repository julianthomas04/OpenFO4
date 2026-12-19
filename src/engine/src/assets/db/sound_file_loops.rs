//! The loop points the installer read from the sound files (`sound_file_loops`), by the file key
//! of the converted file. A file without a row has no loop points of its own.

use std::collections::HashMap;

use anyhow::Context;
use rusqlite::Connection;

use crate::assets::db::rows::collect_rows;
use crate::assets::db::schema;

/// One loop of one file, in frames at `sample_rate`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoundFileLoop {
    pub loop_start: u64,
    /// The last frame of the loop, inclusive as the WAV `smpl` chunk spells it.
    pub loop_end: u64,
    /// How often the loop plays; 0 plays endlessly.
    pub play_count: u32,
    pub sample_rate: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SoundFileLoops {
    by_file_key: HashMap<String, SoundFileLoop>,
}

impl SoundFileLoops {
    pub fn new(loops: impl IntoIterator<Item = (String, SoundFileLoop)>) -> Self {
        Self {
            by_file_key: loops.into_iter().collect(),
        }
    }

    pub fn get(&self, file_key: &str) -> Option<&SoundFileLoop> {
        self.by_file_key.get(file_key)
    }

    /// Every row; errors when the database predates the table or a row names a loop that ends
    /// before it starts or a value that is negative or too large.
    pub(crate) fn from_connection(conn: &Connection) -> anyhow::Result<Self> {
        schema::require_sound_file_loops(conn)?;
        let rows = collect_rows(
            conn,
            "SELECT file_key, loop_start, loop_end, play_count, sample_rate FROM sound_file_loops",
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            },
        )?;
        let mut by_file_key = HashMap::with_capacity(rows.len());
        for (file_key, start, end, play_count, sample_rate) in rows {
            let sound_loop = read_loop(start, end, play_count, sample_rate)
                .with_context(|| format!("sound_file_loops row of {file_key}"))?;
            by_file_key.insert(file_key, sound_loop);
        }
        Ok(Self { by_file_key })
    }
}

fn read_loop(
    start: i64,
    end: i64,
    play_count: i64,
    sample_rate: i64,
) -> anyhow::Result<SoundFileLoop> {
    let sound_loop = SoundFileLoop {
        loop_start: u64::try_from(start).context("loop_start is negative")?,
        loop_end: u64::try_from(end).context("loop_end is negative")?,
        play_count: u32::try_from(play_count).context("play_count is out of range")?,
        sample_rate: u32::try_from(sample_rate).context("sample_rate is out of range")?,
    };
    anyhow::ensure!(
        sound_loop.loop_start <= sound_loop.loop_end,
        "the loop ends ({}) before it starts ({})",
        sound_loop.loop_end,
        sound_loop.loop_start
    );
    anyhow::ensure!(sound_loop.sample_rate > 0, "sample_rate is 0");
    Ok(sound_loop)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA: &str = include_str!("../../../../installer/file_converters/esm_schema.sql");

    fn connection(rows: &[(&str, i64, i64, i64, i64)]) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        for (key, start, end, count, rate) in rows {
            conn.execute(
                "INSERT INTO sound_file_loops VALUES (?, ?, ?, ?, ?)",
                rusqlite::params![key, start, end, count, rate],
            )
            .unwrap();
        }
        conn
    }

    #[test]
    fn a_row_is_read_by_the_file_key_of_its_file() {
        let conn = connection(&[("sound/fx/klaxon.flac", 72_000, 287_295, 0, 44_100)]);

        let loops = SoundFileLoops::from_connection(&conn).unwrap();

        assert_eq!(
            loops.get("sound/fx/klaxon.flac"),
            Some(&SoundFileLoop {
                loop_start: 72_000,
                loop_end: 287_295,
                play_count: 0,
                sample_rate: 44_100,
            })
        );
        assert_eq!(loops.get("sound/fx/other.flac"), None);
    }

    #[test]
    fn a_database_without_the_table_is_an_error_that_says_to_run_the_installer_again() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE unrelated (x INTEGER);")
            .unwrap();

        let error = SoundFileLoops::from_connection(&conn).unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("sound_file_loops"), "{message}");
        assert!(message.contains("re-run the installer"), "{message}");
    }

    #[test]
    fn a_loop_that_ends_before_it_starts_is_an_error_naming_the_file() {
        let conn = connection(&[("sound/fx/bad.flac", 500, 100, 0, 44_100)]);

        let message = format!("{:#}", SoundFileLoops::from_connection(&conn).unwrap_err());

        assert!(message.contains("sound/fx/bad.flac"), "{message}");
        assert!(message.contains("before it starts"), "{message}");
    }

    #[test]
    fn a_negative_value_is_an_error_naming_the_file() {
        let conn = connection(&[("sound/fx/neg.flac", -1, 100, 0, 44_100)]);

        let message = format!("{:#}", SoundFileLoops::from_connection(&conn).unwrap_err());

        assert!(message.contains("sound/fx/neg.flac"), "{message}");
    }
}
