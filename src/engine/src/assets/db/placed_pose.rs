use rusqlite::OptionalExtension;

use super::DbClient;

#[derive(Debug, Clone, Copy)]
pub(crate) struct PlacedPose {
    pub position: [f32; 3],
    pub rotation: [f32; 3],
}

impl DbClient {
    pub(crate) fn placed_pose(&self, reference: &str) -> rusqlite::Result<Option<PlacedPose>> {
        self.conn
            .query_row(
                "SELECT position_x, position_y, position_z, rotation_x, rotation_y, rotation_z
                 FROM placed_objects WHERE form_key = ?1",
                [reference],
                |row| {
                    Ok(PlacedPose {
                        position: [row.get(0)?, row.get(1)?, row.get(2)?],
                        rotation: [row.get(3)?, row.get(4)?, row.get(5)?],
                    })
                },
            )
            .optional()
    }
}
