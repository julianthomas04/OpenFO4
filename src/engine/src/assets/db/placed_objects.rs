use rusqlite::{Connection, OptionalExtension};

use crate::assets::db::cells::Cell;
use crate::assets::db::schema::{
    DbSchema, placed_object_item_select_list, placed_object_light_select_list,
    placed_object_lock_select_list, placed_object_owner_rank_select_list,
    placed_object_ragdoll_pose_select_list,
};

pub struct PlacedObject {
    pub form_key: Option<String>,
    pub cell_form_key: Option<String>,
    pub base_object: Option<String>,
    pub object_type: Option<String>,
    pub is_persistent: bool,
    pub position_x: f64,
    pub position_y: f64,
    pub position_z: f64,
    pub rotation_x: f64,
    pub rotation_y: f64,
    pub rotation_z: f64,
    pub scale: f64,
    pub is_initially_disabled: bool,
    pub enable_parent: Option<String>,
    pub enable_parent_opposite: bool,
    pub is_in_precombined: bool,
    pub has_primitive: bool,
    /// MSWP `form_key` from the ref's XMSP subrecord; overrides the base
    /// record's swap (`base_material_swaps`).
    pub material_swap: Option<String>,
    pub extra_data: Option<String>,
    /// Installer-resolved initial enable state: `InitiallyDisabled` flag for
    /// roots, XESP chain verdict for enable-parented refs (parent state XOR
    /// opposite flag). The spawn filter — supersedes checking
    /// `is_initially_disabled` / `enable_parent` directly.
    pub initially_hidden: bool,
    /// XRDS of a light ref: a signed delta on the base LIGH radius (read
    /// from the `radius_override` column).
    pub radius_delta: Option<f64>,
    /// XLIG fields; `None` when the ref carries no XLIG.
    pub light_fov_pm: Option<f64>,
    pub light_fade_pm: Option<f64>,
    pub light_end_distance_cap: Option<f64>,
    pub light_shadow_depth_bias: Option<f64>,
    pub light_near_clip: Option<f64>,
    pub light_volumetric_intensity: Option<f64>,
    /// Raw major record flags (`CastsShadows` 0x200, `NeverFades` 0x10000,
    /// `DoesNotLightLandscape` 0x20000, `DoesNotLightWater` 0x100 on light refs).
    pub record_flags: Option<i64>,
    /// Raw XRGD subrecord: the authored pose of every ragdoll bone, 28 bytes
    /// per bone (`sim::ragdoll_pose` decodes it). `None` when the ref carries
    /// none or the database predates the column.
    pub ragdoll_pose: Option<Vec<u8>>,
    /// XCNT: the stack count of a placed item; `None` when the ref carries none or the database
    /// predates the column.
    pub item_count: Option<i64>,
    /// Form key of the NPC or faction owning the ref (its own XOWN, else its cell's); `None` when
    /// unowned or the database predates the column.
    pub owner: Option<String>,
    /// XLIB: the leveled item the ref stands for; `None` when absent or the database predates the
    /// column.
    pub leveled_item: Option<String>,
    /// XLOC lock level as stored (a byte: 1, 25, 50, 75, 100 for the picking levels, 251..=255 for
    /// the special levels of the library's `LockLevel`); `None` when the ref has no lock or the database predates the column.
    pub lock_level: Option<i64>,
    /// XLOC key form key; `None` when the ref has no lock or names no key.
    pub lock_key: Option<String>,
    /// XLOC flag byte as the record library numbers it (`LeveledLock` is 0x1 there, raw leveled
    /// locks hold 4, so the relation to the raw byte is unverified); `None` when the ref has no lock.
    pub lock_flags: Option<i64>,
    /// XRNK: the faction rank the owner requires (the ref's own, else its cell's when the ref has
    /// no owner of its own); `None` when absent or the database predates the column.
    pub owner_rank: Option<i64>,
}

