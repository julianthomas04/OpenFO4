//! The XPRM volumes of placed references: the box or sphere a trigger, sound zone or sandbox
//! location describes, centred on its reference and turned with it.

use std::collections::HashMap;

use rusqlite::{Connection, params_from_iter};

use super::rows::{KEYS_PER_QUERY, narrow, placeholders, real32};
use super::schema::{DbSchema, placed_primitive_layer_select_list};

/// XPRM type, by the code the installer stores (`placed_primitives.type`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrimitiveShape {
    None,
    Box,
    Sphere,
    Plane,
    Line,
    Ellipsoid,
}

impl PrimitiveShape {
    fn from_code(code: i64, row: &str) -> anyhow::Result<Self> {
        Ok(match code {
            0 => Self::None,
            1 => Self::Box,
            2 => Self::Sphere,
            3 => Self::Plane,
            4 => Self::Line,
            5 => Self::Ellipsoid,
            other => anyhow::bail!("{row}: type {other} is not a primitive type"),
        })
    }
}

/// The base static of the editor's collision markers (`CollisionMarker`, STAT `000021`): it has no
/// model, so its placed references' primitives are the only geometry it has.
pub const COLLISION_MARKER_BASE: &str = "000021:Fallout4.esm";

/// What the primitive of a placed reference is to the player. One decision for every consumer, so
/// no primitive is both a collider and a trigger volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrimitiveRole {
    /// A static box the player stands on and walks into.
    Solid,
    /// A volume the player may set off: the trigger builder makes it a trigger volume only for a
    /// scripted reference whose layer the player sets off, which the shape and base do not tell.
    TriggerCandidate,
    /// No role: the primitive gives neither a collider nor a trigger volume.
    Neither,
}

impl PrimitiveRole {
    /// The role of a primitive of `shape` on a reference of base `base`. A collision marker's box
    /// is solid; its other types and every collision marker are never a trigger. Any other base's
    /// box or sphere is a trigger candidate (the boxes of model-bearing references are occlusion
    /// data next to a normal model and never solid).
    pub fn of(base: Option<&str>, shape: PrimitiveShape) -> Self {
        match (base == Some(COLLISION_MARKER_BASE), shape) {
            (true, PrimitiveShape::Box) => Self::Solid,
            (false, PrimitiveShape::Box | PrimitiveShape::Sphere) => Self::TriggerCandidate,
            _ => Self::Neither,
        }
    }
}

/// How many times the half-extent the stored bounds are. The database stores twice the raw `XPRM`
/// value on every axis (the doubling is in the plugin reader library), so the stored value is the
/// full edge length of a box and, as all three axes hold the same value, the diameter of a sphere.
/// Box: derived on room marker `19D676` (`MassStateHouse01`), checked on room markers `04B89F`,
/// `0897D2` and `0A1490`. Sphere: derived on collision marker `2487CD` (`LongneckLukowskis01`),
/// checked on the Nuka-World trigger `01043B88`.
const STORED_BOUNDS_PER_HALF_EXTENT: f32 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacedPrimitive {
    pub shape: PrimitiveShape,
    /// Half-extents along the reference's local x, y and z, in game units and before the
    /// reference's scale. A sphere's radius is the x half-extent.
    pub half_extents: [f32; 3],
    /// The collision layer of the reference's primitive (`XTRI`).
    pub collision_layer: PrimitiveLayer,
}

/// The collision layer (`collision_layers.layer_index`) a reference's primitive is on, from its
/// `XTRI`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrimitiveLayer {
    /// The reference carries none, or the database was converted before the installer stored it.
    Unset,
    On(u8),
    /// The stored index does not fit a layer index. Only what depends on the layer rejects the
    /// primitive; its shape is still read.
    Unreadable,
}

/// The primitives of `refs`, by reference key; a reference without a row carries none.
pub(super) fn of_refs(
    conn: &Connection,
    schema: DbSchema,
    refs: &[&str],
) -> anyhow::Result<HashMap<String, PlacedPrimitive>> {
    let layer = placed_primitive_layer_select_list(schema);
    let mut primitives = HashMap::new();
    for chunk in refs.chunks(KEYS_PER_QUERY) {
        let sql = format!(
            "SELECT ref, type, bounds_x, bounds_y, bounds_z, {layer} FROM placed_primitives WHERE ref IN ({})",
            placeholders(chunk.len())
        );
        let mut statement = conn.prepare(&sql)?;
        let mut rows = statement.query(params_from_iter(chunk.iter()))?;
        while let Some(row) = rows.next()? {
            let reference: String = row.get(0)?;
            let name = format!("placed primitive of {reference}");
            let bounds: [f64; 3] = [row.get(2)?, row.get(3)?, row.get(4)?];
            let collision_layer = match row
                .get::<_, Option<i64>>(5)?
                .map(|layer| narrow(layer, "collision_layer", &name))
                .transpose()
            {
                Ok(layer) => layer.map_or(PrimitiveLayer::Unset, PrimitiveLayer::On),
                Err(error) => {
                    crate::utils::warn_once(&format!("placed-primitive-layer:{reference}"), || {
                        format!(
                            "placed_primitives: {error:#}; no collision marker box is built from it"
                        )
                    });
                    PrimitiveLayer::Unreadable
                }
            };
            let primitive = PlacedPrimitive {
                shape: PrimitiveShape::from_code(row.get(1)?, &name)?,
                half_extents: bounds.map(|full| real32(full) / STORED_BOUNDS_PER_HALF_EXTENT),
                collision_layer,
            };
            primitives.insert(reference, primitive);
        }
    }
    Ok(primitives)
}

