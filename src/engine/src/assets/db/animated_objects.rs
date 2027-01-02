use rusqlite::{Connection, OptionalExtension};

#[derive(Debug, thiserror::Error)]
pub enum AnimatedObjectError {
    #[error("animated_objects table missing")]
    MissingTable,
    #[error("animated_objects column {0} missing")]
    MissingColumn(&'static str),
    #[error("animated_objects query failed: {0}")]
    Query(#[from] rusqlite::Error),
    #[error("animated object {0:?} not found")]
    NotFound(String),
    #[error("animated object {0:?} has duplicate editor IDs")]
    Duplicate(String),
    #[error("animated object {0:?} has no model")]
    MissingModel(String),
}

pub(crate) fn model_path(
    conn: &Connection,
    editor_id: &str,
) -> Result<String, AnimatedObjectError> {
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'animated_objects'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_none() {
        return Err(AnimatedObjectError::MissingTable);
    }

    let columns = super::schema::table_columns(conn, "animated_objects")?;
    for name in ["editor_id", "model_path"] {
        if !columns
            .iter()
            .any(|column| column.eq_ignore_ascii_case(name))
        {
            return Err(AnimatedObjectError::MissingColumn(name));
        }
    }

    let mut statement = conn.prepare_cached(
        "SELECT model_path FROM animated_objects WHERE editor_id COLLATE BINARY = ?1 LIMIT 2",
    )?;
    let mut rows = statement.query([editor_id])?;
    let first = rows
        .next()?
        .map(|row| row.get::<_, Option<String>>(0))
        .transpose()?;
    if rows.next()?.is_some() {
        return Err(AnimatedObjectError::Duplicate(editor_id.to_owned()));
    }
    match first {
        None => Err(AnimatedObjectError::NotFound(editor_id.to_owned())),
        Some(Some(path)) if !path.trim().is_empty() => Ok(path),
        _ => Err(AnimatedObjectError::MissingModel(editor_id.to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database(rows: &str) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(&format!(
            "CREATE TABLE animated_objects (editor_id TEXT COLLATE NOCASE, model_path TEXT); {rows}"
        ))
        .unwrap();
        conn
    }

    #[test]
    fn public_lookup_returns_model_path() {
        let conn = database("INSERT INTO animated_objects VALUES ('Sample', 'mesh.nif');");
        let db = crate::assets::db::DbClient::from_connection(conn).unwrap();
        assert!(
            matches!(db.get_animated_object_model_path("Sample"), Ok(path) if path == "mesh.nif")
        );
    }

    #[test]
    fn exact_id_returns_model_and_case_variant_does_not_match() {
        let conn = database("INSERT INTO animated_objects VALUES ('Sample', 'mesh.nif');");
        assert!(matches!(model_path(&conn, "Sample"), Ok(path) if path == "mesh.nif"));
        assert!(matches!(
            model_path(&conn, "sample"),
            Err(AnimatedObjectError::NotFound(_))
        ));
    }

    #[test]
    fn duplicate_editor_id_is_an_error() {
        let conn =
            database("INSERT INTO animated_objects VALUES ('Sample', 'a'), ('Sample', 'a');");
        assert!(matches!(
            model_path(&conn, "Sample"),
            Err(AnimatedObjectError::Duplicate(_))
        ));
    }

    #[test]
    fn null_and_blank_models_are_errors() {
        let conn = database("INSERT INTO animated_objects VALUES ('Null', NULL), ('Blank', '  ');");
        for id in ["Null", "Blank"] {
            assert!(matches!(
                model_path(&conn, id),
                Err(AnimatedObjectError::MissingModel(_))
            ));
        }
    }

    #[test]
    fn missing_table_is_distinct() {
        let conn = Connection::open_in_memory().unwrap();
        assert!(matches!(
            model_path(&conn, "Sample"),
            Err(AnimatedObjectError::MissingTable)
        ));
    }

    #[test]
    fn missing_column_is_distinct() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE animated_objects (editor_id TEXT);")
            .unwrap();
        assert!(matches!(
            model_path(&conn, "Sample"),
            Err(AnimatedObjectError::MissingColumn("model_path"))
        ));
    }

    #[test]
    fn missing_editor_id_column_is_distinct() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE animated_objects (model_path TEXT);")
            .unwrap();
        assert!(matches!(
            model_path(&conn, "Sample"),
            Err(AnimatedObjectError::MissingColumn("editor_id"))
        ));
    }

    #[test]
    fn invalid_model_type_is_sql_failure() {
        let conn = database("INSERT INTO animated_objects VALUES ('Sample', x'ff');");
        assert!(matches!(
            model_path(&conn, "Sample"),
            Err(AnimatedObjectError::Query(_))
        ));
    }
}
