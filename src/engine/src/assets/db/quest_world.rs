//! The references, cells, locations and NPC bases that quest alias fills and their conditions
//! read, as plain rows. Which references are read is decided here; what they mean is decided by
//! the quest simulation.

use std::collections::HashMap;

use rusqlite::Connection;

use crate::assets::db::rows::{collect_rows, flag, narrow};
use crate::assets::db::schema::DbSchema;

/// A placed reference with what fills and conditions ask about it.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedReferenceRow {
    pub form_key: String,
    pub base: String,
    pub cell: Option<String>,
    pub persistent: bool,
    /// The installer-resolved initial enable state.
    pub initially_hidden: bool,
    /// Raw major record flags; `None` for a database without the column.
    pub record_flags: Option<u32>,
    /// Bethesda units; `None` when any coordinate is NULL.
    pub position: Option<[f64; 3]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CellRow {
    pub form_key: String,
    pub worldspace: Option<String>,
    pub interior: bool,
    /// XLCN, `None` when the cell names no location.
    pub location: Option<String>,
    /// The position of an exterior cell in its worldspace; `None` for an interior cell.
    pub grid: Option<(i32, i32)>,
    /// The worldspace's persistent cell: it holds the persistent references, its grid position
    /// is a placeholder shared with the real cell at that position.
    pub persistent: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LocationRow {
    pub form_key: String,
    pub parent: Option<String>,
    pub keywords: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NpcRow {
    pub form_key: String,
    pub race: Option<String>,
    pub voice_type: Option<String>,
    /// Raw NPC flags (`npcs.flags`); `None` when the record has none stored.
    pub flags: Option<u32>,
    /// The default template (TPLT); `None` when absent or the database lacks the column.
    pub template: Option<String>,
    /// Raw template use flags; `None` when the database lacks the column.
    pub template_flags: Option<u32>,
    /// `None` when the database lacks the column.
    pub keywords: Option<Vec<String>>,
}

/// The template actor an NPC takes one group of traits from (TPTA).
#[derive(Debug, Clone, PartialEq)]
pub struct NpcTemplateSlot {
    pub npc: String,
    pub slot: u8,
    pub template: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NpcFactionMembership {
    pub npc: String,
    pub faction: String,
    pub rank: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FormListRow {
    pub form_key: String,
    pub entries: Vec<String>,
}

/// A linked reference (XLKR); `keyword` is `None` for the link without a keyword.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkedRefRow {
    pub reference: String,
    pub keyword: Option<String>,
    pub target: String,
}

/// Every row set the quest world facts are built from. A `None` set is a table or column the
/// database lacks, which leaves its answers unknown.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QuestWorldRows {
    pub references: Vec<PlacedReferenceRow>,
    pub cells: Vec<CellRow>,
    pub locations: Vec<LocationRow>,
    pub npcs: Vec<NpcRow>,
    pub npc_templates: Option<Vec<NpcTemplateSlot>>,
    pub npc_factions: Option<Vec<NpcFactionMembership>>,
    pub form_lists: Vec<FormListRow>,
    pub linked_refs: Option<Vec<LinkedRefRow>>,
    /// The name of each NPC base and location by form key; a record without a name has none.
    pub names: HashMap<String, String>,
    /// The keywords of each item base by form key (`items.keywords`, KWDA); an item whose record
    /// stores no keyword list is not here, so its keywords are unknown.
    pub item_keywords: HashMap<String, Vec<String>>,
    /// The keywords of every keyword-carrying record by form key (`form_keywords`, written by the
    /// Papyrus branch's installer); `None` when the table is absent. A form with no row has no
    /// keyword.
    pub form_keywords: Option<HashMap<String, Vec<String>>>,
}

/// The references a fill can find or a quest names: persistent references, placed actors, and
/// the references the location lists, the reference types, the forced aliases name and, when the
/// table exists, the references that link to another one: a near-alias fill asks each of them for
/// its reference types. The rest of the world's references exist only in loaded cells.
const REFERENCES_QUERY: &str = "SELECT form_key, base_object, cell_form_key, is_persistent, \
     initially_hidden, {record_flags}, position_x, position_y, position_z FROM placed_objects \
     WHERE is_persistent = 1 OR object_type LIKE 'PlacedNpc%' \
     OR form_key IN (SELECT ref FROM location_ref_entries WHERE ref IS NOT NULL) \
     OR form_key IN (SELECT ref FROM placed_location_ref_types) \
     OR form_key IN (SELECT forced_ref FROM quest_aliases WHERE forced_ref IS NOT NULL){linkers} \
     ORDER BY form_key";

impl QuestWorldRows {
    /// Callers check `DbSchema::quest_tables_present` first: the reference query reads the quest
    /// tables.
    pub(crate) fn from_connection(conn: &Connection, schema: DbSchema) -> anyhow::Result<Self> {
        Ok(Self {
            references: load_references(conn, schema)?,
            cells: load_cells(conn)?,
            locations: load_locations(conn)?,
            npcs: load_npcs(conn, schema)?,
            npc_templates: schema
                .npc_template_columns_present
                .then(|| load_npc_templates(conn))
                .transpose()?,
            npc_factions: schema
                .npc_factions_table_present
                .then(|| load_npc_factions(conn))
                .transpose()?,
            form_lists: load_form_lists(conn)?,
            linked_refs: schema
                .placed_linked_refs_table_present
                .then(|| load_linked_refs(conn))
                .transpose()?,
            names: load_names(conn)?,
            item_keywords: load_item_keywords(conn)?,
            form_keywords: load_form_keywords(conn, KeywordScope::EveryForm)?,
        })
    }
}

fn json_keys(json: Option<&str>, column: &str, row: &str) -> anyhow::Result<Vec<String>> {
    json.map_or(Ok(Vec::new()), |json| {
        serde_json::from_str(json)
            .map_err(|error| anyhow::anyhow!("{row}: {column} is not a list of form keys: {error}"))
    })
}

fn load_references(conn: &Connection, schema: DbSchema) -> anyhow::Result<Vec<PlacedReferenceRow>> {
    let record_flags = if schema.placed_object_light_columns_present {
        "record_flags"
    } else {
        "NULL"
    };
    let linkers = if schema.placed_linked_refs_table_present {
        " OR form_key IN (SELECT ref FROM placed_linked_refs)"
    } else {
        ""
    };
    let rows = collect_rows(
        conn,
        &REFERENCES_QUERY
            .replace("{record_flags}", record_flags)
            .replace("{linkers}", linkers),
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, Option<i64>>(4)?,
                row.get::<_, Option<i64>>(5)?,
                [
                    row.get::<_, Option<f64>>(6)?,
                    row.get::<_, Option<f64>>(7)?,
                    row.get::<_, Option<f64>>(8)?,
                ],
            ))
        },
    )?;
    rows.into_iter()
        .map(
            |(form_key, base, cell, persistent, hidden, record_flags, position)| {
                let row = format!("placed reference {form_key}");
                Ok(PlacedReferenceRow {
                    persistent: flag(persistent.unwrap_or(0), "is_persistent", &row)?,
                    initially_hidden: flag(hidden.unwrap_or(0), "initially_hidden", &row)?,
                    // The installer stores the 32 flag bits as a signed integer, so a set
                    // top bit reads back negative.
                    record_flags: record_flags
                        .map(|flags| {
                            narrow::<i32>(flags, "record_flags", &row)
                                .map(|bits| u32::from_ne_bytes(bits.to_ne_bytes()))
                        })
                        .transpose()?,
                    position: match position {
                        [Some(x), Some(y), Some(z)] => Some([x, y, z]),
                        _ => None,
                    },
                    form_key,
                    base,
                    cell,
                })
            },
        )
        .collect()
}

