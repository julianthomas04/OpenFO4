//! The sounds a weapon record names for taking it in hand and putting it away. The first-person
//! equip and unequip clips carry no sound annotation (only the "fast" equip clip does), so the
//! record is what names them.

use std::collections::HashMap;

use rusqlite::Connection;

use crate::assets::db::rows::collect_rows;

/// The editor ids of the sound descriptors a weapon plays when drawn and when holstered.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WeaponEquipSounds {
    pub equip: Option<String>,
    pub unequip: Option<String>,
}

/// The equip sounds of each weapon that names any, by weapon form key; errors when the sound or
/// weapon tables are missing.
pub(super) fn load(conn: &Connection) -> anyhow::Result<HashMap<String, WeaponEquipSounds>> {
    let rows = collect_rows(
        conn,
        "SELECT w.form_key, e.editor_id, u.editor_id
         FROM weapons w
         LEFT JOIN sound_descriptors e ON e.form_key = w.equip_sound
         LEFT JOIN sound_descriptors u ON u.form_key = w.unequip_sound
         WHERE w.equip_sound IS NOT NULL OR w.unequip_sound IS NOT NULL",
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                WeaponEquipSounds {
                    equip: row.get(1)?,
                    unequip: row.get(2)?,
                },
            ))
        },
    )?;
    Ok(rows.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA: &str = include_str!("../../../../installer/file_converters/esm_schema.sql");

    fn connection() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
        for (key, editor_id) in [
            ("000A01:T.esm", "WPNEquipUp"),
            ("000A02:T.esm", "WPNEquipDown"),
        ] {
            conn.execute(
                "INSERT INTO sound_descriptors (form_key, editor_id, descriptor_type, freq_shift_pct, \
                 freq_variance_pct, priority, db_variance, static_attenuation_centidb, looping_flags) \
                 VALUES (?, ?, 0, 0, 0, 0, 0, 0, 0)",
                rusqlite::params![key, editor_id],
            )
            .unwrap();
        }
        conn
    }

    fn weapon(conn: &Connection, key: &str, equip: Option<&str>, unequip: Option<&str>) {
        conn.execute(
            "INSERT INTO weapons (form_key, weapon_type, equip_sound, unequip_sound) VALUES (?, 'Gun', ?, ?)",
            rusqlite::params![key, equip, unequip],
        )
        .unwrap();
    }

    #[test]
    fn a_weapon_is_given_the_editor_ids_of_the_sounds_its_record_names() {
        let conn = connection();
        weapon(
            &conn,
            "000B01:T.esm",
            Some("000A01:T.esm"),
            Some("000A02:T.esm"),
        );
        weapon(&conn, "000B02:T.esm", Some("000A01:T.esm"), None);
        weapon(&conn, "000B03:T.esm", None, None);
        let sounds = load(&conn).unwrap();
        assert_eq!(
            sounds["000B01:T.esm"],
            WeaponEquipSounds {
                equip: Some("WPNEquipUp".to_owned()),
                unequip: Some("WPNEquipDown".to_owned())
            }
        );
        assert_eq!(sounds["000B02:T.esm"].unequip, None);
        assert!(!sounds.contains_key("000B03:T.esm"));
    }
}
