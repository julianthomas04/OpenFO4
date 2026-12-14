use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension};

use crate::assets::db::conditions::load_globals;
use crate::assets::db::rows::{collect_rows, flag};
use crate::assets::db::schema::DbSchema;

/// The value of the global named `editor_id`; `Ok(None)` when the database has no such global.
/// A global whose value is NULL is an error.
pub fn get_global(editor_id: &str, conn: &Connection) -> rusqlite::Result<Option<f32>> {
    conn.query_row(
        "SELECT value FROM globals WHERE editor_id = ?",
        rusqlite::params![editor_id],
        |row| row.get::<_, f64>(0).map(|value| value as f32),
    )
    .optional()
}

/// Every global as the data starts it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GlobalTable {
    /// By form key.
    pub values: HashMap<String, f32>,
    /// Editor id to form key, for the globals that have one.
    pub form_keys: HashMap<String, String>,
    /// Form keys of the globals the data marks constant; empty for a database without the flag.
    pub constants: HashSet<String>,
}

pub(crate) fn load_global_table(
    conn: &Connection,
    schema: DbSchema,
) -> anyhow::Result<GlobalTable> {
    let (values, form_keys) = load_globals(conn)?;
    let constants = if schema.global_constant_column_present {
        load_constants(conn)?
    } else {
        HashSet::new()
    };
    Ok(GlobalTable {
        values,
        form_keys,
        constants,
    })
}

fn load_constants(conn: &Connection) -> anyhow::Result<HashSet<String>> {
    let rows = collect_rows(
        conn,
        "SELECT form_key, constant FROM globals WHERE constant IS NOT NULL",
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
    )?;
    let mut constants = HashSet::new();
    for (form_key, constant) in rows {
        if flag(constant, "constant", &format!("global {form_key}"))? {
            constants.insert(form_key);
        }
    }
    Ok(constants)
}

#[cfg(test)]
mod tests {
    use crate::assets::db::test_support::database_with;

    #[test]
    fn the_global_table_holds_every_value_by_form_key_and_the_editor_ids() {
        let db = database_with(
            "INSERT INTO globals (form_key, editor_id, value_type, value) VALUES
                 ('G1', 'TestGlobal', 's', 3.5), ('G2', NULL, 'f', -1.0);",
        );

        let table = db.get_globals().unwrap();

        assert_eq!(table.values.get("G1"), Some(&3.5));
        assert_eq!(table.values.get("G2"), Some(&-1.0));
        assert_eq!(table.form_keys.len(), 1);
        assert_eq!(table.form_keys["TestGlobal"], "G1");
    }

    #[test]
    fn the_globals_the_data_marks_constant_are_listed() {
        let db = database_with(
            "INSERT INTO globals (form_key, value_type, value, constant) VALUES
                 ('G1', 's', 1.0, 1), ('G2', 's', 1.0, 0), ('G3', 's', 1.0, NULL);",
        );

        let table = db.get_globals().unwrap();

        assert_eq!(table.constants, ["G1".to_owned()].into());
    }

    #[test]
    fn a_database_without_the_constant_flag_has_no_constant_global() {
        let db = database_with(
            "INSERT INTO globals (form_key, value_type, value) VALUES ('G1', 's', 1.0);
             ALTER TABLE globals DROP COLUMN constant;",
        );

        assert!(!db.schema().global_constant_column_present);
        assert!(db.get_globals().unwrap().constants.is_empty());
    }

    #[test]
    fn a_global_without_a_value_is_rejected_naming_it() {
        let db = database_with(
            "INSERT INTO globals (form_key, editor_id, value_type, value) VALUES ('G9', 'Empty', 's', NULL);",
        );

        let error = format!("{:#}", db.get_globals().unwrap_err());

        assert!(error.contains("G9"), "{error}");
    }
}
