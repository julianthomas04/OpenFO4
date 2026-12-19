//! Builds the furniture catalog from the database's `furniture` and `form_keywords` tables.

use std::collections::HashMap;

use crate::assets::db::DbClient;
use crate::assets::db::furniture::{Furniture, FurnitureMarker};

/// What a furniture base form offers the actor using it.
#[derive(Debug, Clone, PartialEq)]
pub struct FurnitureDefinition {
    pub form_key: String,
    pub editor_id: Option<String>,
    /// The record's keyword form keys; what the animation selector's `Situation::Furniture`
    /// takes. Empty for a record with no keyword rows.
    pub keywords: Vec<String>,
    pub markers: Vec<FurnitureMarker>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("no furniture record {0}")]
pub struct UnknownFurniture(pub String);

#[derive(Debug, thiserror::Error)]
pub enum FurnitureCatalogError {
    /// The database comes from an installer that does not write `form_keywords`; furniture cannot
    /// be matched to its animations.
    #[error("the database has no form_keywords table; the installer is too old")]
    FormKeywordsTableMissing,
    #[error("reading the furniture records failed: {0:#}")]
    ReadFurniture(anyhow::Error),
    #[error("reading the furniture keywords failed: {0:#}")]
    ReadKeywords(anyhow::Error),
    #[error("a furniture record has no form key")]
    MissingFormKey,
    #[error("furniture record {0} appears twice")]
    DuplicateFormKey(String),
    #[error("furniture {form_key}: markers are not a list of offsets and headings: {source}")]
    MalformedMarkers {
        form_key: String,
        source: serde_json::Error,
    },
}

#[derive(Debug)]
pub struct FurnitureCatalog {
    by_form_key: HashMap<String, FurnitureDefinition>,
}

impl FurnitureCatalog {
    pub fn get(&self, form_key: &str) -> Result<&FurnitureDefinition, UnknownFurniture> {
        self.by_form_key
            .get(form_key)
            .ok_or_else(|| UnknownFurniture(form_key.to_owned()))
    }
}

/// Reads every furniture record with its keywords.
pub fn load_furniture_catalog(db: &DbClient) -> Result<FurnitureCatalog, FurnitureCatalogError> {
    let rows = db
        .get_furniture()
        .map_err(FurnitureCatalogError::ReadFurniture)?;
    let keywords = db
        .get_furniture_keywords()
        .map_err(FurnitureCatalogError::ReadKeywords)?
        .ok_or(FurnitureCatalogError::FormKeywordsTableMissing)?;
    let catalog = build_furniture_catalog(&rows, &keywords)?;
    tracing::info!("Furniture catalog: {} records", catalog.by_form_key.len());
    Ok(catalog)
}

/// The records of `rows`, each with its entry in `keywords` (a form with none has no keyword).
/// A row without a form key, a repeated form key or a malformed `markers` value is an error.
fn build_furniture_catalog(
    rows: &[Furniture],
    keywords: &HashMap<String, Vec<String>>,
) -> Result<FurnitureCatalog, FurnitureCatalogError> {
    let mut by_form_key = HashMap::with_capacity(rows.len());
    for row in rows {
        let definition = definition_of(row, keywords)?;
        let form_key = definition.form_key.clone();
        if by_form_key.insert(form_key.clone(), definition).is_some() {
            return Err(FurnitureCatalogError::DuplicateFormKey(form_key));
        }
    }
    Ok(FurnitureCatalog { by_form_key })
}