fn row_to_placed_object(row: &rusqlite::Row) -> rusqlite::Result<PlacedObject> {
    Ok(PlacedObject {
        form_key: row.get(0)?,
        cell_form_key: row.get(1)?,
        base_object: row.get(2)?,
        object_type: row.get(3)?,
        is_persistent: row.get(4)?,
        position_x: row.get(5)?,
        position_y: row.get(6)?,
        position_z: row.get(7)?,
        rotation_x: row.get(8)?,
        rotation_y: row.get(9)?,
        rotation_z: row.get(10)?,
        scale: row.get(11)?,
        is_initially_disabled: row.get(12)?,
        enable_parent: row.get(13)?,
        enable_parent_opposite: row.get(14)?,
        is_in_precombined: row.get(15)?,
        has_primitive: row.get(16)?,
        material_swap: row.get(17)?,
        extra_data: row.get(18)?,
        initially_hidden: row.get(19)?,
        radius_delta: row.get(20)?,
        light_fov_pm: row.get(21)?,
        light_fade_pm: row.get(22)?,
        light_end_distance_cap: row.get(23)?,
        light_shadow_depth_bias: row.get(24)?,
        light_near_clip: row.get(25)?,
        light_volumetric_intensity: row.get(26)?,
        record_flags: row.get(27)?,
        ragdoll_pose: row.get(28)?,
        item_count: row.get(29)?,
        owner: row.get(30)?,
        leveled_item: row.get(31)?,
        lock_level: row.get(32)?,
        lock_key: row.get(33)?,
        lock_flags: row.get(34)?,
        owner_rank: row.get(35)?,
    })
}

const BASE_COLUMNS: &[&str] = &[
    "form_key",
    "cell_form_key",
    "base_object",
    "object_type",
    "is_persistent",
    "position_x",
    "position_y",
    "position_z",
    "rotation_x",
    "rotation_y",
    "rotation_z",
    "scale",
    "is_initially_disabled",
    "enable_parent",
    "enable_parent_opposite",
    "is_in_precombined",
    "has_primitive",
    "material_swap",
    "extra_data",
    "initially_hidden",
];

