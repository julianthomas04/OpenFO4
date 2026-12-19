use anyhow::Context;
use serde::Deserialize;

pub struct Furniture {
    pub form_key: Option<String>,
    pub editor_id: Option<String>,
    pub name: Option<String>,
    pub model_path: Option<String>,
    pub furniture_flags: Option<String>,
    pub markers: Option<String>,
    pub is_marker: bool,
}

fn row_to_furniture(row: &rusqlite::Row) -> rusqlite::Result<Furniture> {
    Ok(Furniture {
        form_key: row.get(0)?,
        editor_id: row.get(1)?,
        name: row.get(2)?,
        model_path: row.get(3)?,
        furniture_flags: row.get(4)?,
        markers: row.get(5)?,
        is_marker: row.get(6)?,
    })
}

impl Furniture {
    pub fn get(form_key: &str, conn: &rusqlite::Connection) -> anyhow::Result<Self> {
        Ok(conn.query_row(
            "SELECT form_key, editor_id, name, model_path,
                    furniture_flags, markers, is_marker
             FROM furniture WHERE form_key = ?",
            rusqlite::params![form_key],
            row_to_furniture,
        )?)
    }

    pub fn get_all(conn: &rusqlite::Connection) -> anyhow::Result<Vec<Self>> {
        let mut stmt = conn.prepare(
            "SELECT form_key, editor_id, name, model_path,
                    furniture_flags, markers, is_marker
             FROM furniture",
        )?;

        Ok(stmt
            .query_map([], row_to_furniture)?
            .collect::<Result<Vec<_>, _>>()?)
    }
}

/// An entry marker of a furniture record as the installer's `markers` column stores it
/// (`SNAM` marker parameters): where the actor stands relative to the furniture and which way it
/// faces.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct FurnitureMarker {
    #[serde(rename = "Offset")]
    pub offset: MarkerOffset,
    /// The heading around the vertical axis, in degrees, as the record stores it.
    #[serde(rename = "RotationZ")]
    pub heading_degrees: f32,
    /// The marker's own keyword form key, when the record names one.
    #[serde(rename = "Keyword", default)]
    pub keyword: Option<String>,
}

impl FurnitureMarker {
    pub fn heading_radians(&self) -> f32 {
        self.heading_degrees.to_radians()
    }
}

/// A marker's offset from the furniture origin, in game units.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct MarkerOffset {
    #[serde(rename = "X")]
    pub x: f32,
    #[serde(rename = "Y")]
    pub y: f32,
    #[serde(rename = "Z")]
    pub z: f32,
}

impl Furniture {
    /// The entry markers of this row. A row without a `markers` value has none; a value that is
    /// not the installer's marker list is an error naming the row.
    pub fn parsed_markers(&self) -> anyhow::Result<Vec<FurnitureMarker>> {
        let Some(json) = self.markers.as_deref() else {
            return Ok(Vec::new());
        };
        serde_json::from_str(json).with_context(|| {
            format!(
                "furniture {}: markers are not a list of offsets and headings",
                self.form_key.as_deref().unwrap_or("without a form key")
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(markers: Option<&str>) -> Furniture {
        Furniture {
            form_key: Some("0A0001:Test.esm".to_owned()),
            editor_id: None,
            name: None,
            model_path: None,
            furniture_flags: None,
            markers: markers.map(str::to_owned),
            is_marker: false,
        }
    }

    #[test]
    fn a_marker_keeps_its_offset_heading_and_keyword() {
        let markers = row(Some(
            r#"[{"Offset":{"X":1,"Y":-63.132,"Z":2.5},"RotationZ":-180,"Keyword":"0B0001:Test.esm"}]"#,
        ))
        .parsed_markers()
        .unwrap();

        assert_eq!(
            markers,
            [FurnitureMarker {
                offset: MarkerOffset {
                    x: 1.0,
                    y: -63.132,
                    z: 2.5
                },
                heading_degrees: -180.0,
                keyword: Some("0B0001:Test.esm".to_owned()),
            }]
        );
        assert!((markers[0].heading_radians() + std::f32::consts::PI).abs() < 1e-6);
    }

    #[test]
    fn a_marker_without_a_keyword_names_none() {
        let markers = row(Some(r#"[{"Offset":{"X":0,"Y":0,"Z":0},"RotationZ":0}]"#))
            .parsed_markers()
            .unwrap();

        assert_eq!(markers[0].keyword, None);
    }

    #[test]
    fn a_row_without_markers_has_none() {
        assert_eq!(row(None).parsed_markers().unwrap(), []);
        assert_eq!(row(Some("[]")).parsed_markers().unwrap(), []);
    }

    #[test]
    fn a_malformed_marker_list_is_an_error_naming_the_row() {
        for json in [
            "not json",
            r#"[{"RotationZ":0}]"#,
            r#"[{"Offset":{"X":0,"Y":0},"RotationZ":0}]"#,
        ] {
            let error = row(Some(json)).parsed_markers().unwrap_err();
            assert!(format!("{error:#}").contains("0A0001:Test.esm"), "{json}");
        }
    }
}
