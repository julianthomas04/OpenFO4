use std::sync::Mutex;

use crate::assets::db::{DbClient, placed_pose::PlacedPose};

use super::{CellScripts, WorldStreamer};

#[derive(Debug, thiserror::Error)]
pub(crate) enum PlacementPoseError {
    #[error("{0} is not in a loaded cell")]
    NotLoaded(String),
    #[error("loaded reference {0} has no authored pose")]
    MissingPose(String),
    #[error("cannot read the pose of {reference}: {source}")]
    Database {
        reference: String,
        source: anyhow::Error,
    },
}

impl WorldStreamer {
    pub(crate) fn script_placement_pose(
        &self,
        reference: &str,
    ) -> Result<PlacedPose, PlacementPoseError> {
        script_pose(
            self.loaded
                .values()
                .filter_map(|cell| cell.scripts.as_deref()),
            reference,
            &self.script_pose_db,
        )
    }
}

fn script_pose<'a>(
    cells: impl IntoIterator<Item = &'a CellScripts>,
    reference: &str,
    database: &Mutex<DbClient>,
) -> Result<PlacedPose, PlacementPoseError> {
    loaded_pose(cells, reference, |key| {
        let db = database
            .lock()
            .map_err(|error| anyhow::anyhow!("script pose database lock poisoned: {error}"))?;
        Ok(db.placed_pose(key)?)
    })
}

fn loaded_pose<'a>(
    cells: impl IntoIterator<Item = &'a CellScripts>,
    reference: &str,
    lookup: impl FnOnce(&str) -> anyhow::Result<Option<PlacedPose>>,
) -> Result<PlacedPose, PlacementPoseError> {
    let placement = cells
        .into_iter()
        .flat_map(|scripts| &scripts.placements)
        .find(|placement| placement.key.eq_ignore_ascii_case(reference))
        .ok_or_else(|| PlacementPoseError::NotLoaded(reference.to_owned()))?;
    lookup(&placement.key)
        .map_err(|source| PlacementPoseError::Database {
            reference: placement.key.clone(),
            source,
        })?
        .ok_or_else(|| PlacementPoseError::MissingPose(placement.key.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::test_support::database_with;
    use crate::rendering::world_streamer::ScriptPlacement;

    #[test]
    fn loaded_reference_uses_the_retained_database() {
        let database = Mutex::new(database_with(
            "INSERT INTO placed_objects
             (form_key, base_object, object_type, position_x, position_y, position_z,
              rotation_x, rotation_y, rotation_z)
             VALUES ('marker', 'base', 'PlacedObject', 1, 2, 3, 0.1, 0.2, 0.3);",
        ));
        let cell = CellScripts {
            placements: vec![ScriptPlacement {
                key: "marker".into(),
                native_type: "ObjectReference",
                initially_enabled: true,
                activated: false,
                base: None,
            }],
            ..Default::default()
        };
        let pose = script_pose([&cell], "MARKER", &database).unwrap();
        assert_eq!(pose.position, [1.0, 2.0, 3.0]);
        assert_eq!(pose.rotation, [0.1, 0.2, 0.3]);
    }

    #[test]
    fn an_unloaded_reference_is_refused_even_when_the_database_would_find_it() {
        let result = loaded_pose([&CellScripts::default()], "not resident", |_| {
            Ok(Some(PlacedPose {
                position: [1.0, 2.0, 3.0],
                rotation: [0.0; 3],
            }))
        });
        assert!(matches!(result, Err(PlacementPoseError::NotLoaded(key)) if key == "not resident"));
    }
}
