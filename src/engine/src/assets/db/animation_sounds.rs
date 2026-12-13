//! The sound descriptors an animation names by editor id (`SoundPlay.<EditorId>` annotations). A
//! clip can name any descriptor, so the catalog holds all of them; playback belongs to
//! `audio::animation_sounds`.

use std::collections::HashMap;

use rusqlite::Connection;

use crate::assets::db::rows::collect_rows;
use crate::assets::db::sound_catalog::SoundCatalog;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnimationSoundCatalog {
    /// Editor id -> descriptor form key, for the descriptors that have an editor id.
    pub by_editor_id: HashMap<String, String>,
    pub sounds: SoundCatalog,
}

impl AnimationSoundCatalog {
    /// Every sound descriptor with the output models and categories it names; errors when the sound
    /// tables are missing or a record names one that does not exist.
    pub(crate) fn from_connection(conn: &Connection) -> anyhow::Result<Self> {
        let keys = collect_rows(
            conn,
            "SELECT form_key FROM sound_descriptors ORDER BY form_key",
            |row| row.get::<_, String>(0),
        )?;
        let sounds = SoundCatalog::load_reachable(conn, keys)?;
        let by_editor_id = sounds
            .descriptors
            .values()
            .filter_map(|descriptor| {
                let editor_id = descriptor
                    .editor_id
                    .as_deref()
                    .filter(|id| !id.is_empty())?;
                Some((editor_id.to_owned(), descriptor.form_key.clone()))
            })
            .collect();
        Ok(Self {
            by_editor_id,
            sounds,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA: &str = include_str!("../../../../installer/file_converters/esm_schema.sql");

    fn connection(descriptors: &[(&str, Option<&str>)]) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
        for (key, editor_id) in descriptors {
            conn.execute(
                "INSERT INTO sound_descriptors (form_key, editor_id, descriptor_type, freq_shift_pct, \
                 freq_variance_pct, priority, db_variance, static_attenuation_centidb, looping_flags) \
                 VALUES (?, ?, 0x1EEF540A, 0, 0, 0, 0, 0, 0)",
                rusqlite::params![key, editor_id],
            )
            .unwrap();
        }
        conn
    }

    #[test]
    fn every_descriptor_with_an_editor_id_is_found_by_it() {
        let conn = connection(&[
            ("000A01:Test.esm", Some("WPNIdleA")),
            ("000A02:Test.esm", Some("UIPipBoyHolotapeInsert")),
        ]);
        let catalog = AnimationSoundCatalog::from_connection(&conn).unwrap();
        assert_eq!(catalog.by_editor_id["WPNIdleA"], "000A01:Test.esm");
        assert_eq!(
            catalog.by_editor_id["UIPipBoyHolotapeInsert"],
            "000A02:Test.esm"
        );
        assert_eq!(catalog.sounds.descriptors.len(), 2);
    }

    #[test]
    fn a_descriptor_without_an_editor_id_has_no_name_to_be_found_by() {
        let conn = connection(&[("000A01:Test.esm", None), ("000A02:Test.esm", Some(""))]);
        let catalog = AnimationSoundCatalog::from_connection(&conn).unwrap();
        assert!(catalog.by_editor_id.is_empty());
        assert_eq!(catalog.sounds.descriptors.len(), 2);
    }
}
