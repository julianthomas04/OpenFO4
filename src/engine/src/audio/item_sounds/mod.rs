//! Item pick-up and put-down sounds: the item's own sound descriptor, else the default of its record
//! type's slot, each side on its own.
//!
//! `ItemSounds` is the stateful shell around the pure `descriptor_for`: it plays the descriptors
//! through [`OneShotSounds`], which checks the converted files at startup and rehearses every
//! descriptor once, and warns once about an item the catalog does not know.

pub mod resolve;
#[cfg(test)]
mod tests;

use std::collections::{BTreeSet, HashSet};
use std::path::Path;

pub use resolve::descriptor_for;

use super::file_probe::SoundFiles;
pub use super::one_shots::OneShotSoundError as ItemSoundError;
use super::one_shots::OneShotSounds;
pub use super::sound_resolve::LayerPlay;
use super::sound_resolve::SoundError;
use crate::assets::db::item_sounds::ItemSoundCatalog;

/// The tracing target of everything the item sounds decide.
pub const LOG_TARGET: &str = "openfo4::audio::item_sounds";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemSoundKind {
    PickUp,
    PutDown,
}

/// An item is picked up or put down by the player: the sound has no direction and no distance.
pub struct ItemSounds {
    /// The entries and defaults; the descriptors moved into `sounds`.
    catalog: ItemSoundCatalog,
    sounds: OneShotSounds,
    reported: HashSet<String>,
}

impl ItemSounds {
    /// Readies every descriptor any entry or default names as a [`OneShotSounds`], so unusable
    /// data fails here and never mid-game. An absent file is logged once and skipped.
    pub fn new(
        mut catalog: ItemSoundCatalog,
        audio_dir: &Path,
        seed: u64,
    ) -> Result<Self, ItemSoundError> {
        let descriptors = std::mem::take(&mut catalog.sounds);
        let roots: Vec<&str> = Self::roots(&catalog).into_iter().collect();
        let sounds = OneShotSounds::new(descriptors, &roots, "item sound", audio_dir, seed)?;
        Ok(Self {
            catalog,
            sounds,
            reported: HashSet::new(),
        })
    }

    /// What the startup probe found for every file an item sound can reach.
    pub fn sound_files(&self) -> &SoundFiles {
        self.sounds.sound_files()
    }

    /// The sound `kind` plays for `item`: its own descriptor, else its slot's default. `None` when
    /// the item is unknown to the catalog (warned once per item) or when every file of the
    /// descriptor is absent.
    pub fn sound(
        &mut self,
        item: &str,
        kind: ItemSoundKind,
    ) -> Result<Option<LayerPlay>, ItemSoundError> {
        let Some(entry) = self.catalog.items.get(item) else {
            if self.reported.insert(item.to_string()) {
                tracing::warn!(target: LOG_TARGET, "item {item} has no item sounds");
            }
            return Ok(None);
        };
        let key =
            descriptor_for(&self.catalog, item, kind).ok_or_else(|| SoundError::UnknownRecord {
                kind: "default sound slot",
                key: match kind {
                    ItemSoundKind::PickUp => entry.slot.pickup_slot(),
                    ItemSoundKind::PutDown => entry.slot.put_down_slot(),
                }
                .to_string(),
            })?;
        Ok(self.sounds.layer(key)?)
    }

    fn roots(catalog: &ItemSoundCatalog) -> BTreeSet<&str> {
        catalog
            .items
            .values()
            .flat_map(|entry| [&entry.pickup, &entry.put_down])
            .flatten()
            .chain(catalog.defaults.values())
            .map(String::as_str)
            .collect()
    }
}
