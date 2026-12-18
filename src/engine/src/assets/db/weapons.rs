//! WEAP bases and the model data of their default object-template mods: what a
//! placed weapon is assembled from (`assets::types::weapon_assembly`).

use std::collections::HashMap;

use anyhow::Context;
use serde::Deserialize;

use super::items::ItemRow;
use super::rows::{form_key_list, query_by_keys};
use crate::assets::types::weapon_assembly::ModRow;
use crate::assets::types::weapon_keywords::{KeywordEdit, effective_keywords};

/// Record type of weapons in the items table.
const WEAPON_ITEM_TYPE: &str = "WEAP";
const KEYWORDS_PROPERTY: &str = "Keywords";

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

/// The keyword edits of one object modification.
pub struct ModKeywordRow {
    pub form_key: String,
    pub edits: Vec<KeywordEdit>,
}

impl ModKeywordRow {
    pub fn get_for_keys(
        form_keys: &[String],
        conn: &rusqlite::Connection,
    ) -> anyhow::Result<Vec<Self>> {
        let rows = query_by_keys(
            conn,
            "SELECT form_key, properties
             FROM object_modifications WHERE form_key IN ({placeholders})",
            form_keys,
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        )?;
        rows.into_iter()
            .map(|(form_key, properties)| {
                let edits = properties
                    .map(|json| parse_keyword_edits(&json, &format!("modification {form_key}")))
                    .transpose()?
                    .unwrap_or_default();
                Ok(Self { form_key, edits })
            })
            .collect()
    }
}

/// One entry of the `properties` column; only the fields the keyword edits need.
#[derive(Deserialize)]
struct StoredProperty {
    property: String,
    function: String,
    values: Vec<serde_json::Value>,
}

/// The `Keywords` entries of an object modification's `properties` JSON, in record order. An
/// entry whose keyword link is empty adds or removes nothing and is left out.
fn parse_keyword_edits(json: &str, row: &str) -> anyhow::Result<Vec<KeywordEdit>> {
    let properties: Vec<StoredProperty> = serde_json::from_str(json)
        .with_context(|| format!("{row}: properties are not a JSON array of properties"))?;
    let mut edits = Vec::new();
    for property in properties
        .into_iter()
        .filter(|property| property.property == KEYWORDS_PROPERTY)
    {
        let keyword = match property.values.first() {
            Some(serde_json::Value::String(key)) => key.clone(),
            Some(serde_json::Value::Null) => continue,
            other => anyhow::bail!("{row}: a keyword entry names {other:?}, not a form key"),
        };
        edits.push(match property.function.as_str() {
            "Add" => KeywordEdit::Add(keyword),
            "Remove" => KeywordEdit::Remove(keyword),
            function => anyhow::bail!("{row}: keyword function '{function}' is not Add or Remove"),
        });
    }
    Ok(edits)
}

