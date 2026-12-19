//! Shared helpers for turning database rows into typed values with errors that name the row.

use anyhow::Context;
use rusqlite::{Connection, Row};

/// Form keys per `IN` list; far below `SQLite`'s bound-variable limit.
const KEY_CHUNK: usize = 500;

/// A column holding a JSON array of form keys.
pub(super) fn form_key_list(json: &str, row: &str) -> anyhow::Result<Vec<String>> {
    serde_json::from_str(json).with_context(|| format!("{row}: not a JSON array of form keys"))
}

/// Runs `sql` for the rows whose key is in `keys`, in lists of bounded size; `{placeholders}` in
/// `sql` stands for the `?` list.
pub(super) fn query_by_keys<T>(
    conn: &Connection,
    sql: &str,
    keys: &[String],
    mut read: impl FnMut(&Row) -> rusqlite::Result<T>,
) -> anyhow::Result<Vec<T>> {
    let mut found = Vec::new();
    for chunk in keys.chunks(KEY_CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(", ");
        let mut stmt = conn.prepare(&sql.replace("{placeholders}", &placeholders))?;
        for row in stmt.query_map(rusqlite::params_from_iter(chunk), &mut read)? {
            found.push(row?);
        }
    }
    Ok(found)
}

/// Keys per `IN (...)` list, well below `SQLite`'s parameter limit.
pub(super) const KEYS_PER_QUERY: usize = 500;

/// `count` comma-separated `?` placeholders.
pub(super) fn placeholders(count: usize) -> String {
    vec!["?"; count].join(", ")
}

pub(super) fn narrow<T: TryFrom<i64>>(value: i64, column: &str, row: &str) -> anyhow::Result<T> {
    T::try_from(value).map_err(|_| anyhow::anyhow!("{row}: {column} {value} is out of range"))
}

pub(super) fn required<T>(value: Option<T>, column: &str, row: &str) -> anyhow::Result<T> {
    value.ok_or_else(|| anyhow::anyhow!("{row}: {column} is NULL"))
}

pub(super) fn flag(value: i64, column: &str, row: &str) -> anyhow::Result<bool> {
    match value {
        0 => Ok(false),
        1 => Ok(true),
        other => anyhow::bail!("{row}: {column} {other} is not 0 or 1"),
    }
}

/// The flags of a sound category, stored as decimal integer text; no flags when the column is NULL.
pub(super) fn category_flags(text: Option<&str>, row: &str) -> anyhow::Result<u32> {
    text.map_or(Ok(0), |text| {
        text.parse()
            .map_err(|_| anyhow::anyhow!("{row}: flags `{text}` is not an unsigned integer"))
    })
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "the database stores f32 values widened to REAL"
)]
pub(super) fn real32(value: f64) -> f32 {
    value as f32
}

pub(super) enum DefaultObjectSlot {
    Absent,
    Empty,
    Target(String),
}

pub(super) fn default_object_slot(
    conn: &Connection,
    slot: &str,
) -> rusqlite::Result<DefaultObjectSlot> {
    use rusqlite::OptionalExtension;
    let row: Option<Option<String>> = conn
        .query_row(
            "SELECT target FROM default_object_slots WHERE slot = ?",
            rusqlite::params![slot],
            |row| row.get(0),
        )
        .optional()?;
    Ok(match row {
        None => DefaultObjectSlot::Absent,
        Some(None) => DefaultObjectSlot::Empty,
        Some(Some(target)) => DefaultObjectSlot::Target(target),
    })
}

pub(super) fn collect_rows<T>(
    conn: &Connection,
    sql: &str,
    map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> anyhow::Result<Vec<T>> {
    let mut stmt = conn
        .prepare(sql)
        .with_context(|| format!("preparing `{sql}`"))?;
    let rows = stmt
        .query_map([], map)?
        .collect::<Result<Vec<_>, _>>()
        .with_context(|| format!("reading `{sql}`"))?;
    Ok(rows)
}