fn definition_of(
    row: &Furniture,
    keywords: &HashMap<String, Vec<String>>,
) -> Result<FurnitureDefinition, FurnitureCatalogError> {
    let form_key = row
        .form_key
        .clone()
        .ok_or(FurnitureCatalogError::MissingFormKey)?;
    let markers =
        row.parsed_markers()
            .map_err(|source| FurnitureCatalogError::MalformedMarkers {
                form_key: form_key.clone(),
                source,
            })?;
    Ok(FurnitureDefinition {
        editor_id: row.editor_id.clone(),
        keywords: keywords.get(&form_key).cloned().unwrap_or_default(),
        markers,
        form_key,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::test_support::{WITHOUT_SCRIPT_TABLES, database_with};

    const PICKUP: &str = "0A0001:Test.esm";
    const KEYWORD_A: &str = "0B0001:Test.esm";
    const KEYWORD_B: &str = "0B0002:Test.esm";

    fn keywords(entries: &[(&str, &[&str])]) -> HashMap<String, Vec<String>> {
        entries
            .iter()
            .map(|(form, list)| {
                (
                    (*form).to_owned(),
                    list.iter().map(|key| (*key).to_owned()).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn a_record_has_its_keywords_and_markers() {
        let catalog = build_furniture_catalog(
            &[Furniture::for_test(
                Some(PICKUP),
                Some(r#"[{"Offset":{"X":0,"Y":-63.132,"Z":0},"RotationZ":-180}]"#),
            )],
            &keywords(&[(PICKUP, &[KEYWORD_A, KEYWORD_B])]),
        )
        .unwrap();

        let furniture = catalog.get(PICKUP).unwrap();
        assert_eq!(furniture.editor_id.as_deref(), Some("TestFurniture"));
        assert_eq!(furniture.keywords, [KEYWORD_A, KEYWORD_B]);
        assert_eq!(furniture.markers.len(), 1);
        assert_eq!(furniture.markers[0].offset.y, -63.132);
        assert_eq!(furniture.markers[0].heading_degrees, -180.0);
    }

    #[test]
    fn a_record_without_keywords_or_markers_has_none() {
        let catalog =
            build_furniture_catalog(&[Furniture::for_test(Some(PICKUP), None)], &keywords(&[]))
                .unwrap();

        let furniture = catalog.get(PICKUP).unwrap();
        assert_eq!(furniture.keywords, Vec::<String>::new());
        assert_eq!(furniture.markers, []);
    }

    #[test]
    fn an_unknown_form_is_an_error() {
        let catalog = build_furniture_catalog(&[], &keywords(&[])).unwrap();

        assert_eq!(
            catalog.get(PICKUP),
            Err(UnknownFurniture(PICKUP.to_owned()))
        );
    }

    #[test]
    fn a_row_without_a_form_key_fails_the_build() {
        let error = build_furniture_catalog(&[Furniture::for_test(None, None)], &keywords(&[]))
            .unwrap_err();

        assert!(matches!(error, FurnitureCatalogError::MissingFormKey));
    }

    #[test]
    fn a_repeated_form_key_fails_the_build() {
        let error = build_furniture_catalog(
            &[
                Furniture::for_test(Some(PICKUP), None),
                Furniture::for_test(Some(PICKUP), None),
            ],
            &keywords(&[]),
        )
        .unwrap_err();

        assert!(matches!(error, FurnitureCatalogError::DuplicateFormKey(key) if key == PICKUP));
    }

    #[test]
    fn malformed_markers_fail_the_build_naming_the_record() {
        let error = build_furniture_catalog(
            &[Furniture::for_test(Some(PICKUP), Some("nope"))],
            &keywords(&[]),
        )
        .unwrap_err();

        assert!(matches!(
            error,
            FurnitureCatalogError::MalformedMarkers { form_key, .. } if form_key == PICKUP
        ));
    }

    #[test]
    fn the_catalog_is_read_from_the_database() {
        let db = database_with(&format!(
            "INSERT INTO furniture (form_key, editor_id, markers) VALUES
                 ('{PICKUP}', 'TestFurniture', '[{{\"Offset\":{{\"X\":1,\"Y\":2,\"Z\":3}},\"RotationZ\":90}}]');
             INSERT INTO form_keywords VALUES ('{PICKUP}', '{KEYWORD_B}'), ('{PICKUP}', '{KEYWORD_A}');"
        ));

        let catalog = load_furniture_catalog(&db).unwrap();

        let furniture = catalog.get(PICKUP).unwrap();
        assert_eq!(furniture.keywords, [KEYWORD_A, KEYWORD_B]);
        assert_eq!(furniture.markers[0].offset.z, 3.0);
        assert_eq!(furniture.markers[0].heading_degrees, 90.0);
    }

    #[test]
    fn only_furniture_forms_have_their_keywords_read() {
        let other = "0A0002:Test.esm";
        let db = database_with(&format!(
            "INSERT INTO furniture (form_key) VALUES ('{PICKUP}');
             INSERT INTO form_keywords VALUES ('{PICKUP}', '{KEYWORD_A}'), ('{other}', '{KEYWORD_B}');"
        ));

        let read = db.get_furniture_keywords().unwrap().unwrap();

        assert_eq!(read, keywords(&[(PICKUP, &[KEYWORD_A])]));
    }

    #[test]
    fn a_database_without_form_keywords_fails_the_load() {
        let db = database_with(WITHOUT_SCRIPT_TABLES);

        let error = load_furniture_catalog(&db).unwrap_err();

        assert!(matches!(
            error,
            FurnitureCatalogError::FormKeywordsTableMissing
        ));
    }

    mod real_install {
        use super::*;
        use crate::assets::db::test_support::{installed_database, installed_database_path};
        use rusqlite::{Connection, OpenFlags};

        fn keyword_editor_ids(furniture: &FurnitureDefinition) -> Vec<String> {
            let conn = Connection::open_with_flags(
                installed_database_path(),
                OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .unwrap();
            furniture
                .keywords
                .iter()
                .map(|key| {
                    conn.query_row(
                        "SELECT editor_id FROM keywords WHERE form_key = ?",
                        [key],
                        |row| row.get(0),
                    )
                    .unwrap()
                })
                .collect()
        }

        fn assert_single_marker(furniture: &FurnitureDefinition, y: f32, heading_degrees: f32) {
            assert_eq!(furniture.markers.len(), 1);
            let marker = &furniture.markers[0];
            assert_eq!(
                (marker.offset.x, marker.offset.y, marker.offset.z),
                (0.0, y, 0.0)
            );
            assert!((marker.heading_degrees - heading_degrees).abs() < 1e-3);
            assert_eq!(marker.keyword, None);
        }

        fn assert_keywords(furniture: &FurnitureDefinition, expected: &[&str]) {
            let editor_ids = keyword_editor_ids(furniture);
            for keyword in expected {
                assert!(
                    editor_ids.iter().any(|id| id == keyword),
                    "{keyword} missing from {editor_ids:?}"
                );
            }
        }

        #[test]
        #[ignore = "reads the converted install named by OPENFO4_INSTALL_DIR"]
        fn real_install_the_player_furniture_resolves_to_its_keywords_and_markers() {
            let catalog = load_furniture_catalog(&installed_database()).unwrap();

            let pickup = catalog.get("072E01:Fallout4.esm").unwrap();
            assert_keywords(
                pickup,
                &[
                    "AnimFurnNPCPipboyGroundTake",
                    "PlayerPathToFurniture",
                    "FurnitureForce1stPerson",
                    "FurnitureCantWait",
                ],
            );
            assert_single_marker(pickup, 0.0, 0.0);

            let console = catalog.get("050377:Fallout4.esm").unwrap();
            assert_keywords(
                console,
                &[
                    "AnimFurnVaultConsoleActivate",
                    "PlayerPathToFurniture",
                    "FurnitureForce1stPerson",
                    "FurnitureClassWork",
                    "FurnitureScaleActorToOne",
                ],
            );
            assert_single_marker(console, 0.0, 0.0);

            let cryo_pod = catalog.get("02522D:Fallout4.esm").unwrap();
            assert_single_marker(cryo_pod, -63.132, -180.0);
            assert!((cryo_pod.markers[0].heading_radians() - std::f32::consts::PI).abs() < 1e-4);
        }
    }
}