/// The effective keywords (see [`effective_keywords`]) of each weapon that has any, by weapon
/// form key. Mods without a row count as editing nothing.
pub(super) fn weapon_keywords(
    items: &[ItemRow],
    weapons: &[WeaponRow],
    mod_edits: &[ModKeywordRow],
) -> HashMap<String, Vec<String>> {
    let edits_of: HashMap<&str, &[KeywordEdit]> = mod_edits
        .iter()
        .map(|row| (row.form_key.as_str(), row.edits.as_slice()))
        .collect();
    let default_mods_of: HashMap<&str, &[String]> = weapons
        .iter()
        .filter_map(|weapon| Some((weapon.form_key.as_str(), weapon.default_mods.as_deref()?)))
        .collect();
    items
        .iter()
        .filter(|item| item.item_type == WEAPON_ITEM_TYPE)
        .filter_map(|item| {
            let mods = default_mods_of
                .get(item.form_key.as_str())
                .copied()
                .unwrap_or_default();
            let keywords = effective_keywords(
                item.keywords.as_deref().unwrap_or_default(),
                mods.iter()
                    .map(|key| edits_of.get(key.as_str()).copied().unwrap_or_default()),
            );
            (!keywords.is_empty()).then(|| (item.form_key.clone(), keywords))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{database_with, open_database_with};
    use super::*;

    fn edit(function: &str, key: &str) -> String {
        format!(
            r#"{{"value_type":"FormLinkInt","property":"Keywords","function":"{function}","step":0,"values":["{key}",440]}}"#
        )
    }

    fn mod_row(key: &str, properties: &[String]) -> String {
        format!(
            "('{key}', 'WEAP', 'ap', '[{}]')",
            properties.join(",").replace('\'', "''")
        )
    }

    #[test]
    fn keyword_edits_are_read_in_record_order_and_other_properties_are_ignored() {
        let json = format!(
            r#"[{{"value_type":"Float","property":"Weight","function":"MultAndAdd","step":0,"values":[0.025,0]}},{},{}]"#,
            edit("Remove", "0A:T.esm"),
            edit("Add", "0B:T.esm")
        );
        assert_eq!(
            parse_keyword_edits(&json, "mod").unwrap(),
            [
                KeywordEdit::Remove("0A:T.esm".to_owned()),
                KeywordEdit::Add("0B:T.esm".to_owned())
            ]
        );
    }

    #[test]
    fn an_empty_keyword_link_edits_nothing() {
        let json = r#"[{"value_type":"FormLinkInt","property":"Keywords","function":"Add","step":0,"values":[null,0]}]"#;
        assert_eq!(parse_keyword_edits(json, "mod").unwrap(), []);
    }

    #[test]
    fn malformed_keyword_edits_fail_naming_the_row() {
        let unknown_function = edit("Set", "0A:T.esm");
        let no_key = r#"{"value_type":"FormLinkInt","property":"Keywords","function":"Add","step":0,"values":[]}"#;
        for stored in [
            "not json".to_owned(),
            format!("[{unknown_function}]"),
            format!("[{no_key}]"),
        ] {
            let error = parse_keyword_edits(&stored, "modification 0A:T.esm")
                .unwrap_err()
                .to_string();
            assert!(
                error.starts_with("modification 0A:T.esm: "),
                "{stored}: {error}"
            );
        }
    }

    const PIPE_GUN_SQL: &str = r#"
        INSERT INTO items (form_key, item_type, editor_id, keywords) VALUES
            ('W1:T.esm', 'WEAP', 'Gun', '["receiver:T.esm","stock:T.esm"]'),
            ('W2:T.esm', 'WEAP', 'Plain', '["plain:T.esm"]'),
            ('W3:T.esm', 'WEAP', 'Bare', NULL),
            ('A1:T.esm', 'ARMO', 'Vest', '["armor:T.esm"]');
        INSERT INTO weapons (form_key, default_mods) VALUES
            ('W1:T.esm', '["M1:T.esm","M2:T.esm","M3:T.esm","MISSING:T.esm"]'),
            ('W2:T.esm', NULL),
            ('W3:T.esm', '["M4:T.esm"]');
    "#;

    fn gun_database(mods: &[(&str, Vec<String>)]) -> super::super::DbClient {
        let rows: Vec<String> = mods
            .iter()
            .map(|(key, properties)| mod_row(key, properties))
            .collect();
        database_with(&format!(
            "{PIPE_GUN_SQL} INSERT INTO object_modifications (form_key, target_type, attach_point, properties) VALUES {};",
            rows.join(", ")
        ))
    }

    #[test]
    fn a_weapons_keywords_are_its_records_plus_the_edits_of_its_default_mods() {
        let db = gun_database(&[
            (
                "M1:T.esm",
                vec![edit("Add", "grip:T.esm"), edit("Remove", "stock:T.esm")],
            ),
            ("M2:T.esm", vec![]),
            ("M3:T.esm", vec![edit("Add", "mag:T.esm")]),
            ("M4:T.esm", vec![edit("Add", "scope:T.esm")]),
        ]);

        let keywords = db.get_weapon_keywords().unwrap();

        assert_eq!(
            keywords["W1:T.esm"],
            ["receiver:T.esm", "grip:T.esm", "mag:T.esm"],
            "a mod without a row (MISSING) and a mod that adds nothing change nothing"
        );
        assert_eq!(
            keywords["W2:T.esm"],
            ["plain:T.esm"],
            "no default combination"
        );
        assert_eq!(
            keywords["W3:T.esm"],
            ["scope:T.esm"],
            "a weapon without keywords of its own gets the mods'"
        );
        assert!(!keywords.contains_key("A1:T.esm"), "armor is not a weapon");
    }

    #[test]
    fn a_weapon_with_no_keywords_at_all_is_left_out() {
        let db = gun_database(&[("M4:T.esm", vec![])]);
        assert!(!db.get_weapon_keywords().unwrap().contains_key("W3:T.esm"));
    }

    #[test]
    fn a_database_with_the_mods_model_columns_but_not_their_properties_is_refused() {
        let error = open_database_with("ALTER TABLE object_modifications DROP COLUMN properties;")
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("missing: properties"), "{error}");
    }

    #[test]
    fn a_database_without_any_of_the_mods_assembly_columns_has_no_weapon_assembly() {
        let db = database_with(
            "ALTER TABLE object_modifications DROP COLUMN properties;
             ALTER TABLE object_modifications DROP COLUMN model_path;
             ALTER TABLE object_modifications DROP COLUMN attach_point_name;",
        );
        assert!(db.get_weapons().unwrap().is_none());
    }

    #[test]
    fn a_mod_row_without_properties_edits_nothing() {
        let db = database_with(&format!(
            "{PIPE_GUN_SQL} INSERT INTO object_modifications (form_key, target_type, attach_point, properties) VALUES ('M1:T.esm', 'WEAP', 'ap', NULL);"
        ));

        let keywords = db.get_weapon_keywords().unwrap();

        assert_eq!(keywords["W1:T.esm"], ["receiver:T.esm", "stock:T.esm"]);
    }

    #[test]
    fn a_database_without_default_mods_gives_the_records_own_keywords() {
        let db = database_with(&format!(
            "{PIPE_GUN_SQL} ALTER TABLE weapons DROP COLUMN default_mods;"
        ));
        let keywords = db.get_weapon_keywords().unwrap();
        assert_eq!(keywords["W1:T.esm"], ["receiver:T.esm", "stock:T.esm"]);
    }
}
