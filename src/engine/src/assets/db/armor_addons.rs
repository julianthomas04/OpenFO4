//! Armor addon (ARMA) rows an armor is worn through, and the naked-skin armor of a race.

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

/// The naked-skin armor of the race (`RACE` Skin); `None` when the race names none. Errors when
/// the race is not in the database.
pub fn race_skin(conn: &Connection, race: &str) -> anyhow::Result<Option<String>> {
    let row: Option<Option<String>> = conn
        .query_row(
            "SELECT skin FROM races WHERE form_key = ?",
            rusqlite::params![race],
            |row| row.get(0),
        )
        .optional()?;
    row.ok_or_else(|| anyhow::anyhow!("race '{race}' is not in the database"))
}

#[cfg(test)]
mod tests {
    use super::super::test_support::database_with;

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
    fn the_skin_of_a_race_is_read_and_an_unknown_race_is_an_error() {
        let db =
            database_with("INSERT INTO races (form_key, skin) VALUES ('A', 'SkinA'), ('B', NULL);");
        assert_eq!(db.get_race_skin("A").unwrap(), Some("SkinA".to_owned()));
        assert_eq!(db.get_race_skin("B").unwrap(), None);
        assert!(db.get_race_skin("Z").is_err());
    }
}
