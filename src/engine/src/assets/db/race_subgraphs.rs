//! RACE subgraph data: the race a race takes its subgraphs from, and the subgraph rows of a race.

use anyhow::Context;
use rusqlite::{Connection, OptionalExtension};

/// One `race_subgraphs` row, with the JSON columns parsed. `role` and `perspective` are the
/// installer's enum names, interpreted by the animation layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RaceSubgraphRow {
    pub ordinal: u32,
    pub role: String,
    pub perspective: String,
    pub behavior_graph: String,
    pub actor_keywords: Vec<String>,
    pub target_keywords: Vec<String>,
    pub anim_paths: Vec<String>,
}

type RawRow = (
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

impl RaceSubgraphRow {
    /// The subgraphs the race itself stores, in record order.
    pub fn list_for_race(conn: &Connection, race: &str) -> anyhow::Result<Vec<Self>> {
        let mut stmt = conn.prepare(
            "SELECT ordinal, role, perspective, behavior_graph, actor_keywords, target_keywords, anim_paths
             FROM race_subgraphs WHERE race = ? ORDER BY ordinal",
        )?;
        let raw = stmt
            .query_map(rusqlite::params![race], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            })?
            .collect::<Result<Vec<RawRow>, _>>()?;
        raw.into_iter()
            .map(|row| Self::from_raw(race, row))
            .collect()
    }

    fn from_raw(
        race: &str,
        (ordinal, role, perspective, behavior_graph, actor, target, paths): RawRow,
    ) -> anyhow::Result<Self> {
        let row = format!("race_subgraphs '{race}' #{ordinal}");
        Ok(Self {
            ordinal: super::rows::narrow(ordinal, "ordinal", &row)?,
            role: super::rows::required(role, "role", &row)?,
            perspective: super::rows::required(perspective, "perspective", &row)?,
            behavior_graph: super::rows::required(behavior_graph, "behavior_graph", &row)?,
            actor_keywords: json_list(actor, "actor_keywords", &row)?,
            target_keywords: json_list(target, "target_keywords", &row)?,
            anim_paths: json_list(paths, "anim_paths", &row)?,
        })
    }
}

/// A missing list is an empty one: a subgraph without keywords or paths stores NULL or `[]`.
fn json_list(stored: Option<String>, column: &str, row: &str) -> anyhow::Result<Vec<String>> {
    stored
        .map(|json| serde_json::from_str(&json))
        .transpose()
        .with_context(|| format!("{row}: {column} is not a JSON array of strings"))
        .map(Option::unwrap_or_default)
}

/// The race this race takes its subgraphs from (`SRAC`); `None` when it has no template.
/// Errors when the race is not in the database.
pub fn template_race(conn: &Connection, race: &str) -> anyhow::Result<Option<String>> {
    let row: Option<Option<String>> = conn
        .query_row(
            "SELECT template_race FROM races WHERE form_key = ?",
            rusqlite::params![race],
            |row| row.get(0),
        )
        .optional()?;
    row.ok_or_else(|| anyhow::anyhow!("race '{race}' is not in the database"))
}

/// The form key of the race with this editor id; `None` when no race has it, an error when
/// several do.
pub fn race_form_key(conn: &Connection, editor_id: &str) -> anyhow::Result<Option<String>> {
    let mut stmt = conn.prepare_cached("SELECT form_key FROM races WHERE editor_id = ?")?;
    let mut form_keys = stmt
        .query_map(rusqlite::params![editor_id], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    match form_keys.len() {
        0 | 1 => Ok(form_keys.pop()),
        count => anyhow::bail!("{count} races have the editor id '{editor_id}'"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::database_with;
    use super::*;

    #[test]
    fn rows_come_back_in_record_order_with_their_lists_parsed() {
        let db = database_with(
            r#"INSERT INTO race_subgraphs VALUES
                 ('R', 2, 'MT', 'First', 'b.hkx', NULL, NULL, NULL),
                 ('R', 1, 'Weapon', 'Third', 'a.hkx', '["k1"]', '["k2","k3"]', '["p\\a","p\\b"]'),
                 ('Other', 0, 'MT', 'First', 'c.hkx', NULL, NULL, NULL);"#,
        );
        let rows = db.get_race_subgraph_rows("R").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0],
            RaceSubgraphRow {
                ordinal: 1,
                role: "Weapon".into(),
                perspective: "Third".into(),
                behavior_graph: "a.hkx".into(),
                actor_keywords: vec!["k1".into()],
                target_keywords: vec!["k2".into(), "k3".into()],
                anim_paths: vec![r"p\a".into(), r"p\b".into()],
            }
        );
        assert!(rows[1].actor_keywords.is_empty() && rows[1].anim_paths.is_empty());
    }

    #[test]
    fn a_row_without_a_behavior_graph_names_itself_in_the_error() {
        let db = database_with(
            "INSERT INTO race_subgraphs VALUES ('R', 4, 'MT', 'First', NULL, NULL, NULL, NULL);",
        );
        let error = db.get_race_subgraph_rows("R").unwrap_err().to_string();
        assert!(
            error.contains("'R' #4") && error.contains("behavior_graph"),
            "{error}"
        );
    }

    #[test]
    fn a_malformed_keyword_list_is_an_error() {
        let db = database_with(
            "INSERT INTO race_subgraphs VALUES ('R', 0, 'MT', 'First', 'a.hkx', 'nope', NULL, NULL);",
        );
        let error = format!("{:#}", db.get_race_subgraph_rows("R").unwrap_err());
        assert!(error.contains("actor_keywords"), "{error}");
    }

    #[test]
    fn the_template_of_a_race_is_read_and_an_unknown_race_is_an_error() {
        let db = database_with(
            "INSERT INTO races (form_key, editor_id, template_race) VALUES ('A', 'RaceA', 'B'), ('B', 'RaceB', NULL);",
        );
        assert_eq!(db.get_race_template("A").unwrap(), Some("B".to_owned()));
        assert_eq!(db.get_race_template("B").unwrap(), None);
        assert!(db.get_race_template("Z").is_err());
    }

    #[test]
    fn a_race_is_found_by_editor_id() {
        let db = database_with("INSERT INTO races (form_key, editor_id) VALUES ('A', 'RaceA');");
        assert_eq!(db.get_race_form_key("RaceA").unwrap(), Some("A".to_owned()));
        assert_eq!(db.get_race_form_key("Missing").unwrap(), None);
    }
}
