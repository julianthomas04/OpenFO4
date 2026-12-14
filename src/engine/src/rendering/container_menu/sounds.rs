//! The interface sounds the container screen's movie plays by name: on a new selection, on
//! switching to the player's or the container's pane, on cycling a filter either way and on a
//! changed quantity. The names are sound descriptor editor ids; startup finds their records.
//! Each sound, and each container sound, is found and readied on its own: one that cannot be
//! used is reported and stays silent, the others play.

use std::collections::BTreeSet;
use std::path::Path;

use crate::assets::db::DbClient;
use crate::assets::db::sound_catalog::SoundCatalog;
use crate::audio::{LabelledRoot, OneShotSounds};
use crate::ui_layout::{LiteralKey, UiLayout, UiLayoutError, key_check_fields};

/// The label the screen's absent sound files are logged with.
const MENU_LABEL: &str = "menu sound";
/// The label the containers' absent sound files are logged with.
const CONTAINER_LABEL: &str = "container sound";
/// How many sounds `changeItemFilter` names: one for each direction.
const FILTER_SOUND_COUNT: usize = 2;

pub struct SoundKeys {
    focus: LiteralKey,
    to_player: LiteralKey,
    to_container: LiteralKey,
    filter: LiteralKey,
    quantity: LiteralKey,
}

key_check_fields!(SoundKeys {
    focus,
    to_player,
    to_container,
    filter,
    quantity
});

impl SoundKeys {
    pub const fn of(movie: &'static str) -> Self {
        Self {
            focus: LiteralKey::texts(
                movie,
                "ContainerMenu.UpdateItemDisplay#BGSCodeObj.PlaySound(0)",
                1,
            ),
            to_player: LiteralKey::texts(
                movie,
                "ContainerMenu.SwitchToPlayerList#BGSCodeObj.PlaySound(0)",
                1,
            ),
            to_container: LiteralKey::texts(
                movie,
                "ContainerMenu.SwitchToContainerList#BGSCodeObj.PlaySound(0)",
                1,
            ),
            filter: LiteralKey::texts(
                movie,
                "ContainerMenu.changeItemFilter#BGSCodeObj.PlaySound(0)",
                FILTER_SOUND_COUNT,
            ),
            quantity: LiteralKey::texts(
                movie,
                "ContainerMenu.onQuantityModified#BGSCodeObj.PlaySound(0)",
                1,
            ),
        }
    }

    /// The sounds' editor ids. Assumption, unmeasured, pending vanilla capture: of the two sounds
    /// `changeItemFilter` names, the first plays for the next filter and the second for the
    /// previous one, the order the movie's own switch to the right and left pane sounds take.
    pub fn resolve(&self, layout: &UiLayout) -> Result<ScreenSounds<String>, UiLayoutError> {
        Ok(ScreenSounds {
            focus: layout.lit_string(&self.focus, 0)?,
            to_player: layout.lit_string(&self.to_player, 0)?,
            to_container: layout.lit_string(&self.to_container, 0)?,
            next_filter: layout.lit_string(&self.filter, 0)?,
            previous_filter: layout.lit_string(&self.filter, 1)?,
            quantity: layout.lit_string(&self.quantity, 0)?,
        })
    }
}

/// The screen's interface sounds: editor ids as the movie names them (`ScreenSounds<String>`),
/// or the descriptors' form keys once found, each `None` when it was not
/// (`ScreenSounds<Option<String>>`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScreenSounds<T> {
    /// A new stack is selected.
    pub focus: T,
    /// The focus moved to the player's pane.
    pub to_player: T,
    /// The focus moved to the container's pane.
    pub to_container: T,
    /// The focused pane cycled to its next or previous filter.
    pub next_filter: T,
    pub previous_filter: T,
    /// The quantity menu's count changed.
    pub quantity: T,
}

/// The sounds by their records.
pub type SoundRecords = ScreenSounds<Option<String>>;

impl<T> ScreenSounds<T> {
    fn map<U>(&self, mut each: impl FnMut(&T) -> U) -> ScreenSounds<U> {
        ScreenSounds {
            focus: each(&self.focus),
            to_player: each(&self.to_player),
            to_container: each(&self.to_container),
            next_filter: each(&self.next_filter),
            previous_filter: each(&self.previous_filter),
            quantity: each(&self.quantity),
        }
    }

    fn all(&self) -> [&T; 6] {
        [
            &self.focus,
            &self.to_player,
            &self.to_container,
            &self.next_filter,
            &self.previous_filter,
            &self.quantity,
        ]
    }
}

impl ScreenSounds<String> {
    /// The same sounds by their descriptors' form keys; an editor id the database lacks, or that
    /// cannot be looked up, is reported and leaves that sound out.
    pub fn find_records(&self, db: &DbClient) -> SoundRecords {
        self.map(|editor_id| match db.get_sound_descriptor_key(editor_id) {
            Ok(Some(key)) => Some(key),
            Ok(None) => {
                tracing::warn!("{MENU_LABEL} {editor_id}: no sound descriptor has this editor id");
                None
            }
            Err(error) => {
                tracing::warn!("{MENU_LABEL} {editor_id} cannot be looked up: {error:#}");
                None
            }
        })
    }
}

