//! Armor addon (ARMA) rows an armor is worn through, and the naked-skin armor of a race.

use std::collections::HashMap;

use anyhow::Context;
use rusqlite::{Connection, OptionalExtension};

/// One addon an armor links, with the columns first-person outfits need. Lists are parsed;
/// model paths are the installer's lower-case Meshes-relative paths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArmorAddonRow {
    pub form_key: String,
    /// The index the armor's Armature entry gives this addon; `None` when the entry has none.
    pub addon_index: Option<u32>,
    pub race: Option<String>,
    pub additional_races: Vec<String>,
    /// First-person biped flag bits (bit `n` is biped slot `30 + n`); an addon without a body
    /// template covers none.
    pub biped_slots: u32,
    pub male_fp_model: Option<String>,
    pub female_fp_model: Option<String>,
    pub priority_male: u8,
    pub priority_female: u8,
    /// Texture set form keys.
    pub skin_texture_male: Option<String>,
    pub skin_texture_female: Option<String>,
}

type RawRow = (
    String,
    Option<i64>,
    bool,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<i64>,
    Option<String>,
    Option<String>,
);

impl ArmorAddonRow {
    /// The addons the armor links, in record order. Errors when a link names an addon that is
    /// not in the database.
    pub fn list_for_armor(conn: &Connection, armor: &str) -> anyhow::Result<Vec<Self>> {
        let mut stmt = conn.prepare_cached(
            "SELECT l.addon, l.addon_index, a.form_key IS NOT NULL, a.race, a.additional_races,
                    a.biped_slots, a.male_fp_model, a.female_fp_model, a.priority_male,
                    a.priority_female, a.skin_texture_male, a.skin_texture_female
             FROM armor_addon_links l
             LEFT JOIN armor_addons a ON a.form_key = l.addon
             WHERE l.armor = ?
             ORDER BY l.ordinal",
        )?;
        let raw = stmt
            .query_map(rusqlite::params![armor], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                    row.get(10)?,
                    row.get(11)?,
                ))
            })?
            .collect::<Result<Vec<RawRow>, _>>()?;
        raw.into_iter()
            .map(|row| Self::from_raw(armor, row))
            .collect()
    }

    fn from_raw(
        armor: &str,
        (
            form_key,
            addon_index,
            present,
            race,
            additional,
            slots,
            male_fp,
            female_fp,
            prio_male,
            prio_female,
            skin_male,
            skin_female,
        ): RawRow,
    ) -> anyhow::Result<Self> {
        let row = format!("armor_addons '{form_key}' (linked by '{armor}')");
        anyhow::ensure!(present, "{row} is not in the database");
        Ok(Self {
            addon_index: addon_index
                .map(|index| super::rows::narrow(index, "addon_index", &row))
                .transpose()?,
            race,
            additional_races: additional
                .map(|json| serde_json::from_str(&json))
                .transpose()
                .with_context(|| format!("{row}: additional_races is not a JSON array of strings"))?
                .unwrap_or_default(),
            biped_slots: slots
                .map(|bits| super::rows::narrow(bits, "biped_slots", &row))
                .transpose()?
                .unwrap_or(0),
            male_fp_model: non_blank(male_fp),
            female_fp_model: non_blank(female_fp),
            priority_male: priority(prio_male, "priority_male", &row)?,
            priority_female: priority(prio_female, "priority_female", &row)?,
            skin_texture_male: skin_male,
            skin_texture_female: skin_female,
            form_key,
        })
    }

    /// Whether the race can wear this addon: the primary race or any additional race.
    pub fn is_worn_by(&self, race: &str) -> bool {
        self.race.as_deref() == Some(race) || self.additional_races.iter().any(|r| r == race)
    }
}

/// A missing priority is the default priority, 0.
fn priority(stored: Option<i64>, column: &str, row: &str) -> anyhow::Result<u8> {
    stored
        .map(|value| super::rows::narrow(value, column, row))
        .transpose()
        .map(Option::unwrap_or_default)
}

fn non_blank(path: Option<String>) -> Option<String> {
    path.filter(|path| !path.trim().is_empty())
}