fn load_cells(conn: &Connection) -> anyhow::Result<Vec<CellRow>> {
    let rows = collect_rows(
        conn,
        "SELECT c.form_key, c.worldspace, c.is_interior, p.location, c.grid_x, c.grid_y, \
         COALESCE(c.is_worldspace_persistent_cell, 0) \
         FROM cells c LEFT JOIN cell_places p ON p.cell = c.form_key ORDER BY c.form_key",
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<i64>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<i64>>(4)?,
                row.get::<_, Option<i64>>(5)?,
                row.get::<_, i64>(6)?,
            ))
        },
    )?;
    rows.into_iter()
        .map(
            |(form_key, worldspace, interior, location, grid_x, grid_y, persistent)| {
                let row = format!("cell {form_key}");
                let grid = match (grid_x, grid_y) {
                    (Some(x), Some(y)) => {
                        Some((narrow(x, "grid_x", &row)?, narrow(y, "grid_y", &row)?))
                    }
                    (None, None) => None,
                    _ => anyhow::bail!("{row}: only one of grid_x and grid_y is set"),
                };
                Ok(CellRow {
                    interior: flag(interior.unwrap_or(0), "is_interior", &row)?,
                    form_key,
                    worldspace,
                    location,
                    grid,
                    persistent: flag(persistent, "is_worldspace_persistent_cell", &row)?,
                })
            },
        )
        .collect()
}

