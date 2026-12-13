//! WEAP bases and the model data of their default object-template mods: what a
//! placed weapon is assembled from (`assets::types::weapon_assembly`).

use super::rows::{form_key_list, query_by_keys};
use crate::assets::types::weapon_assembly::ModRow;

pub struct WeaponRow {
    pub form_key: String,
    pub editor_id: Option<String>,
    /// The base model: a dummy root for guns, the whole weapon otherwise.
    pub model_path: Option<String>,
    /// OMOD form keys of the default combination; `None` when the weapon has
    /// no default combination.
    pub default_mods: Option<Vec<String>>,
}

impl WeaponRow {
    pub fn get_all(conn: &rusqlite::Connection) -> anyhow::Result<Vec<Self>> {
        let mut stmt = conn.prepare(
            "SELECT i.form_key, i.editor_id, i.model_path, w.default_mods
             FROM weapons w JOIN items i ON i.form_key = w.form_key",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })?;
        rows.map(|row| {
            let (form_key, editor_id, model_path, default_mods) = row?;
            let default_mods = default_mods
                .map(|json| form_key_list(&json, &format!("weapon {form_key}: default_mods")))
                .transpose()?;
            Ok(Self {
                form_key,
                editor_id,
                model_path,
                default_mods,
            })
        })
        .collect()
    }
}

pub struct ModModelRow {
    pub form_key: String,
    pub row: ModRow,
}

impl ModModelRow {
    pub fn get_for_keys(
        form_keys: &[String],
        conn: &rusqlite::Connection,
    ) -> anyhow::Result<Vec<Self>> {
        query_by_keys(
            conn,
            "SELECT form_key, model_path, attach_point_name
             FROM object_modifications WHERE form_key IN ({placeholders})",
            form_keys,
            |row| {
                Ok(Self {
                    form_key: row.get(0)?,
                    row: ModRow {
                        model_path: row.get(1)?,
                        attach_point_name: row.get(2)?,
                    },
                })
            },
        )
    }
}