/// The addon index the armor's default object-template combination selects: the last
/// `AddonIndex` property set by one of its default mods (`object_modifications.properties`), in
/// mod order. `None` when the armor is unknown, has no default combination or none of its mods sets
/// an index. Errors when the installer predates the `armors.default_mods` column or a default mod
/// is not in the database.
pub fn default_addon_index(conn: &Connection, armor: &str) -> anyhow::Result<Option<u32>> {
    let stored: Option<Option<String>> = conn
        .query_row(
            "SELECT default_mods FROM armors WHERE form_key = ?",
            rusqlite::params![armor],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| {
            if is_missing_column(&error) {
                anyhow::Error::new(error)
                    .context("armors.default_mods is missing; re-run the installer")
            } else {
                error.into()
            }
        })?;
    let Some(mods) = stored.flatten() else {
        return Ok(None);
    };
    let row = format!("armors '{armor}': default_mods");
    let mods = super::rows::form_key_list(&mods, &row)?;
    let mut properties: HashMap<String, Option<String>> = super::rows::query_by_keys(
        conn,
        "SELECT form_key, properties FROM object_modifications WHERE form_key IN ({placeholders})",
        &mods,
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?
    .into_iter()
    .collect();
    let mut index = None;
    for module in &mods {
        let json = properties
            .remove(module)
            .ok_or_else(|| anyhow::anyhow!("{row}: mod '{module}' is not in the database"))?;
        let parsed: Vec<ModProperty> = json
            .map(|json| serde_json::from_str(&json))
            .transpose()
            .with_context(|| format!("object_modifications '{module}': properties are malformed"))?
            .unwrap_or_default();
        for property in parsed {
            if property.property == "AddonIndex" && property.function == "Set" {
                let value = property.values.first().and_then(serde_json::Value::as_u64);
                index = Some(
                    value
                        .and_then(|value| u32::try_from(value).ok())
                        .ok_or_else(|| {
                            anyhow::anyhow!(
                                "object_modifications '{module}': AddonIndex is not a number"
                            )
                        })?,
                );
            }
        }
    }
    Ok(index)
}

fn is_missing_column(error: &rusqlite::Error) -> bool {
    error.to_string().contains("no such column")
}

#[derive(serde::Deserialize)]
struct ModProperty {
    property: String,
    function: String,
    values: Vec<serde_json::Value>,
}

/// What a race wears: its naked-skin armor and the race whose armor it wears.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RaceOutfit {
    /// The naked-skin armor (`RACE` Skin); `None` when the race names none.
    pub skin: Option<String>,
    /// The race whose armor this race wears (`RACE` RNAM); `None` when it wears its own.
    pub armor_race: Option<String>,
}

/// The skin and armor race of `race`. Errors when the race is not in the database.
pub fn race_outfit(conn: &Connection, race: &str) -> anyhow::Result<RaceOutfit> {
    let row: Option<RaceOutfit> = conn
        .query_row(
            "SELECT skin, armor_race FROM races WHERE form_key = ?",
            rusqlite::params![race],
            |row| {
                Ok(RaceOutfit {
                    skin: row.get(0)?,
                    armor_race: row.get(1)?,
                })
            },
        )
        .optional()?;
    row.ok_or_else(|| anyhow::anyhow!("race '{race}' is not in the database"))
}

#[cfg(test)]
mod tests {
    use super::super::test_support::database_with;
    use super::RaceOutfit;

    #[test]
    fn links_come_back_in_record_order_with_their_columns_parsed() {
        let db = database_with(
            r#"INSERT INTO armor_addon_links VALUES ('A', 1, 'Second', NULL), ('A', 0, 'First', 7),
                 ('Other', 0, 'Second', NULL);
               INSERT INTO armor_addons (form_key, race, additional_races, biped_slots, male_fp_model, female_fp_model, priority_male, priority_female, skin_texture_male, skin_texture_female) VALUES
                 ('First', 'R', '["R2","R3"]', 8, 'm\fp.nif', 'f\fp.nif', 10, 20, 'TxM', 'TxF'),
                 ('Second', 'R', NULL, NULL, '  ', NULL, NULL, NULL, NULL, NULL);"#,
        );
        let addons = db.get_armor_addons("A").unwrap();
        assert_eq!(addons.len(), 2);
        let first = &addons[0];
        assert_eq!(first.form_key, "First");
        assert_eq!(first.addon_index, Some(7));
        assert_eq!(first.additional_races, ["R2", "R3"]);
        assert_eq!(first.biped_slots, 8);
        assert_eq!(first.male_fp_model.as_deref(), Some(r"m\fp.nif"));
        assert_eq!((first.priority_male, first.priority_female), (10, 20));
        assert_eq!(first.skin_texture_female.as_deref(), Some("TxF"));
        let second = &addons[1];
        assert_eq!(second.addon_index, None);
        assert_eq!(second.additional_races, Vec::<String>::new());
        assert_eq!(second.biped_slots, 0);
        assert_eq!(second.male_fp_model, None, "a blank path is no model");
        assert_eq!((second.priority_male, second.priority_female), (0, 0));
    }

    #[test]
    fn an_armor_without_links_has_no_addons() {
        let db = database_with("");
        assert_eq!(db.get_armor_addons("A").unwrap(), []);
    }

    #[test]
    fn a_link_to_a_missing_addon_names_both_forms_in_the_error() {
        let db = database_with("INSERT INTO armor_addon_links VALUES ('A', 0, 'Gone', NULL);");
        let error = db.get_armor_addons("A").unwrap_err().to_string();
        assert!(error.contains("'Gone'") && error.contains("'A'"), "{error}");
    }

