//! The distances that decide how markers show on the compass: the range within which location
//! markers show at all and the distance from which their icons are dimmed.

use anyhow::Context;

use crate::assets::db::DbClient;
use crate::rendering::walk_in::positive_distance;

/// The two game settings the compass draws its markers by, in game units. Both are positive and
/// finite when read with [`load_location_range`] and [`load_icon_fade_start`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MarkerDistances {
    /// `iMapMarkerFadeStartDistance`: from here on a location icon is dimmed, and the player-set
    /// marker shrinks and loses its number.
    pub fade_start: f32,
    /// `fHUDCompassLocationMaxDist`: beyond it a location marker is not on the compass.
    pub location_range: f32,
}

const LOCATION_RANGE_SETTING: &str = "fHUDCompassLocationMaxDist";
const ICON_FADE_START_SETTING: &str = "iMapMarkerFadeStartDistance";

/// The location marker range in game units. A missing, non-positive or non-finite setting is an
/// error naming it.
pub(in crate::rendering) fn load_location_range(db: &DbClient) -> anyhow::Result<f32> {
    load_distance(db, LOCATION_RANGE_SETTING)
}

/// The distance in game units from which the compass dims a location icon
/// (`iMapMarkerFadeStartDistance`, 10000 in the original). A missing, non-positive or non-finite
/// setting is an error naming it.
pub(in crate::rendering) fn load_icon_fade_start(db: &DbClient) -> anyhow::Result<f32> {
    load_distance(db, ICON_FADE_START_SETTING)
}

fn load_distance(db: &DbClient, setting: &str) -> anyhow::Result<f32> {
    let distance = db
        .get_game_setting_number(setting)?
        .with_context(|| format!("game setting {setting} is missing from the database"))?;
    positive_distance(setting, distance)
}
