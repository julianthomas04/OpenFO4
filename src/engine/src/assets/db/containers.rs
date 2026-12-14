use crate::assets::db::schema::{DbSchema, container_select_list};

pub struct Container {
    pub form_key: Option<String>,
    pub editor_id: Option<String>,
    pub name: Option<String>,
    pub model_path: Option<String>,
    pub open_sound: Option<String>,
    pub close_sound: Option<String>,
    pub flags: Option<String>,
    pub items: Option<String>,
    pub is_marker: bool,
    /// The sound Take All plays; `None` when absent or the database predates the column.
    pub take_all_sound: Option<String>,
    /// The form list restricting what may be stored; `None` when absent or the database predates
    /// the column.
    pub filter_list: Option<String>,
}

fn row_to_container(row: &rusqlite::Row) -> rusqlite::Result<Container> {
    Ok(Container {
        form_key: row.get(0)?,
        editor_id: row.get(1)?,
        name: row.get(2)?,
        model_path: row.get(3)?,
        open_sound: row.get(4)?,
        close_sound: row.get(5)?,
        flags: row.get(6)?,
        items: row.get(7)?,
        is_marker: row.get(8)?,
        take_all_sound: row.get(9)?,
        filter_list: row.get(10)?,
    })
}

impl Container {
    pub fn get(
        form_key: &str,
        conn: &rusqlite::Connection,
        schema: DbSchema,
    ) -> anyhow::Result<Self> {
        Ok(conn.query_row(
            &format!(
                "SELECT form_key, editor_id, name, model_path,
                        open_sound, close_sound, flags, items, is_marker, {}
                 FROM containers WHERE form_key = ?",
                container_select_list(schema)
            ),
            rusqlite::params![form_key],
            row_to_container,
        )?)
    }

    pub fn get_all(conn: &rusqlite::Connection, schema: DbSchema) -> anyhow::Result<Vec<Self>> {
        let mut stmt = conn.prepare(&format!(
            "SELECT form_key, editor_id, name, model_path,
                    open_sound, close_sound, flags, items, is_marker, {}
             FROM containers",
            container_select_list(schema)
        ))?;

        Ok(stmt
            .query_map([], row_to_container)?
            .collect::<Result<Vec<_>, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use crate::assets::db::test_support::database_with;

    #[test]
    fn the_take_all_sound_and_filter_list_are_read() {
        let db = database_with(
            "INSERT INTO containers (form_key, take_all_sound, filter_list)
             VALUES ('0A:T.esm', '0B:T.esm', '0C:T.esm'), ('0D:T.esm', NULL, NULL)",
        );

        let rows = db.get_containers().unwrap();

        let find = |key: &str| {
            rows.iter()
                .find(|c| c.form_key.as_deref() == Some(key))
                .unwrap()
        };
        assert_eq!(find("0A:T.esm").take_all_sound.as_deref(), Some("0B:T.esm"));
        assert_eq!(find("0A:T.esm").filter_list.as_deref(), Some("0C:T.esm"));
        assert_eq!(find("0D:T.esm").take_all_sound, None);
        assert_eq!(find("0D:T.esm").filter_list, None);
    }

    #[test]
    fn a_database_without_the_extra_columns_still_loads_with_both_absent() {
        let db = database_with(
            "ALTER TABLE containers DROP COLUMN take_all_sound;
             ALTER TABLE containers DROP COLUMN filter_list;
             INSERT INTO containers (form_key) VALUES ('0A:T.esm')",
        );

        let rows = db.get_containers().unwrap();

        assert!(!db.schema().container_columns_present);
        assert_eq!(
            (rows[0].take_all_sound.clone(), rows[0].filter_list.clone()),
            (None, None)
        );
    }
}
