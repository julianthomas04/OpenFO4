//! The models one weapon is drawn from in the first-person view: its base model, its
//! first-person model where the record names one, and the default mods placed on the base.

use anyhow::Context;
use rusqlite::OptionalExtension;

use super::rows::form_key_list;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WeaponModelRow {
    pub form_key: String,
    /// The base model: a dummy root for guns, the whole weapon otherwise.
    pub model_path: Option<String>,
    /// The record's own first-person model (the WEAP `WNAM` model), set for 47 of the 252
    /// weapons of the base game.
    pub fp_model_path: Option<String>,
    /// OMOD form keys of the default combination; empty when the weapon has none.
    pub default_mods: Vec<String>,
}

impl WeaponModelRow {
    /// `None` when `form_key` is not a weapon.
    pub fn get(conn: &rusqlite::Connection, form_key: &str) -> anyhow::Result<Option<Self>> {
        let row = conn
            .query_row(
                "SELECT i.model_path, w.fp_model_path, w.default_mods
                 FROM weapons w JOIN items i ON i.form_key = w.form_key
                 WHERE w.form_key = ?",
                rusqlite::params![form_key],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()
            .with_context(|| format!("reading the models of weapon {form_key}"))?;
        row.map(|(model_path, fp_model_path, default_mods)| {
            let default_mods = default_mods
                .map(|json| form_key_list(&json, &format!("weapon {form_key}: default_mods")))
                .transpose()?
                .unwrap_or_default();
            Ok(Self {
                form_key: form_key.to_owned(),
                model_path: model_path.filter(|path| !path.is_empty()),
                fp_model_path: fp_model_path.filter(|path| !path.is_empty()),
                default_mods,
            })
        })
        .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::database_with;

    const SQL: &str = r#"
        INSERT INTO items (form_key, item_type, model_path) VALUES
            ('gun:T.esm', 'WEAP', 'weapons\gun\dummy.nif'),
            ('bat:T.esm', 'WEAP', 'weapons\bat\bat.nif'),
            ('blank:T.esm', 'WEAP', ''),
            ('vest:T.esm', 'ARMO', 'armor\vest.nif');
        INSERT INTO weapons (form_key, fp_model_path, default_mods) VALUES
            ('gun:T.esm', NULL, '["m1:T.esm","m2:T.esm"]'),
            ('bat:T.esm', 'weapons\bat\bat_1.nif', NULL),
            ('blank:T.esm', '', NULL);
    "#;

    #[test]
    fn a_weapon_gives_its_models_and_default_mods() {
        let db = database_with(SQL);

        let gun = db.get_weapon_model("gun:T.esm").unwrap().unwrap();
        assert_eq!(gun.model_path.as_deref(), Some(r"weapons\gun\dummy.nif"));
        assert_eq!(gun.fp_model_path, None);
        assert_eq!(gun.default_mods, ["m1:T.esm", "m2:T.esm"]);

        let bat = db.get_weapon_model("bat:T.esm").unwrap().unwrap();
        assert_eq!(bat.fp_model_path.as_deref(), Some(r"weapons\bat\bat_1.nif"));
        assert_eq!(bat.default_mods, Vec::<String>::new());
    }

    #[test]
    fn an_empty_model_path_counts_as_none() {
        let blank = database_with(SQL)
            .get_weapon_model("blank:T.esm")
            .unwrap()
            .unwrap();
        assert_eq!(blank.model_path, None);
        assert_eq!(blank.fp_model_path, None);
    }

    #[test]
    fn a_record_that_is_not_a_weapon_has_no_row() {
        let db = database_with(SQL);
        assert_eq!(db.get_weapon_model("vest:T.esm").unwrap(), None);
        assert_eq!(db.get_weapon_model("nothing:T.esm").unwrap(), None);
    }

    #[test]
    fn malformed_default_mods_fail_naming_the_weapon() {
        let db = database_with(
            r"INSERT INTO items (form_key, item_type) VALUES ('gun:T.esm', 'WEAP');
               INSERT INTO weapons (form_key, default_mods) VALUES ('gun:T.esm', 'nope');",
        );
        let error = db.get_weapon_model("gun:T.esm").unwrap_err().to_string();
        assert!(error.contains("weapon gun:T.esm: default_mods"), "{error}");
    }
}
