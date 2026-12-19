//! MOVT movement types. The installer serializes the full SPED payload into
//! `movement_types.data` as JSON ({Left,Right,Forward,Back,Pitch,Roll,Yaw} ×
//! {Standing,Walk,Run,Sprint}, plus `FloatHeight` / `FlightAngleGain`). Speeds are
//! Bethesda units/s, rotation rates deg/s. Only the fields the sim consumes
//! are surfaced here; widen as needed.

/// One gait's speeds by direction of travel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DirectionalSpeeds {
    pub forward: f32,
    pub back: f32,
    pub left: f32,
    pub right: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MovementType {
    pub editor_id: String,
    /// The record's name (`MNAM`), by which behavior graphs select the type.
    pub name: String,
    pub walk: DirectionalSpeeds,
    pub run: DirectionalSpeeds,
    /// Only the forward sprint speed is set in the records.
    pub forward_sprint: f32,
}

impl MovementType {
    pub fn get(editor_id: &str, conn: &rusqlite::Connection) -> anyhow::Result<Self> {
        let (name, data): (Option<String>, String) = conn.query_row(
            "SELECT name, data FROM movement_types WHERE editor_id = ?",
            rusqlite::params![editor_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Self::parse(editor_id, name, &data)
    }

    /// Every record; a record that cannot be read is its own error and leaves the others readable.
    pub fn get_all(conn: &rusqlite::Connection) -> anyhow::Result<Vec<anyhow::Result<Self>>> {
        let mut statement =
            conn.prepare("SELECT editor_id, name, data FROM movement_types ORDER BY editor_id")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        Ok(rows
            .map(|row| {
                let (editor_id, name, data) = row?;
                let editor_id = editor_id
                    .ok_or_else(|| anyhow::anyhow!("movement_types: a record has no editor id"))?;
                Self::parse(&editor_id, name, &data)
            })
            .collect())
    }

    fn parse(editor_id: &str, name: Option<String>, data: &str) -> anyhow::Result<Self> {
        let name = name.ok_or_else(|| anyhow::anyhow!("movement_types '{editor_id}': no name"))?;
        let v: serde_json::Value = serde_json::from_str(data).map_err(|e| {
            anyhow::anyhow!("movement_types '{editor_id}': data is not valid JSON: {e}")
        })?;
        let f = |key: &str| -> anyhow::Result<f32> {
            v.get(key)
                .and_then(serde_json::Value::as_f64)
                .map(|x| x as f32)
                .ok_or_else(|| {
                    anyhow::anyhow!("movement_types '{editor_id}': data lacks field {key}")
                })
        };
        let gait = |gait: &str| -> anyhow::Result<DirectionalSpeeds> {
            Ok(DirectionalSpeeds {
                forward: f(&format!("Forward{gait}"))?,
                back: f(&format!("Back{gait}"))?,
                left: f(&format!("Left{gait}"))?,
                right: f(&format!("Right{gait}"))?,
            })
        };
        Ok(Self {
            editor_id: editor_id.to_owned(),
            name,
            walk: gait("Walk")?,
            run: gait("Run")?,
            forward_sprint: f("ForwardSprint")?,
        })
    }
}