fn load_locations(conn: &Connection) -> anyhow::Result<Vec<LocationRow>> {
    let rows = collect_rows(
        conn,
        "SELECT form_key, parent_location, keywords FROM locations ORDER BY form_key",
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        },
    )?;
    rows.into_iter()
        .map(|(form_key, parent, keywords)| {
            let row = format!("location {form_key}");
            Ok(LocationRow {
                keywords: json_keys(keywords.as_deref(), "keywords", &row)?,
                form_key,
                parent,
            })
        })
        .collect()
}

fn load_names(conn: &Connection) -> anyhow::Result<HashMap<String, String>> {
    let rows = collect_rows(
        conn,
        "SELECT form_key, name FROM npcs UNION ALL SELECT form_key, name FROM locations",
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
    )?;
    Ok(rows
        .into_iter()
        .filter_map(|(form_key, name)| {
            Some((form_key, name.filter(|name| !name.trim().is_empty())?))
        })
        .collect())
}

/// Which forms `load_form_keywords` reads the keywords of.
#[derive(Clone, Copy)]
pub(super) enum KeywordScope {
    EveryForm,
    FurnitureOnly,
}

impl KeywordScope {
    fn query(self) -> &'static str {
        match self {
            Self::EveryForm => "SELECT form_key, keyword_form_key FROM form_keywords",
            Self::FurnitureOnly => {
                "SELECT form_key, keyword_form_key FROM form_keywords \
                 WHERE form_key IN (SELECT form_key FROM furniture)"
            }
        }
    }
}

/// The keywords of the forms in `scope` by form key, each list sorted; `None` when the table is
/// absent.
pub(super) fn load_form_keywords(
    conn: &Connection,
    scope: KeywordScope,
) -> anyhow::Result<Option<HashMap<String, Vec<String>>>> {
    let present: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'form_keywords')",
        [],
        |row| row.get(0),
    )?;
    if !present {
        return Ok(None);
    }
    let rows = collect_rows(
        conn,
        scope.query(),
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    )?;
    let mut by_form: HashMap<String, Vec<String>> = HashMap::new();
    for (form_key, keyword) in rows {
        by_form.entry(form_key).or_default().push(keyword);
    }
    by_form.values_mut().for_each(|keywords| keywords.sort());
    Ok(Some(by_form))
}

fn load_item_keywords(conn: &Connection) -> anyhow::Result<HashMap<String, Vec<String>>> {
    collect_rows(
        conn,
        "SELECT form_key, keywords FROM items WHERE keywords IS NOT NULL ORDER BY form_key",
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    )?
    .into_iter()
    .map(|(form_key, keywords)| {
        let keywords = json_keys(Some(&keywords), "keywords", &format!("item {form_key}"))?;
        Ok((form_key, keywords))
    })
    .collect()
}

fn load_npcs(conn: &Connection, schema: DbSchema) -> anyhow::Result<Vec<NpcRow>> {
    let template = if schema.npc_template_columns_present {
        "template, template_flags"
    } else {
        "NULL, NULL"
    };
    let keywords = if schema.npc_keyword_column_present {
        "keywords"
    } else {
        "NULL"
    };
    let rows = collect_rows(
        conn,
        &format!(
            "SELECT form_key, race, voice_type, flags, {template}, {keywords} FROM npcs \
             ORDER BY form_key"
        ),
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<i64>>(5)?,
                row.get::<_, Option<String>>(6)?,
            ))
        },
    )?;
    rows.into_iter()
        .map(
            |(form_key, race, voice_type, flags, template, template_flags, keywords)| {
                let row = format!("NPC {form_key}");
                let flags = flags
                    .map(|flags| {
                        flags.trim().parse::<u32>().map_err(|_| {
                            anyhow::anyhow!("{row}: flags `{flags}` is not a flag number")
                        })
                    })
                    .transpose()?;
                Ok(NpcRow {
                    flags,
                    template_flags: template_flags
                        .map(|value| narrow(value, "template_flags", &row))
                        .transpose()?,
                    keywords: schema
                        .npc_keyword_column_present
                        .then(|| json_keys(keywords.as_deref(), "keywords", &row))
                        .transpose()?,
                    form_key,
                    race,
                    voice_type,
                    template,
                })
            },
        )
        .collect()
}

