//! Builds the furniture catalog from the database's `furniture`, `form_keywords` and `keywords` tables.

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
    /// Whether the player's seating applies: `Ok` when the record carries the force keyword and
    /// has exactly one marker, else the first clause it lacks.
    pub seating: Result<(), NotBuilt>,
}

/// The editor id of the keyword that marks furniture whose first-person animation is built. INFERRED
/// as the discriminator: in the installed data the 13 records that carry it are matched by the
/// player race's dedicated furniture subgraph rows (the wake-up pod, the console, the Pip-Boy
/// pickup among them) and no ordinary seat carries it; nothing states that the game uses it so.
pub const FORCE_KEYWORD_EDITOR_ID: &str = "FurnitureForce1stPerson";

/// The clause of the seating rule a furniture record lacks.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NotBuilt {
    #[error("it does not carry the keyword {}", FORCE_KEYWORD_EDITOR_ID)]
    NoForceKeyword,
    #[error("it has {0} markers and only a single marker seats")]
    MarkerCount(usize),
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
    /// The database comes from an installer that does not write the keyword the seating rule
    /// reads; no furniture can be judged built.
    #[error(
        "the database has no keyword {}; the installer is too old",
        FORCE_KEYWORD_EDITOR_ID
    )]
    ForceKeywordMissing,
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

    /// Whether the record `form_key` is furniture the player's seating applies to.
    pub fn seats_player(&self, form_key: &str) -> bool {
        self.get(form_key)
            .is_ok_and(|definition| definition.seating.is_ok())
    }

    /// Every record, built or not, in no particular order.
    pub fn definitions(&self) -> impl Iterator<Item = &FurnitureDefinition> {
        self.by_form_key.values()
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
    let force_keyword = db
        .get_keyword_form_key(FORCE_KEYWORD_EDITOR_ID)
        .map_err(FurnitureCatalogError::ReadKeywords)?
        .ok_or(FurnitureCatalogError::ForceKeywordMissing)?;
    let catalog = build_furniture_catalog(&rows, &keywords, &force_keyword)?;
    tracing::info!("Furniture catalog: {} records", catalog.by_form_key.len());
    Ok(catalog)
}