impl SoundRecords {
    fn keys(&self) -> impl Iterator<Item = &str> {
        self.all().into_iter().flatten().map(String::as_str)
    }
}

/// The catalog of `roots`; when the records of all of them together cannot be read, each root's
/// are read on their own and a root that fails is reported and left out.
fn catalog_of(db: &DbClient, roots: &[LabelledRoot<'_>]) -> SoundCatalog {
    let keys = || roots.iter().map(|root| root.root.to_owned());
    match db.get_sound_catalog(keys()) {
        Ok(catalog) => catalog,
        Err(together) => {
            tracing::warn!("the screen and container sounds are read one by one: {together:#}");
            let mut catalog = SoundCatalog::default();
            for LabelledRoot { root, label } in roots {
                match db.get_sound_catalog([(*root).to_owned()]) {
                    Ok(one) => {
                        catalog.descriptors.extend(one.descriptors);
                        catalog.output_models.extend(one.output_models);
                        catalog.categories.extend(one.categories);
                    }
                    Err(error) => {
                        tracing::warn!("{label} {root} is left out and silent: {error:#}");
                    }
                }
            }
            catalog
        }
    }
}

/// The screen's sounds by their records, with every sound record the screen and the containers'
/// `container_sounds` play readied to play once, each on its own (see [`OneShotSounds::each`]).
/// `None` only when the database cannot be opened or the audio folder is missing, which is
/// reported, and the game runs without these sounds.
pub fn load_screen_sounds<'a>(
    db_path: &str,
    sounds: &ScreenSounds<String>,
    container_sounds: impl IntoIterator<Item = &'a str>,
    audio_dir: &Path,
    seed: u64,
) -> Option<(SoundRecords, OneShotSounds)> {
    let loaded = DbClient::new(db_path).and_then(|db| {
        let records = sounds.find_records(&db);
        let menu_roots: BTreeSet<&str> = records.keys().collect();
        let container_roots: BTreeSet<&str> = container_sounds
            .into_iter()
            .filter(|root| !menu_roots.contains(root))
            .collect();
        let roots: Vec<LabelledRoot<'_>> = menu_roots
            .iter()
            .map(|root| LabelledRoot {
                root,
                label: MENU_LABEL,
            })
            .chain(container_roots.iter().map(|root| LabelledRoot {
                root,
                label: CONTAINER_LABEL,
            }))
            .collect();
        let catalog = catalog_of(&db, &roots);
        let one_shots = OneShotSounds::each(catalog, &roots, audio_dir, seed)?;
        Ok((records, one_shots))
    });
    match loaded {
        Ok(loaded) => Some(loaded),
        Err(error) => {
            tracing::error!("container screen and container sounds are off: {error:#}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::test_support::database_with;

    fn named() -> ScreenSounds<String> {
        ScreenSounds {
            focus: "TestFocus".to_owned(),
            to_player: "TestLeft".to_owned(),
            to_container: "TestRight".to_owned(),
            next_filter: "TestRight".to_owned(),
            previous_filter: "TestLeft".to_owned(),
            quantity: "TestCount".to_owned(),
        }
    }

    const DESCRIPTORS: &str = "INSERT INTO sound_descriptors (form_key, editor_id) VALUES
        ('0F0001:Test.esm', 'TestFocus'),
        ('0F0002:Test.esm', 'TestLeft'),
        ('0F0003:Test.esm', 'TestRight'),
        ('0F0004:Test.esm', 'TestCount');";

    #[test]
    fn the_named_sounds_are_found_by_their_editor_ids() {
        let db = database_with(DESCRIPTORS);

        assert_eq!(
            named().find_records(&db),
            ScreenSounds {
                focus: Some("0F0001:Test.esm".to_owned()),
                to_player: Some("0F0002:Test.esm".to_owned()),
                to_container: Some("0F0003:Test.esm".to_owned()),
                next_filter: Some("0F0003:Test.esm".to_owned()),
                previous_filter: Some("0F0002:Test.esm".to_owned()),
                quantity: Some("0F0004:Test.esm".to_owned()),
            }
        );
    }

    #[test]
    fn a_sound_the_database_lacks_is_left_out_and_the_others_are_found() {
        let db = database_with(
            "INSERT INTO sound_descriptors (form_key, editor_id) VALUES ('0F0001:Test.esm', 'TestFocus');",
        );

        let records = named().find_records(&db);

        assert_eq!(records.focus.as_deref(), Some("0F0001:Test.esm"));
        assert_eq!(records.to_player, None);
        assert_eq!(records.quantity, None);
    }
}