/// The model path (`.nif`, as the base record stores it) of every base form of `bases` that has
/// one, by form key.
pub(super) fn base_model_paths(
    conn: &Connection,
    bases: &[&str],
) -> anyhow::Result<HashMap<String, String>> {
    const MODEL_TABLES: [&str; 12] = [
        "activators",
        "talking_activators",
        "movable_statics",
        "statics",
        "static_collections",
        "doors",
        "containers",
        "furniture",
        "flora",
        "trees",
        "lights",
        "items",
    ];
    let mut models = HashMap::new();
    for chunk in bases.chunks(KEYS_PER_QUERY) {
        let keys = placeholders(chunk.len());
        let sql = MODEL_TABLES
            .iter()
            .map(|table| {
                format!(
                    "SELECT form_key, model_path FROM {table} WHERE model_path IS NOT NULL AND form_key IN ({keys})"
                )
            })
            .collect::<Vec<_>>()
            .join(" UNION ALL ");
        let mut statement = conn.prepare(&sql)?;
        let parameters = chunk.iter().cycle().take(chunk.len() * MODEL_TABLES.len());
        let mut rows = statement.query(params_from_iter(parameters))?;
        while let Some(row) = rows.next()? {
            models.entry(row.get(0)?).or_insert(row.get(1)?);
        }
    }
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::test_support::database_with;
    use crate::audio::test_support::SharedBuffer;

    #[test]
    fn a_box_reads_half_its_stored_size_and_a_reference_without_a_row_has_none() {
        let db = database_with(
            "INSERT INTO placed_primitives VALUES
               ('A', 1, 240.0, 161.0, 80.0, 0, 0, 0, 0.0, NULL), ('B', 2, 50.0, 50.0, 50.0, 0, 0, 0, 0.0, NULL);",
        );

        let primitives = of_refs(&db.conn, db.schema, &["A", "C"]).unwrap();

        assert_eq!(
            primitives,
            HashMap::from([(
                "A".to_owned(),
                PlacedPrimitive {
                    shape: PrimitiveShape::Box,
                    half_extents: [120.0, 80.5, 40.0],
                    collision_layer: PrimitiveLayer::Unset,
                }
            )])
        );
    }

    const LAYERED_ROWS: &str = "INSERT INTO placed_primitives VALUES
           ('CUT', 1, 2, 2, 2, 0, 0, 0, 0.0, 49), ('SOLID', 1, 2, 2, 2, 0, 0, 0, 0.0, 1), ('BARE', 1, 2, 2, 2, 0, 0, 0, 0.0, NULL);";

    #[test]
    fn a_primitive_reads_the_collision_layer_it_is_on_and_none_without_one() {
        let db = database_with(LAYERED_ROWS);

        let primitives = of_refs(&db.conn, db.schema, &["CUT", "SOLID", "BARE"]).unwrap();

        let layers = ["CUT", "SOLID", "BARE"].map(|key| primitives[key].collision_layer);
        assert_eq!(
            layers,
            [
                PrimitiveLayer::On(49),
                PrimitiveLayer::On(1),
                PrimitiveLayer::Unset
            ]
        );
    }

    #[test]
    fn a_database_converted_before_the_layer_column_reads_every_primitive_without_a_layer() {
        let db = database_with(&format!(
            "{LAYERED_ROWS} ALTER TABLE placed_primitives DROP COLUMN collision_layer;"
        ));

        let primitives = of_refs(&db.conn, db.schema, &["CUT", "SOLID"]).unwrap();

        assert_eq!(primitives.len(), 2);
        assert!(
            primitives
                .values()
                .all(|p| p.collision_layer == PrimitiveLayer::Unset)
        );
    }

    #[test]
    fn a_layer_that_does_not_fit_marks_only_its_layer_and_is_logged_once_with_reference_and_value()
    {
        let log = SharedBuffer::default();
        let _capture = log.capture("warn");
        let db = database_with(
            "INSERT INTO placed_primitives VALUES
               ('LAYER-A', 1, 2, 2, 2, 0, 0, 0, 0.0, 256), ('LAYER-B', 1, 2, 2, 2, 0, 0, 0, 0.0, 49);",
        );

        let first = of_refs(&db.conn, db.schema, &["LAYER-A", "LAYER-B"]).unwrap();
        let again = of_refs(&db.conn, db.schema, &["LAYER-A", "LAYER-B"]).unwrap();

        assert_eq!(first, again);
        assert_eq!(first["LAYER-A"].collision_layer, PrimitiveLayer::Unreadable);
        assert_eq!(first["LAYER-A"].shape, PrimitiveShape::Box);
        assert_eq!(first["LAYER-A"].half_extents, [1.0, 1.0, 1.0]);
        assert_eq!(first["LAYER-B"].collision_layer, PrimitiveLayer::On(49));
        let warnings = log.drain();
        assert_eq!(
            warnings.matches("placed primitive of LAYER-A").count(),
            1,
            "{warnings}"
        );
        assert!(warnings.contains("256"), "{warnings}");
    }
    #[test]
    fn a_collision_marker_box_is_solid_and_never_a_trigger() {
        let marker = Some(COLLISION_MARKER_BASE);

        assert_eq!(
            PrimitiveRole::of(marker, PrimitiveShape::Box),
            PrimitiveRole::Solid
        );
        for shape in [
            PrimitiveShape::Sphere,
            PrimitiveShape::Plane,
            PrimitiveShape::Line,
            PrimitiveShape::Ellipsoid,
            PrimitiveShape::None,
        ] {
            assert_eq!(
                PrimitiveRole::of(marker, shape),
                PrimitiveRole::Neither,
                "{shape:?}"
            );
        }
    }

    #[test]
    fn the_box_or_sphere_of_any_other_base_is_a_trigger_and_never_solid() {
        let model_bearing_static = Some("0A1B2C:Fallout4.esm");

        for shape in [PrimitiveShape::Box, PrimitiveShape::Sphere] {
            assert_eq!(
                PrimitiveRole::of(model_bearing_static, shape),
                PrimitiveRole::TriggerCandidate
            );
            assert_eq!(
                PrimitiveRole::of(None, shape),
                PrimitiveRole::TriggerCandidate
            );
        }
        assert_eq!(
            PrimitiveRole::of(model_bearing_static, PrimitiveShape::Plane),
            PrimitiveRole::Neither
        );
    }

    #[test]
    fn an_unknown_type_fails_the_read_naming_the_reference() {
        let db = database_with(
            "INSERT INTO placed_primitives VALUES ('A', 9, 1, 1, 1, 0, 0, 0, 0, NULL);",
        );

        let message = format!("{:#}", of_refs(&db.conn, db.schema, &["A"]).unwrap_err());

        assert!(message.contains("placed primitive of A"), "{message}");
    }

    #[test]
    fn a_database_without_the_table_is_an_error() {
        let db = database_with("DROP TABLE placed_primitives;");

        assert!(of_refs(&db.conn, db.schema, &["A"]).is_err());
    }

    #[test]
    fn base_models_come_from_every_base_table_and_a_base_without_one_is_absent() {
        let db = database_with(
            "INSERT INTO activators (form_key, model_path) VALUES ('ACTI', 'Traps\\Wire.nif');
             INSERT INTO movable_statics (form_key, model_path) VALUES ('MSTT', 'Props\\Can.nif');
             INSERT INTO activators (form_key, model_path) VALUES ('BARE', NULL);",
        );

        let models = base_model_paths(&db.conn, &["ACTI", "MSTT", "BARE", "NONE"]).unwrap();

        assert_eq!(
            models,
            HashMap::from([
                ("ACTI".to_owned(), "Traps\\Wire.nif".to_owned()),
                ("MSTT".to_owned(), "Props\\Can.nif".to_owned()),
            ])
        );
    }

    #[test]
    #[ignore = "needs an installation converted with the placed_primitives table (OPENFO4_INSTALL_DIR or OPENFO4_DB)"]
    fn the_installed_database_has_a_non_empty_placed_primitives_table() {
        let db = crate::assets::db::test_support::installed_database();

        let rows: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM placed_primitives", [], |row| {
                row.get(0)
            })
            .expect("the installed database has no placed_primitives table; run the installer's esm-only with `--tables placed_primitives`");

        assert!(
            rows > 0,
            "the installed database's placed_primitives table is empty: no trigger volume would exist"
        );
    }
}