/// The records of `rows`, each with its entry in `keywords` (a form with none has no keyword).
/// A row without a form key, a repeated form key or a malformed `markers` value is an error.
/// `force_keyword` is the form key of [`FORCE_KEYWORD_EDITOR_ID`].
fn build_furniture_catalog(
    rows: &[Furniture],
    keywords: &HashMap<String, Vec<String>>,
    force_keyword: &str,
) -> Result<FurnitureCatalog, FurnitureCatalogError> {
    let mut by_form_key = HashMap::with_capacity(rows.len());
    for row in rows {
        let definition = definition_of(row, keywords, force_keyword)?;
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
    force_keyword: &str,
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
    let keywords = keywords.get(&form_key).cloned().unwrap_or_default();
    let seating = seating_of(&keywords, markers.len(), force_keyword);
    Ok(FurnitureDefinition {
        editor_id: row.editor_id.clone(),
        keywords,
        markers,
        seating,
        form_key,
    })
}

/// The keyword is judged first, so a record lacking both clauses names the keyword.
fn seating_of(
    keywords: &[String],
    marker_count: usize,
    force_keyword: &str,
) -> Result<(), NotBuilt> {
    if !keywords.iter().any(|keyword| keyword == force_keyword) {
        return Err(NotBuilt::NoForceKeyword);
    }
    match marker_count {
        1 => Ok(()),
        count => Err(NotBuilt::MarkerCount(count)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::test_support::{
        FORCE_FIRST_PERSON_KEYWORD_KEY, WITH_FORCE_FIRST_PERSON_KEYWORD, WITHOUT_SCRIPT_TABLES,
        database_with,
    };

    const PICKUP: &str = "0A0001:Test.esm";
    const KEYWORD_A: &str = "0B0001:Test.esm";
    const KEYWORD_B: &str = "0B0002:Test.esm";
    const FORCE: &str = FORCE_FIRST_PERSON_KEYWORD_KEY;
    const ONE_MARKER: &str = r#"[{"Offset":{"X":0,"Y":0,"Z":0},"RotationZ":0}]"#;
    const TWO_MARKERS: &str = r#"[{"Offset":{"X":0,"Y":0,"Z":0},"RotationZ":0},{"Offset":{"X":0,"Y":10,"Z":0},"RotationZ":90}]"#;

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
            FORCE,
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
        let catalog = build_furniture_catalog(
            &[Furniture::for_test(Some(PICKUP), None)],
            &keywords(&[]),
            FORCE,
        )
        .unwrap();

        let furniture = catalog.get(PICKUP).unwrap();
        assert_eq!(furniture.keywords, Vec::<String>::new());
        assert_eq!(furniture.markers, []);
    }

    #[test]
    fn an_unknown_form_is_an_error() {
        let catalog = build_furniture_catalog(&[], &keywords(&[]), FORCE).unwrap();

        assert_eq!(
            catalog.get(PICKUP),
            Err(UnknownFurniture(PICKUP.to_owned()))
        );
    }

    #[test]
    fn a_row_without_a_form_key_fails_the_build() {
        let error =
            build_furniture_catalog(&[Furniture::for_test(None, None)], &keywords(&[]), FORCE)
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
            FORCE,
        )
        .unwrap_err();

        assert!(matches!(error, FurnitureCatalogError::DuplicateFormKey(key) if key == PICKUP));
    }

    #[test]
    fn malformed_markers_fail_the_build_naming_the_record() {
        let error = build_furniture_catalog(
            &[Furniture::for_test(Some(PICKUP), Some("nope"))],
            &keywords(&[]),
            FORCE,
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
             INSERT INTO form_keywords VALUES ('{PICKUP}', '{KEYWORD_B}'), ('{PICKUP}', '{KEYWORD_A}');
             {WITH_FORCE_FIRST_PERSON_KEYWORD}"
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
        let db = database_with(&format!(
            "{WITH_FORCE_FIRST_PERSON_KEYWORD} {WITHOUT_SCRIPT_TABLES}"
        ));

        let error = load_furniture_catalog(&db).unwrap_err();

        assert!(matches!(
            error,
            FurnitureCatalogError::FormKeywordsTableMissing
        ));
    }

    fn built_for_the_player(rows: &[(&str, &str, &[&str])]) -> FurnitureCatalog {
        let furniture: Vec<Furniture> = rows
            .iter()
            .map(|(form_key, markers, _)| Furniture::for_test(Some(*form_key), Some(*markers)))
            .collect();
        let held: Vec<(&str, &[&str])> = rows
            .iter()
            .map(|(form_key, _, keywords)| (*form_key, *keywords))
            .collect();
        build_furniture_catalog(&furniture, &keywords(&held), FORCE).unwrap()
    }

    #[test]
    fn a_record_with_the_force_keyword_and_one_marker_seats_the_player() {
        let catalog = built_for_the_player(&[(PICKUP, ONE_MARKER, &[KEYWORD_A, FORCE])]);

        assert!(catalog.seats_player(PICKUP));
        assert_eq!(catalog.get(PICKUP).unwrap().seating, Ok(()));
    }

    #[test]
    fn a_record_whose_only_keyword_is_the_force_keyword_seats_the_player() {
        let catalog = built_for_the_player(&[(PICKUP, ONE_MARKER, &[FORCE])]);

        assert!(catalog.seats_player(PICKUP));
        assert_eq!(catalog.get(PICKUP).unwrap().seating, Ok(()));
    }

    #[test]
    fn a_record_without_the_force_keyword_is_not_built_for_want_of_that_keyword() {
        let catalog = built_for_the_player(&[(PICKUP, ONE_MARKER, &[KEYWORD_A, KEYWORD_B])]);

        assert!(!catalog.seats_player(PICKUP));
        assert_eq!(
            catalog.get(PICKUP).unwrap().seating,
            Err(NotBuilt::NoForceKeyword)
        );
    }

    #[test]
    fn a_record_with_the_force_keyword_and_no_other_marker_count_than_one_is_not_built_with_its_count()
     {
        for (markers, count) in [("[]", 0), (TWO_MARKERS, 2)] {
            let catalog = built_for_the_player(&[(PICKUP, markers, &[FORCE])]);

            assert!(!catalog.seats_player(PICKUP), "{count} markers");
            assert_eq!(
                catalog.get(PICKUP).unwrap().seating,
                Err(NotBuilt::MarkerCount(count)),
                "{count} markers"
            );
        }
    }

    #[test]
    fn a_record_that_lacks_both_clauses_is_refused_for_the_keyword_first() {
        let catalog = built_for_the_player(&[(PICKUP, TWO_MARKERS, &[KEYWORD_A])]);

        assert_eq!(
            catalog.get(PICKUP).unwrap().seating,
            Err(NotBuilt::NoForceKeyword)
        );
    }

    #[test]
    fn a_base_the_catalog_lacks_does_not_seat_the_player() {
        let catalog = built_for_the_player(&[(PICKUP, ONE_MARKER, &[FORCE])]);

        assert!(!catalog.seats_player("0A0002:Test.esm"));
    }

    #[test]
    fn the_definitions_are_every_record_built_or_not() {
        let other = "0A0002:Test.esm";
        let catalog = built_for_the_player(&[
            (PICKUP, ONE_MARKER, &[FORCE]),
            (other, ONE_MARKER, &[KEYWORD_A]),
        ]);

        let mut seen: Vec<&str> = catalog
            .definitions()
            .map(|definition| definition.form_key.as_str())
            .collect();
        seen.sort_unstable();

        assert_eq!(seen, [PICKUP, other]);
    }

    #[test]
    fn the_force_keyword_is_found_by_its_editor_id_and_not_by_a_form_key_in_the_code() {
        let db = database_with(&format!(
            "INSERT INTO furniture (form_key, editor_id, markers) VALUES ('{PICKUP}', 'Built', '{ONE_MARKER}');
             INSERT INTO form_keywords VALUES ('{PICKUP}', '{KEYWORD_B}');
             INSERT INTO keywords (form_key, editor_id) VALUES
                 ('{KEYWORD_A}', 'SomeOtherKeyword'), ('{KEYWORD_B}', 'FurnitureForce1stPerson');"
        ));

        let catalog = load_furniture_catalog(&db).unwrap();

        assert!(catalog.seats_player(PICKUP));
    }

    #[test]
    fn a_record_holding_another_keyword_than_the_force_keyword_is_not_built() {
        let db = database_with(&format!(
            "INSERT INTO furniture (form_key, editor_id, markers) VALUES ('{PICKUP}', 'NotBuilt', '{ONE_MARKER}');
             INSERT INTO form_keywords VALUES ('{PICKUP}', '{KEYWORD_A}');
             {WITH_FORCE_FIRST_PERSON_KEYWORD}"
        ));

        let catalog = load_furniture_catalog(&db).unwrap();

        assert!(!catalog.seats_player(PICKUP));
    }

    #[test]
    fn a_failed_read_of_the_force_keyword_is_reported_as_a_keyword_read_error() {
        let db = database_with(&format!(
            "INSERT INTO furniture (form_key, editor_id, markers) VALUES ('{PICKUP}', 'Built', '{ONE_MARKER}');
             INSERT INTO form_keywords VALUES ('{PICKUP}', '{KEYWORD_A}');
             DROP TABLE keywords;"
        ));

        let error = load_furniture_catalog(&db).unwrap_err();

        assert!(
            matches!(error, FurnitureCatalogError::ReadKeywords(_)),
            "{error:?}"
        );
    }

    #[test]
    fn a_database_whose_keywords_lack_the_force_keyword_fails_the_load_with_its_own_error() {
        let db = database_with(&format!(
            "INSERT INTO furniture (form_key, editor_id, markers) VALUES ('{PICKUP}', 'Built', '{ONE_MARKER}');
             INSERT INTO keywords (form_key, editor_id) VALUES ('{KEYWORD_A}', 'SomeOtherKeyword');"
        ));

        let error = load_furniture_catalog(&db).unwrap_err();

        assert!(
            matches!(error, FurnitureCatalogError::ForceKeywordMissing),
            "{error:?}"
        );
        assert!(
            error.to_string().contains("FurnitureForce1stPerson"),
            "{error}"
        );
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