fn load_npc_templates(conn: &Connection) -> anyhow::Result<Vec<NpcTemplateSlot>> {
    let rows = collect_rows(
        conn,
        "SELECT npc, slot, template FROM npc_template_actors ORDER BY npc, slot",
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        },
    )?;
    rows.into_iter()
        .map(|(npc, slot, template)| {
            Ok(NpcTemplateSlot {
                slot: narrow(slot, "slot", &format!("NPC {npc} template"))?,
                npc,
                template,
            })
        })
        .collect()
}

fn load_npc_factions(conn: &Connection) -> anyhow::Result<Vec<NpcFactionMembership>> {
    collect_rows(
        conn,
        "SELECT npc, faction, rank FROM npc_factions ORDER BY npc, faction",
        |row| {
            Ok(NpcFactionMembership {
                npc: row.get(0)?,
                faction: row.get(1)?,
                rank: row.get(2)?,
            })
        },
    )
}

fn load_form_lists(conn: &Connection) -> anyhow::Result<Vec<FormListRow>> {
    let rows = collect_rows(
        conn,
        "SELECT form_key, entries FROM form_lists ORDER BY form_key",
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
    )?;
    rows.into_iter()
        .map(|(form_key, entries)| {
            let row = format!("form list {form_key}");
            Ok(FormListRow {
                entries: json_keys(entries.as_deref(), "entries", &row)?,
                form_key,
            })
        })
        .collect()
}

