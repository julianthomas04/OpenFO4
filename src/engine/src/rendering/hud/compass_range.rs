//! The distance within which location markers show on the compass.

use anyhow::Context;

use crate::assets::db::DbClient;
use crate::rendering::walk_in::positive_distance;

const LOCATION_RANGE_SETTING: &str = "fHUDCompassLocationMaxDist";

/// The location marker range in game units. A missing, non-positive or non-finite setting is an
/// error naming it.
pub(in crate::rendering) fn load_location_range(db: &DbClient) -> anyhow::Result<f32> {
    let range = db
        .get_game_setting_number(LOCATION_RANGE_SETTING)?
        .with_context(|| {
            format!("game setting {LOCATION_RANGE_SETTING} is missing from the database")
        })?;
    positive_distance(LOCATION_RANGE_SETTING, range)
}