/// Column list feeding [`row_to_placed_object`], whose positional `row.get`
/// indices follow this order. `prefix` qualifies each column (`"po."`).
fn select_columns(schema: DbSchema, prefix: &str) -> String {
    let base = BASE_COLUMNS
        .iter()
        .map(|column| format!("{prefix}{column}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "{base}, {}, {}, {}, {}, {}",
        placed_object_light_select_list(schema, prefix),
        placed_object_ragdoll_pose_select_list(schema, prefix),
        placed_object_item_select_list(schema, prefix),
        placed_object_lock_select_list(schema, prefix),
        placed_object_owner_rank_select_list(schema, prefix)
    )
}

/// Base objects named in one statement, well under SQLite's limit on bound parameters.
#[cfg(test)]
const BASES_PER_QUERY: usize = 500;

impl PlacedObject {
    /// The interior cells that place a visible reference of any of `base_objects`, in form key order.
    #[cfg(test)]
    pub fn interior_cells_placing(
        base_objects: &[&str],
        conn: &Connection,
    ) -> anyhow::Result<Vec<String>> {
        let mut cells = Vec::new();
        for chunk in base_objects.chunks(BASES_PER_QUERY) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let mut stmt = conn.prepare(&format!(
                "SELECT DISTINCT po.cell_form_key
                 FROM placed_objects po
                 JOIN cells c ON c.form_key = po.cell_form_key
                 WHERE c.is_interior = 1 AND po.initially_hidden = 0
                   AND po.base_object IN ({placeholders})"
            ))?;
            let found = stmt.query_map(rusqlite::params_from_iter(chunk), |row| row.get(0))?;
            for cell in found {
                cells.push(cell?);
            }
        }
        cells.sort();
        cells.dedup();
        Ok(cells)
    }

    /// A reference that exists only at runtime (a dropped item): enabled, not persistent, no
    /// cell, unowned, scale 1, `item_count` set. `position` is in Bethesda space as the stored
    /// rows carry it; `rotation_z` is the Bethesda Z rotation in radians (x and y are 0).
    pub fn runtime(
        form_key: String,
        base_object: String,
        position: [f64; 3],
        rotation_z: f64,
        item_count: i64,
    ) -> Self {
        Self {
            form_key: Some(form_key),
            cell_form_key: None,
            base_object: Some(base_object),
            object_type: Some("PlacedObject".to_owned()),
            is_persistent: false,
            position_x: position[0],
            position_y: position[1],
            position_z: position[2],
            rotation_x: 0.0,
            rotation_y: 0.0,
            rotation_z,
            scale: 1.0,
            is_initially_disabled: false,
            enable_parent: None,
            enable_parent_opposite: false,
            is_in_precombined: false,
            has_primitive: false,
            material_swap: None,
            extra_data: None,
            initially_hidden: false,
            radius_delta: None,
            light_fov_pm: None,
            light_fade_pm: None,
            light_end_distance_cap: None,
            light_shadow_depth_bias: None,
            light_near_clip: None,
            light_volumetric_intensity: None,
            record_flags: None,
            ragdoll_pose: None,
            item_count: Some(item_count),
            owner: None,
            leveled_item: None,
            lock_level: None,
            lock_key: None,
            lock_flags: None,
            owner_rank: None,
        }
    }

    pub fn get(
        cell: &str,
        conn: &rusqlite::Connection,
        schema: DbSchema,
    ) -> anyhow::Result<Vec<Self>> {
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {} FROM placed_objects WHERE cell_form_key = ?",
            select_columns(schema, "")
        ))?;

        Ok(stmt
            .query_map(rusqlite::params![cell], row_to_placed_object)?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn get_for_cells(
        cells: &[Cell],
        conn: &rusqlite::Connection,
        schema: DbSchema,
    ) -> anyhow::Result<Vec<Self>> {
        let keys: Vec<&str> = cells.iter().filter_map(|c| c.form_key.as_deref()).collect();

        if keys.is_empty() {
            return Ok(Vec::new());
        }

        let placeholders: String = keys.iter().map(|_| "?").collect::<Vec<_>>().join(",");
        let sql = format!(
            "SELECT {} FROM placed_objects WHERE cell_form_key IN ({})",
            select_columns(schema, ""),
            placeholders
        );

        let mut stmt = conn.prepare(&sql)?;
        let params: Vec<&dyn rusqlite::types::ToSql> = keys
            .iter()
            .map(|k| k as &dyn rusqlite::types::ToSql)
            .collect();

        Ok(stmt
            .query_map(params.as_slice(), row_to_placed_object)?
            .collect::<Result<Vec<_>, _>>()?)
    }

    /// Per-interior-cell anchor of its spawnable placements: the per-axis median
    /// of their positions, in Bethesda units `(cell_form_key, x, y, z)`. Used at
    /// boot to precompute each interior's start position. Only objects that
    /// actually spawn (`initially_hidden = 0`) count, and the median rather than
    /// the mean keeps far-flung outliers from dragging the start into empty space.
    /// Interiors with no spawnable object with a complete position are absent
    /// from the result.
    pub fn interior_anchors(
        conn: &rusqlite::Connection,
    ) -> anyhow::Result<Vec<(String, f64, f64, f64)>> {
        let mut stmt = conn.prepare(
            "SELECT po.cell_form_key, po.position_x, po.position_y, po.position_z
             FROM placed_objects po
             JOIN cells c ON c.form_key = po.cell_form_key
             WHERE c.is_interior = 1
               AND po.initially_hidden = 0
               AND po.position_x IS NOT NULL
               AND po.position_y IS NOT NULL
               AND po.position_z IS NOT NULL",
        )?;

        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                [
                    row.get::<_, f64>(1)?,
                    row.get::<_, f64>(2)?,
                    row.get::<_, f64>(3)?,
                ],
            ))
        })?;

        let mut axes_by_cell: std::collections::HashMap<String, [Vec<f64>; 3]> =
            std::collections::HashMap::new();
        for row in rows {
            let (cell_form_key, position) = row?;
            let axes = axes_by_cell.entry(cell_form_key).or_default();
            for (axis, value) in axes.iter_mut().zip(position) {
                axis.push(value);
            }
        }

        Ok(axes_by_cell
            .into_iter()
            .map(|(cell_form_key, mut axes)| {
                let [x, y, z] = axes.each_mut().map(|values| median(values));
                (cell_form_key, x, y, z)
            })
            .collect())
    }

    /// The Z rotation, in radians, of the `NorthMarker` placed in each interior cell that has
    /// one, by cell form key. The marker has no model, so nothing else reads it. Cells without
    /// one are absent. A cell with several takes the one whose reference form key sorts first
    /// (text order), so the result does not depend on the order the rows were inserted in.
    pub fn interior_north_rotations(
        conn: &rusqlite::Connection,
    ) -> anyhow::Result<std::collections::HashMap<String, f64>> {
        let mut stmt = conn.prepare(
            "SELECT po.cell_form_key, po.rotation_z
             FROM placed_objects po
             JOIN cells c ON c.form_key = po.cell_form_key
             WHERE po.base_object = ?
               AND c.is_interior = 1
               AND po.rotation_z IS NOT NULL
             ORDER BY po.form_key ASC",
        )?;
        let rows = stmt.query_map([NORTH_MARKER_BASE_OBJECT], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?))
        })?;
        let mut rotations = std::collections::HashMap::new();
        for row in rows {
            let (cell_form_key, rotation_z) = row?;
            rotations.entry(cell_form_key).or_insert(rotation_z);
        }
        Ok(rotations)
    }

    /// Worldspace-wide persistent REFRs. These live in WRLD.TopCell (flagged
    /// `is_worldspace_persistent_cell` by the installer), which the grid queries
    /// deliberately exclude — its grid coords collide with the real (0,0) cell.
    pub fn get_worldspace_persistent(
        worldspace: &str,
        conn: &rusqlite::Connection,
        schema: DbSchema,
    ) -> anyhow::Result<Vec<Self>> {
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {}
             FROM placed_objects po
             JOIN cells c ON c.form_key = po.cell_form_key
             WHERE c.worldspace = ?
               AND COALESCE(c.is_worldspace_persistent_cell, 0) = 1
               AND po.is_persistent = 1",
            select_columns(schema, "po.")
        ))?;

        Ok(stmt
            .query_map(rusqlite::params![worldspace], |row| {
                row_to_placed_object(row)
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    /// Every persistent placed reference, in any cell of any worldspace or interior, that owns a
    /// `ref` script attachment row or whose base form owns a `base` one, in database order. A
    /// reference whose rows all take scripts away is among them; the merge of its rows drops it.
    pub fn get_scripted_persistent(
        conn: &rusqlite::Connection,
        schema: DbSchema,
    ) -> anyhow::Result<Vec<Self>> {
        let mut stmt = conn.prepare(&format!(
            "SELECT {}
             FROM placed_objects po
             WHERE po.is_persistent = 1
               AND (po.form_key IN (SELECT owner_form_key FROM script_attachments
                                    WHERE owner_kind = 'ref')
                    OR po.base_object IN (SELECT owner_form_key FROM script_attachments
                                          WHERE owner_kind = 'base'))
             ORDER BY po.rowid",
            select_columns(schema, "po.")
        ))?;

        Ok(stmt
            .query_map([], row_to_placed_object)?
            .collect::<Result<Vec<_>, _>>()?)
    }
}

/// A placed actor (ACHR): `placed_objects` rows whose `object_type` is a placed NPC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedActor {
    pub form_key: String,
    /// The NPC_ record the actor places.
    pub base: String,
}

impl PlacedActor {
    pub fn get_all(conn: &rusqlite::Connection) -> anyhow::Result<Vec<Self>> {
        let mut stmt = conn.prepare(
            "SELECT form_key, base_object FROM placed_objects \
             WHERE object_type LIKE 'PlacedNpc%' ORDER BY form_key",
        )?;
        Ok(stmt
            .query_map([], |row| {
                Ok(Self {
                    form_key: row.get(0)?,
                    base: row.get(1)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }
}

/// The static `NorthMarker` (Fallout4.esm 0x000003), whose placement in an interior cell turns
/// that cell's north. The installer writes a reference's base object as the Mutagen form key of
/// the base record (`PlacedObject.Base.FormKey.ToString()`, `esm_placed_references.cs`), which
/// names the plugin that owns the record, not the plugin that holds the reference: a cell of a
/// DLC that places this marker carries the same string, so the match does not depend on the
/// cell's plugin.
const NORTH_MARKER_BASE_OBJECT: &str = "000003:Fallout4.esm";

/// Base objects of the refs spawn locations name: the map marker (STAT `MapMarker`) and the
/// heading marker (STAT `XMarkerHeading`). Filtering on them lets the lookup use `idx_placed_base`.
const SPAWN_MARKER_BASE_OBJECTS: [&str; 2] = ["000010:Fallout4.esm", "000034:Fallout4.esm"];

/// A marker ref found by its editor id, with the placement of the cell it sits in.
#[derive(Debug, Clone, PartialEq)]
pub struct MarkerRef {
    pub editor_id: String,
    pub form_key: String,
    /// `None` when the ref sits in no known cell or in a cell of no worldspace.
    pub worldspace: Option<String>,
    /// `None` when the ref sits in no known cell.
    pub cell_is_interior: Option<bool>,
    pub position: Option<[f64; 3]>,
    pub rotation_z: Option<f64>,
}

impl MarkerRef {
    /// The map and heading marker refs among `editor_ids`, in one query. Ids that match no such
    /// ref are absent from the result.
    pub fn get_by_editor_ids(
        editor_ids: &[&str],
        conn: &rusqlite::Connection,
    ) -> anyhow::Result<Vec<Self>> {
        if editor_ids.is_empty() {
            return Ok(Vec::new());
        }
        let base_placeholders = vec!["?"; SPAWN_MARKER_BASE_OBJECTS.len()].join(",");
        let id_placeholders = vec!["?"; editor_ids.len()].join(",");
        let mut stmt = conn.prepare(&format!(
            "SELECT r.editor_id, po.form_key, c.worldspace, c.is_interior,
                    po.position_x, po.position_y, po.position_z, po.rotation_z
             FROM placed_objects po
             JOIN records r ON r.form_key = po.form_key
             LEFT JOIN cells c ON c.form_key = po.cell_form_key
             WHERE po.base_object IN ({base_placeholders})
               AND r.editor_id IN ({id_placeholders})"
        ))?;
        let params = SPAWN_MARKER_BASE_OBJECTS.iter().chain(editor_ids);
        let rows = stmt.query_map(rusqlite::params_from_iter(params), |row| {
            let coordinates: [Option<f64>; 3] = [row.get(4)?, row.get(5)?, row.get(6)?];
            Ok(Self {
                editor_id: row.get(0)?,
                form_key: row.get(1)?,
                worldspace: row.get(2)?,
                cell_is_interior: row.get(3)?,
                position: match coordinates {
                    [Some(x), Some(y), Some(z)] => Some([x, y, z]),
                    _ => None,
                },
                rotation_z: row.get(7)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
}

/// Median of a non-empty slice; the mean of the two middle values for an even count.
fn median(values: &mut [f64]) -> f64 {
    values.sort_unstable_by(f64::total_cmp);
    let middle = values.len() / 2;
    if values.len() % 2 == 1 {
        values[middle]
    } else {
        f64::midpoint(values[middle - 1], values[middle])
    }
}

/// Where the placed reference `form_key` stands in Bethesda space, from its row; none for a
/// reference without a row or without a position.
pub fn position_of(conn: &Connection, form_key: &str) -> anyhow::Result<Option<[f64; 3]>> {
    let row = conn
        .query_row(
            "SELECT position_x, position_y, position_z FROM placed_objects WHERE form_key = ?1",
            [form_key],
            |row| {
                Ok((
                    row.get::<_, Option<f64>>(0)?,
                    row.get::<_, Option<f64>>(1)?,
                    row.get::<_, Option<f64>>(2)?,
                ))
            },
        )
        .optional()?;
    Ok(row.and_then(|(x, y, z)| Some([x?, y?, z?])))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::test_support::{database_with, installed_database};

    #[test]
    fn a_placed_reference_has_the_position_of_its_row_and_an_unknown_one_has_none() {
        let db = database_with(
            "INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type,
                 position_x, position_y, position_z)
             VALUES ('0A:T.esm', 'C1:T.esm', '0B:T.esm', 'PlacedObject', 1, -2.5, 3),
                    ('0C:T.esm', 'C1:T.esm', '0B:T.esm', 'PlacedObject', 1, NULL, 3);",
        );

        assert_eq!(
            db.get_placed_position("0A:T.esm").unwrap(),
            Some([1.0, -2.5, 3.0])
        );
        assert_eq!(db.get_placed_position("0C:T.esm").unwrap(), None);
        assert_eq!(db.get_placed_position("0D:T.esm").unwrap(), None);
    }

    const INSERT_REFS: &str = "INSERT INTO placed_objects
            (form_key, cell_form_key, base_object, object_type, position_x, position_y, position_z,
             rotation_x, rotation_y, rotation_z, item_count, owner, leveled_item)
        VALUES
            ('0A:T.esm', 'C1:T.esm', '0B:T.esm', 'PlacedObject', 1, 2, 3, 0, 0, 0, 12, '0D:T.esm', '0E:T.esm'),
            ('0F:T.esm', 'C1:T.esm', '0B:T.esm', 'PlacedObject', 1, 2, 3, 0, 0, 0, NULL, NULL, NULL);";

    fn placed<'a>(refs: &'a [PlacedObject], form_key: &str) -> &'a PlacedObject {
        refs.iter()
            .find(|r| r.form_key.as_deref() == Some(form_key))
            .unwrap()
    }

    #[test]
    fn the_interior_cells_placing_a_base_are_the_visible_interiors_in_order_without_repeats() {
        let db = database_with(
            "INSERT INTO cells (form_key, is_interior) VALUES ('C2:T.esm', 1), ('C1:T.esm', 1), ('EXT:T.esm', 0);
             INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type, initially_hidden) VALUES
                 ('01:T.esm', 'C2:T.esm', 'B1:T.esm', 'PlacedObject', 0),
                 ('02:T.esm', 'C2:T.esm', 'B1:T.esm', 'PlacedObject', 0),
                 ('03:T.esm', 'C1:T.esm', 'B2:T.esm', 'PlacedObject', 0),
                 ('04:T.esm', 'EXT:T.esm', 'B1:T.esm', 'PlacedObject', 0),
                 ('05:T.esm', 'C1:T.esm', 'B1:T.esm', 'PlacedObject', 1),
                 ('06:T.esm', 'C1:T.esm', 'B3:T.esm', 'PlacedObject', 0);",
        );

        let cells = db
            .get_interior_cells_placing(&["B1:T.esm", "B2:T.esm"])
            .unwrap();

        assert_eq!(cells, ["C1:T.esm", "C2:T.esm"]);
        assert_eq!(
            db.get_interior_cells_placing(&[]).unwrap(),
            Vec::<String>::new()
        );
    }

    #[test]
    fn placed_actors_are_the_placed_npc_rows_with_their_base() {
        let db = database_with(
            "INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type) VALUES
                 ('0A:T.esm', 'C1:T.esm', '0B:T.esm', 'PlacedObject'),
                 ('0C:T.esm', 'C1:T.esm', '0D:T.esm', 'PlacedNpcBinaryOverlay'),
                 ('0E:T.esm', 'C1:T.esm', '0F:T.esm', 'PlacedNpc');",
        );

        let actors = db.get_placed_actors().unwrap();

        assert_eq!(
            actors,
            [
                PlacedActor {
                    form_key: "0C:T.esm".into(),
                    base: "0D:T.esm".into()
                },
                PlacedActor {
                    form_key: "0E:T.esm".into(),
                    base: "0F:T.esm".into()
                },
            ]
        );
    }

    #[test]
    fn item_count_owner_and_leveled_item_are_read() {
        let db = database_with(INSERT_REFS);

        let refs = db.get_placed_objects("C1:T.esm").unwrap();

        let stocked = placed(&refs, "0A:T.esm");
        assert_eq!(stocked.item_count, Some(12));
        assert_eq!(stocked.owner.as_deref(), Some("0D:T.esm"));
        assert_eq!(stocked.leveled_item.as_deref(), Some("0E:T.esm"));
        let plain = placed(&refs, "0F:T.esm");
        assert_eq!(plain.item_count, None);
        assert_eq!(plain.owner, None);
        assert_eq!(plain.leveled_item, None);
    }

    #[test]
    fn a_database_without_the_item_columns_still_loads_with_nothing_known() {
        let db = database_with(
            "ALTER TABLE placed_objects DROP COLUMN item_count;
             ALTER TABLE placed_objects DROP COLUMN owner;
             ALTER TABLE placed_objects DROP COLUMN leveled_item;
             INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type,
                 position_x, position_y, position_z, rotation_x, rotation_y, rotation_z)
             VALUES ('0A:T.esm', 'C1:T.esm', '0B:T.esm', 'PlacedObject', 1, 2, 3, 0, 0, 0);",
        );

        let refs = db.get_placed_objects("C1:T.esm").unwrap();

        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].item_count, None);
        assert_eq!(refs[0].owner, None);
        assert_eq!(refs[0].leveled_item, None);
    }

    #[test]
    fn only_a_north_marker_in_an_interior_cell_gives_the_cell_a_north_rotation() {
        let db = database_with(
            "INSERT INTO cells (form_key, is_interior) VALUES
                 ('C1:T.esm', 1), ('C2:T.esm', 1), ('C3:T.esm', 0);
             INSERT INTO placed_objects
                 (form_key, cell_form_key, base_object, object_type, position_x, position_y,
                  position_z, rotation_x, rotation_y, rotation_z)
             VALUES
                 ('0A:T.esm', 'C1:T.esm', '000003:Fallout4.esm', 'PlacedObject', 0, 0, 0, 0, 0, 5.25),
                 ('0B:T.esm', 'C2:T.esm', '0C:T.esm', 'PlacedObject', 0, 0, 0, 0, 0, 1.0),
                 ('0D:T.esm', 'C3:T.esm', '000003:Fallout4.esm', 'PlacedObject', 0, 0, 0, 0, 0, 2.0);",
        );

        let rotations = db.get_interior_north_rotations().unwrap();

        assert_eq!(rotations, [("C1:T.esm".to_owned(), 5.25)].into());
    }

    #[test]
    fn a_cell_with_two_north_markers_takes_the_one_with_the_first_form_key_whatever_the_insert_order()
     {
        let db = database_with(
            "INSERT INTO cells (form_key, is_interior) VALUES ('C1:T.esm', 1);
             INSERT INTO placed_objects
                 (form_key, cell_form_key, base_object, object_type, position_x, position_y,
                  position_z, rotation_x, rotation_y, rotation_z)
             VALUES
                 ('0B:T.esm', 'C1:T.esm', '000003:Fallout4.esm', 'PlacedObject', 0, 0, 0, 0, 0, 2.0),
                 ('0A:T.esm', 'C1:T.esm', '000003:Fallout4.esm', 'PlacedObject', 0, 0, 0, 0, 0, 1.0),
                 ('0C:T.esm', 'C1:T.esm', '000003:Fallout4.esm', 'PlacedObject', 0, 0, 0, 0, 0, 3.0);",
        );

        let rotations = db.get_interior_north_rotations().unwrap();

        assert_eq!(rotations, [("C1:T.esm".to_owned(), 1.0)].into());
    }

    /// Measured in the original: `CambridgePD01` reads 300 degrees and `ConcordMuseum01` is
    /// predicted at 137.29, both from the cell's `NorthMarker`.
    #[test]
    #[ignore = "needs an installation converted with the placed objects (OPENFO4_INSTALL_DIR or OPENFO4_DB)"]
    fn the_installed_north_markers_of_two_interiors_have_the_measured_rotations() {
        let db = installed_database();
        let rotations = db.get_interior_north_rotations().unwrap();
        let degrees_of = |editor_id: &str| {
            let cell = db
                .get_interior_cells()
                .unwrap()
                .into_iter()
                .find(|cell| cell.editor_id.as_deref() == Some(editor_id))
                .unwrap();
            rotations[cell.form_key.as_deref().unwrap()].to_degrees()
        };

        assert!((degrees_of("CambridgePD01") - 300.0).abs() < 0.01);
        assert!((degrees_of("ConcordMuseum01") - 137.29).abs() < 0.01);
    }

    #[test]
    fn scripted_persistent_references_are_read_from_every_cell_by_own_or_base_scripts() {
        let db = database_with(
            "INSERT INTO cells (form_key, is_interior) VALUES ('INTERIOR', 1), ('EXTERIOR', 0);
             INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type,
                 is_persistent, position_x, position_y, position_z, rotation_x, rotation_y, rotation_z)
             VALUES ('OWN', 'INTERIOR', 'PLAIN', 'PlacedObject', 1, 0, 0, 0, 0, 0, 0),
                    ('BASED', 'EXTERIOR', 'SCRIPTED', 'PlacedObject', 1, 0, 0, 0, 0, 0, 0),
                    ('TEMPORARY', 'INTERIOR', 'SCRIPTED', 'PlacedObject', 0, 0, 0, 0, 0, 0, 0),
                    ('UNSCRIPTED', 'EXTERIOR', 'PLAIN', 'PlacedObject', 1, 0, 0, 0, 0, 0, 0),
                    ('QUESTLIKE', 'EXTERIOR', 'QUEST', 'PlacedObject', 1, 0, 0, 0, 0, 0, 0);
             INSERT INTO script_attachments VALUES
               ('OWN', 'ref', NULL, 0, 'S', 0, '[]'),
               ('SCRIPTED', 'base', NULL, 0, 'S', 0, '[]'),
               ('QUEST', 'quest', NULL, 0, 'S', 0, '[]');",
        );

        let refs = db.get_scripted_persistent_objects().unwrap();

        let keys: Vec<&str> = refs.iter().filter_map(|r| r.form_key.as_deref()).collect();
        assert_eq!(keys, ["OWN", "BASED"]);
    }

    #[test]
    fn the_lock_level_key_and_flags_are_read_and_a_ref_without_a_lock_reads_none() {
        let db = database_with(
            "INSERT INTO placed_objects
                (form_key, cell_form_key, base_object, object_type, position_x, position_y, position_z,
                 rotation_x, rotation_y, rotation_z, lock_level, lock_key, lock_flags)
             VALUES
                ('0A:T.esm', 'C1:T.esm', '0B:T.esm', 'PlacedObject', 1, 2, 3, 0, 0, 0, 50, '0K:T.esm', 1),
                ('0F:T.esm', 'C1:T.esm', '0B:T.esm', 'PlacedObject', 1, 2, 3, 0, 0, 0, NULL, NULL, NULL);",
        );

        let refs = db.get_placed_objects("C1:T.esm").unwrap();

        let locked = placed(&refs, "0A:T.esm");
        assert_eq!(locked.lock_level, Some(50));
        assert_eq!(locked.lock_key.as_deref(), Some("0K:T.esm"));
        assert_eq!(locked.lock_flags, Some(1));
        let open = placed(&refs, "0F:T.esm");
        assert_eq!(
            (open.lock_level, open.lock_key.clone(), open.lock_flags),
            (None, None, None)
        );
    }

    #[test]
    fn the_owner_rank_is_read_and_an_older_database_reads_none() {
        let with_rank = database_with(
            "INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type,
                 position_x, position_y, position_z, rotation_x, rotation_y, rotation_z, owner_rank)
             VALUES ('0A:T.esm', 'C1:T.esm', '0B:T.esm', 'PlacedObject', 1, 2, 3, 0, 0, 0, 3);",
        );
        assert_eq!(
            with_rank.get_placed_objects("C1:T.esm").unwrap()[0].owner_rank,
            Some(3)
        );

        let without = database_with(
            "ALTER TABLE placed_objects DROP COLUMN owner_rank;
             INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type,
                 position_x, position_y, position_z, rotation_x, rotation_y, rotation_z)
             VALUES ('0A:T.esm', 'C1:T.esm', '0B:T.esm', 'PlacedObject', 1, 2, 3, 0, 0, 0);",
        );
        assert!(!without.schema().placed_object_owner_rank_column_present);
        assert_eq!(
            without.get_placed_objects("C1:T.esm").unwrap()[0].owner_rank,
            None
        );
    }

    #[test]
    fn a_database_without_the_lock_columns_still_loads_with_no_lock_known() {
        let db = database_with(
            "ALTER TABLE placed_objects DROP COLUMN lock_level;
             ALTER TABLE placed_objects DROP COLUMN lock_key;
             ALTER TABLE placed_objects DROP COLUMN lock_flags;
             INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type,
                 position_x, position_y, position_z, rotation_x, rotation_y, rotation_z)
             VALUES ('0A:T.esm', 'C1:T.esm', '0B:T.esm', 'PlacedObject', 1, 2, 3, 0, 0, 0);",
        );

        let refs = db.get_placed_objects("C1:T.esm").unwrap();

        assert!(!db.schema().placed_object_lock_columns_present);
        assert_eq!(refs.len(), 1);
        assert_eq!(
            (
                refs[0].lock_level,
                refs[0].lock_key.clone(),
                refs[0].lock_flags
            ),
            (None, None, None)
        );
    }

    #[test]
    fn a_runtime_reference_is_enabled_unowned_and_carries_the_given_placement() {
        let placed = PlacedObject::runtime(
            "000001:*dropped".to_owned(),
            "0B:T.esm".to_owned(),
            [10.0, 20.0, 30.0],
            0.3,
            6,
        );

        assert_eq!(placed.form_key.as_deref(), Some("000001:*dropped"));
        assert_eq!(placed.cell_form_key, None);
        assert_eq!(placed.base_object.as_deref(), Some("0B:T.esm"));
        assert_eq!(
            [placed.position_x, placed.position_y, placed.position_z],
            [10.0, 20.0, 30.0]
        );
        assert_eq!(
            [placed.rotation_x, placed.rotation_y, placed.rotation_z],
            [0.0, 0.0, 0.3]
        );
        assert_eq!(placed.item_count, Some(6));
        assert!((placed.scale - 1.0).abs() < f64::EPSILON);
        assert!(!placed.initially_hidden && !placed.is_initially_disabled && !placed.is_persistent);
        assert_eq!(placed.owner, None);
        assert_eq!(placed.leveled_item, None);
        assert_eq!(placed.enable_parent, None);
    }

    /// The facts about the converted game data the pickup rules rest on: 97 placed refs carry an
    /// XCNT, and 5,571 item refs are owned (their own owner, else their cell's).
    #[test]
    #[ignore = "needs an installation converted with the item pickup columns (OPENFO4_INSTALL_DIR or OPENFO4_DB)"]
    fn the_installed_database_has_97_counted_and_5571_owned_placed_refs() {
        let db = installed_database();
        let mut stmt = db
            .conn
            .prepare(&format!(
                "SELECT {} FROM placed_objects",
                select_columns(db.schema(), "")
            ))
            .unwrap();
        let refs = stmt
            .query_map([], row_to_placed_object)
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();

        let item_keys: std::collections::HashSet<String> = db
            .get_items()
            .unwrap()
            .into_iter()
            .map(|item| item.form_key)
            .collect();
        let item_refs = refs.iter().filter(|r| {
            r.base_object
                .as_ref()
                .is_some_and(|base| item_keys.contains(base))
        });
        let counted = refs.iter().filter(|r| r.item_count.is_some()).count();
        let owned = item_refs.filter(|r| r.owner.is_some()).count();

        assert_eq!(counted, 97);
        assert_eq!(owned, 5571);
    }
}
