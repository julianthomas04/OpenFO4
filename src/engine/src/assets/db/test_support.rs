//! A database built from the installer's own schema, for tests elsewhere in the crate.

use std::path::{Path, PathBuf};

use rusqlite::Connection;

use super::DbClient;
use crate::assets::layout::data_dir;
use crate::assets::{AssetRootEnv, resolve_asset_root};

const SCHEMA: &str = include_str!("../../../../installer/file_converters/esm_schema.sql");

/// Statements for a database from an installer that predates the script tables.
pub(crate) const WITHOUT_SCRIPT_TABLES: &str =
    "DROP TABLE script_attachments; DROP TABLE script_fragments;
     DROP TABLE placed_linked_refs; DROP TABLE form_keywords;";

/// The keyword form key that [`WITH_FORCE_FIRST_PERSON_KEYWORD`] gives the editor id
/// `FurnitureForce1stPerson`, as the furniture catalog looks it up when it loads.
pub(crate) const FORCE_FIRST_PERSON_KEYWORD_KEY: &str = "0B0F01:Test.esm";

/// The one `keywords` row a database needs for the furniture catalog to load.
pub(crate) const WITH_FORCE_FIRST_PERSON_KEYWORD: &str = "INSERT INTO keywords (form_key, editor_id) VALUES ('0B0F01:Test.esm', 'FurnitureForce1stPerson');";

/// The real schema in memory; `statements` run on it before the client reads it, and may drop
/// columns to stand for a database from an older installer.
pub(crate) fn database_with(statements: &str) -> DbClient {
    open_database_with(statements).unwrap()
}

/// [`database_with`] that hands back the error of opening a database whose schema `statements`
/// left torn.
pub(crate) fn open_database_with(statements: &str) -> anyhow::Result<DbClient> {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
    conn.execute_batch(statements).unwrap();
    DbClient::from_connection(conn)
}

/// [`database_with`] written to the file `path`, for code that opens the database by path.
pub(crate) fn database_file_with(path: &Path, statements: &str) {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
    conn.execute_batch(statements).unwrap();
}

/// The converted installation's database: `OPENFO4_DB`, else the install `OPENFO4_INSTALL_DIR`
/// names. For ignored real-install tests.
pub(crate) fn installed_database() -> DbClient {
    DbClient::new(&installed_database_path()).unwrap()
}

/// The path [`installed_database`] opens.
pub(crate) fn installed_database_path() -> String {
    let path = std::env::var_os("OPENFO4_DB").map_or_else(
        || {
            let root = resolve_asset_root(
                &AssetRootEnv::from_process(),
                Path::new(env!("CARGO_MANIFEST_DIR")),
            )
            .expect("set OPENFO4_INSTALL_DIR to a converted installation");
            PathBuf::from(format!("{}/data.db", data_dir(root.to_str().unwrap())))
        },
        PathBuf::from,
    );
    path.to_str()
        .expect("the installed database path is UTF-8")
        .to_owned()
}