    #[test]
    fn a_race_is_worn_by_its_primary_and_its_additional_races_only() {
        let db = database_with(
            r#"INSERT INTO armor_addon_links VALUES ('A', 0, 'X', NULL);
               INSERT INTO armor_addons (form_key, race, additional_races) VALUES ('X', 'P', '["Q"]');"#,
        );
        let addon = &db.get_armor_addons("A").unwrap()[0];
        assert!(addon.is_worn_by("P") && addon.is_worn_by("Q") && !addon.is_worn_by("Z"));
    }

    #[test]
    fn a_malformed_additional_race_list_is_an_error() {
        let db = database_with(
            "INSERT INTO armor_addon_links VALUES ('A', 0, 'X', NULL);
             INSERT INTO armor_addons (form_key, additional_races) VALUES ('X', 'nope');",
        );
        let error = format!("{:#}", db.get_armor_addons("A").unwrap_err());
        assert!(error.contains("additional_races"), "{error}");
    }

    #[test]
    fn the_skin_and_armor_race_of_a_race_are_read_and_an_unknown_race_is_an_error() {
        let db = database_with(
            "INSERT INTO races (form_key, skin, armor_race) VALUES ('A', 'SkinA', 'H'), ('B', NULL, NULL);",
        );
        assert_eq!(
            db.get_race_outfit("A").unwrap(),
            RaceOutfit {
                skin: Some("SkinA".to_owned()),
                armor_race: Some("H".to_owned())
            }
        );
        assert_eq!(db.get_race_outfit("B").unwrap(), RaceOutfit::default());
        assert!(db.get_race_outfit("Z").is_err());
    }

    #[test]
    fn the_default_addon_index_is_the_last_one_set_by_a_default_mod() {
        let db = database_with(
            r#"INSERT INTO armors (form_key, default_mods) VALUES
                 ('Sized', '["Other","Size"]'), ('Plain', '["Other"]'), ('NoCombination', NULL);
               INSERT INTO object_modifications (form_key, properties) VALUES
                 ('Other', '[{"value_type":"Int","property":"Rating","function":"Add","step":0,"values":[3,0]}]'),
                 ('Size', '[{"value_type":"Int","property":"AddonIndex","function":"Set","step":0,"values":[2,0]}]');"#,
        );
        assert_eq!(db.get_default_addon_index("Sized").unwrap(), Some(2));
        assert_eq!(db.get_default_addon_index("Plain").unwrap(), None);
        assert_eq!(db.get_default_addon_index("NoCombination").unwrap(), None);
        assert_eq!(db.get_default_addon_index("Unknown").unwrap(), None);
    }

    #[test]
    fn with_two_default_mods_setting_an_index_the_last_one_wins() {
        let db = database_with(
            r#"INSERT INTO armors (form_key, default_mods) VALUES ('A', '["First","Second"]'), ('B', '["Second","First"]');
               INSERT INTO object_modifications (form_key, properties) VALUES
                 ('First', '[{"value_type":"Int","property":"AddonIndex","function":"Set","step":0,"values":[1,0]}]'),
                 ('Second', '[{"value_type":"Int","property":"AddonIndex","function":"Set","step":0,"values":[2,0]}]');"#,
        );
        assert_eq!(db.get_default_addon_index("A").unwrap(), Some(2));
        assert_eq!(db.get_default_addon_index("B").unwrap(), Some(1));
    }

    #[test]
    fn an_addon_index_that_is_added_rather_than_set_is_ignored() {
        let db = database_with(
            r#"INSERT INTO armors (form_key, default_mods) VALUES ('A', '["Mod"]');
               INSERT INTO object_modifications (form_key, properties) VALUES
                 ('Mod', '[{"value_type":"Int","property":"AddonIndex","function":"Add","step":0,"values":[3,0]}]');"#,
        );
        assert_eq!(db.get_default_addon_index("A").unwrap(), None);
    }

    #[test]
    fn a_default_mod_missing_from_the_database_is_an_error() {
        let db = database_with(
            "INSERT INTO armors (form_key, default_mods) VALUES ('A', '[\"Gone\"]');",
        );
        let error = format!("{:#}", db.get_default_addon_index("A").unwrap_err());
        assert!(error.contains("'Gone'"), "{error}");
    }

    #[test]
    fn a_database_without_the_default_mods_column_is_an_error_naming_the_installer() {
        let db = database_with("ALTER TABLE armors DROP COLUMN default_mods;");
        let error = format!("{:#}", db.get_default_addon_index("A").unwrap_err());
        assert!(error.contains("re-run the installer"), "{error}");
    }

    #[test]
    fn another_database_failure_does_not_blame_the_installer() {
        let db = database_with("DROP TABLE armors;");
        let error = format!("{:#}", db.get_default_addon_index("A").unwrap_err());
        assert!(!error.contains("re-run the installer"), "{error}");
    }
}
