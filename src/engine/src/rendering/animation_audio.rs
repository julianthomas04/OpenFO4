//! Loads the sounds the player's animation plays.

use std::path::Path;

use crate::assets::db::DbClient;
use crate::audio::AnimationSounds;

/// The animation sounds of the database, or none: a catalog that cannot be read turns them off for
/// the run, reported once, and the game starts without them.
pub(super) fn load_animation_sounds(
    db_path: &str,
    audio_dir: &Path,
    seed: u64,
) -> Option<AnimationSounds> {
    let loaded = DbClient::new(db_path).and_then(|db| db.get_animation_sound_catalog());
    match loaded {
        Ok(catalog) => Some(AnimationSounds::new(catalog, audio_dir.to_path_buf(), seed)),
        Err(error) => {
            tracing::error!("animation sounds are off: {error:#}");
            None
        }
    }
}
