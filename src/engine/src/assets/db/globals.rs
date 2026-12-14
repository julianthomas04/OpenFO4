use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension};

use crate::assets::db::conditions::load_globals;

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
}

pub(crate) fn load_global_table(conn: &Connection) -> anyhow::Result<GlobalTable> {
    let (values, form_keys) = load_globals(conn)?;
    Ok(GlobalTable { values, form_keys })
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
    fn a_global_without_a_value_is_rejected_naming_it() {
        let db = database_with(
            "INSERT INTO globals (form_key, editor_id, value_type, value) VALUES ('G9', 'Empty', 's', NULL);",
        );

        let error = format!("{:#}", db.get_globals().unwrap_err());

        assert!(error.contains("G9"), "{error}");
    }
}