fn load_linked_refs(conn: &Connection) -> anyhow::Result<Vec<LinkedRefRow>> {
    collect_rows(
        conn,
        "SELECT ref, keyword, target FROM placed_linked_refs ORDER BY ref, ord",
        |row| {
            Ok(LinkedRefRow {
                reference: row.get(0)?,
                keyword: row.get(1)?,
                target: row.get(2)?,
            })
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::test_support::{WITHOUT_SCRIPT_TABLES, database_with};

    fn rows(statements: &str) -> QuestWorldRows {
        database_with(statements)
            .get_quest_world()
            .unwrap()
            .unwrap()
    }

    #[test]
    fn the_searchable_references_are_the_persistent_the_actors_and_the_ones_the_quests_name() {
        let world = rows(
            "INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type, is_persistent,
                    position_x, position_y, position_z, rotation_x, rotation_y, rotation_z, initially_hidden)
             VALUES ('01:T.esm', 'C1:T.esm', 'B1:T.esm', 'PlacedObject', 1, 1, 2, 3, 0, 0, 0, 1),
                    ('02:T.esm', 'C1:T.esm', 'B2:T.esm', 'PlacedNpc', 0, 0, 0, 0, 0, 0, 0, 0),
                    ('03:T.esm', 'C1:T.esm', 'B1:T.esm', 'PlacedObject', 0, 0, 0, 0, 0, 0, 0, 0),
                    ('04:T.esm', 'C1:T.esm', 'B1:T.esm', 'PlacedObject', 0, 0, 0, 0, 0, 0, 0, 0),
                    ('05:T.esm', 'C1:T.esm', 'B1:T.esm', 'PlacedObject', 0, 0, 0, 0, 0, 0, 0, 0);
             INSERT INTO placed_location_ref_types (ref, ord, ref_type) VALUES ('04:T.esm', 0, 'RT:T.esm');",
        );

        let keys: Vec<&str> = world
            .references
            .iter()
            .map(|reference| reference.form_key.as_str())
            .collect();
        assert_eq!(keys, ["01:T.esm", "02:T.esm", "04:T.esm"]);
        let persistent = &world.references[0];
        assert!(persistent.persistent && persistent.initially_hidden);
        assert_eq!(persistent.position, Some([1.0, 2.0, 3.0]));
    }

    #[test]
    fn a_reference_that_links_to_another_is_loaded_with_the_link_table_and_not_without() {
        let placed = "INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type, is_persistent,
                    position_x, position_y, position_z, rotation_x, rotation_y, rotation_z, initially_hidden)
             VALUES ('01:T.esm', 'C1:T.esm', 'B1:T.esm', 'PlacedObject', 0, 0, 0, 0, 0, 0, 0, 0),
                    ('02:T.esm', 'C1:T.esm', 'B1:T.esm', 'PlacedObject', 0, 0, 0, 0, 0, 0, 0, 0);";
        let links =
            "INSERT INTO placed_linked_refs VALUES ('01:T.esm', 0, 'KW:T.esm', '02:T.esm');";
        let keys = |world: QuestWorldRows| -> Vec<String> {
            world
                .references
                .into_iter()
                .map(|reference| reference.form_key)
                .collect()
        };

        assert_eq!(keys(rows(&format!("{placed}{links}"))), ["01:T.esm"]);
        assert_eq!(
            keys(rows(&format!("{placed}{WITHOUT_SCRIPT_TABLES}"))),
            Vec::<String>::new()
        );
    }

    #[test]
    fn the_names_of_npcs_and_locations_are_read_and_a_blank_name_is_left_out() {
        let world = rows(
            "INSERT INTO npcs (form_key, name) VALUES ('0A:T.esm', 'Piper'), ('0B:T.esm', '  '), ('0C:T.esm', NULL);
             INSERT INTO locations (form_key, name) VALUES ('1A:T.esm', 'Diamond City'), ('1B:T.esm', NULL);",
        );

        assert_eq!(
            world.names,
            HashMap::from([
                ("0A:T.esm".to_owned(), "Piper".to_owned()),
                ("1A:T.esm".to_owned(), "Diamond City".to_owned()),
            ])
        );
    }

    #[test]
    fn npc_flags_are_read_from_their_stored_number_and_a_word_is_rejected() {
        let world = rows(
            "INSERT INTO npcs (form_key, race, voice_type, flags) VALUES ('0A:T.esm', 'RA:T.esm', 'VT:T.esm', '33');",
        );
        assert_eq!(world.npcs[0].flags, Some(33));

        let error =
            database_with("INSERT INTO npcs (form_key, flags) VALUES ('0A:T.esm', '\"Female\"');")
                .get_quest_world()
                .unwrap_err();
        assert!(format!("{error:#}").contains("NPC 0A:T.esm"), "{error:#}");
    }

    #[test]
    fn the_tables_an_older_installer_did_not_write_read_as_unknown() {
        let world = rows(&format!(
            "DROP TABLE npc_template_actors; {WITHOUT_SCRIPT_TABLES}"
        ));

        assert_eq!(world.npc_templates, None);
        assert_eq!(world.linked_refs, None);
    }

    #[test]
    fn the_installer_schema_has_the_npc_template_table_so_templates_read_as_known() {
        let world = rows(WITHOUT_SCRIPT_TABLES);

        assert_eq!(world.npc_templates, Some(Vec::new()));
    }

    #[test]
    fn linked_references_are_read_when_the_table_exists() {
        let world = rows(
            "INSERT INTO placed_linked_refs VALUES ('01:T.esm', 1, 'KW:T.esm', '03:T.esm'),
                                                   ('01:T.esm', 0, NULL, '02:T.esm');",
        );

        assert_eq!(
            world.linked_refs,
            Some(vec![
                LinkedRefRow {
                    reference: "01:T.esm".into(),
                    keyword: None,
                    target: "02:T.esm".into(),
                },
                LinkedRefRow {
                    reference: "01:T.esm".into(),
                    keyword: Some("KW:T.esm".into()),
                    target: "03:T.esm".into(),
                },
            ])
        );
    }

    #[test]
    fn locations_carry_their_parent_and_keywords_and_cells_their_location() {
        let world = rows(
            "INSERT INTO locations (form_key, parent_location, keywords) VALUES
                 ('L1:T.esm', NULL, '[\"K1:T.esm\"]'), ('L2:T.esm', 'L1:T.esm', NULL);
             INSERT INTO cells (form_key, worldspace, is_interior) VALUES ('C1:T.esm', NULL, 1);
             INSERT INTO cells (form_key, worldspace, grid_x, grid_y, is_interior)
                 VALUES ('C2:T.esm', 'W1:T.esm', -3, 7, 0);
             INSERT INTO cell_places (cell, location) VALUES ('C1:T.esm', 'L2:T.esm');",
        );

        assert_eq!(
            world.locations,
            [
                LocationRow {
                    form_key: "L1:T.esm".into(),
                    parent: None,
                    keywords: vec!["K1:T.esm".into()],
                },
                LocationRow {
                    form_key: "L2:T.esm".into(),
                    parent: Some("L1:T.esm".into()),
                    keywords: Vec::new(),
                },
            ]
        );
        assert_eq!(
            world.cells,
            [
                CellRow {
                    form_key: "C1:T.esm".into(),
                    worldspace: None,
                    interior: true,
                    location: Some("L2:T.esm".into()),
                    grid: None,
                    persistent: false,
                },
                CellRow {
                    form_key: "C2:T.esm".into(),
                    worldspace: Some("W1:T.esm".into()),
                    interior: false,
                    location: None,
                    grid: Some((-3, 7)),
                    persistent: false,
                },
            ]
        );
    }

    #[test]
    fn a_worldspaces_persistent_cell_is_flagged_beside_the_real_cell_at_its_grid_position() {
        let world = rows(
            "INSERT INTO cells (form_key, worldspace, grid_x, grid_y, is_interior, is_worldspace_persistent_cell)
             VALUES ('C1:T.esm', 'W1:T.esm', 0, 0, 0, 1), ('C2:T.esm', 'W1:T.esm', 0, 0, 0, 0),
                    ('C3:T.esm', 'W1:T.esm', 1, 0, 0, NULL);",
        );

        let persistent: Vec<(&str, bool)> = world
            .cells
            .iter()
            .map(|cell| (cell.form_key.as_str(), cell.persistent))
            .collect();
        assert_eq!(
            persistent,
            [("C1:T.esm", true), ("C2:T.esm", false), ("C3:T.esm", false)]
        );
    }

    #[test]
    fn form_keywords_are_read_when_the_table_exists_and_absent_without_it() {
        assert_eq!(rows(WITHOUT_SCRIPT_TABLES).form_keywords, None);

        let world = rows(
            "INSERT INTO form_keywords VALUES ('F1:T.esm', 'K2:T.esm'), ('F1:T.esm', 'K1:T.esm'),
                 ('F2:T.esm', 'K1:T.esm');",
        );

        assert_eq!(
            world.form_keywords,
            Some(HashMap::from([
                (
                    "F1:T.esm".to_owned(),
                    vec!["K1:T.esm".to_owned(), "K2:T.esm".to_owned()]
                ),
                ("F2:T.esm".to_owned(), vec!["K1:T.esm".to_owned()]),
            ]))
        );
    }

    #[test]
    fn item_keywords_are_read_for_the_items_that_store_a_list() {
        let world = rows(
            "INSERT INTO items (form_key, item_type, name, keywords) VALUES
                 ('I1:T.esm', 'MISC', 'Listed', '[\"K1:T.esm\",\"K2:T.esm\"]'),
                 ('I2:T.esm', 'MISC', 'Empty list', '[]'),
                 ('I3:T.esm', 'MISC', 'No list', NULL);",
        );

        assert_eq!(
            world.item_keywords,
            HashMap::from([
                (
                    "I1:T.esm".to_owned(),
                    vec!["K1:T.esm".to_owned(), "K2:T.esm".to_owned()]
                ),
                ("I2:T.esm".to_owned(), Vec::new()),
            ])
        );
    }

    #[test]
    fn a_malformed_item_keyword_list_fails_the_read_naming_the_item() {
        let error = database_with(
            "INSERT INTO items (form_key, item_type, name, keywords) VALUES ('I1:T.esm', 'MISC', 'Bad', 'oops');",
        )
        .get_quest_world()
        .unwrap_err()
        .to_string();

        assert!(error.starts_with("item I1:T.esm: keywords is not a list of form keys"));
    }
}
