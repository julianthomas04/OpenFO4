//! The interface sounds the container screen's movie plays by name: on a new selection, and on
//! switching to the player's or the container's pane. The names are sound descriptor editor ids;
//! startup finds their records.

use std::collections::BTreeSet;
use std::path::Path;

use crate::assets::db::DbClient;
use crate::audio::OneShotSounds;
use crate::ui_layout::{LiteralKey, UiLayout, UiLayoutError, key_check_fields};

pub struct SoundKeys {
    focus: LiteralKey,
    to_player: LiteralKey,
    to_container: LiteralKey,
}

key_check_fields!(SoundKeys {
    focus,
    to_player,
    to_container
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
        }
    }

    /// The sounds' editor ids.
    pub fn resolve(&self, layout: &UiLayout) -> Result<ScreenSounds, UiLayoutError> {
        Ok(ScreenSounds {
            focus: layout.lit_string(&self.focus, 0)?,
            to_player: layout.lit_string(&self.to_player, 0)?,
            to_container: layout.lit_string(&self.to_container, 0)?,
        })
    }
}

/// The screen's interface sounds: editor ids as the movie names them, or the descriptors'
/// form keys once [`ScreenSounds::find_records`] found them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenSounds {
    /// A new stack is selected.
    pub focus: String,
    /// The focus moved to the player's pane.
    pub to_player: String,
    /// The focus moved to the container's pane.
    pub to_container: String,
}

impl ScreenSounds {
    /// The same sounds by their descriptors' form keys; an editor id the database lacks is an
    /// error.
    pub fn find_records(&self, db: &DbClient) -> anyhow::Result<Self> {
        let find = |editor_id: &str| {
            db.get_sound_descriptor_key(editor_id)?
                .ok_or_else(|| anyhow::anyhow!("no sound descriptor has the editor id {editor_id}"))
        };
        Ok(Self {
            focus: find(&self.focus)?,
            to_player: find(&self.to_player)?,
            to_container: find(&self.to_container)?,
        })
    }

    pub fn all(&self) -> [&str; 3] {
        [&self.focus, &self.to_player, &self.to_container]
    }
}

/// The screen's sounds by their records, with every sound record the screen and the containers'
/// `container_sounds` play readied to play once; none when a record cannot be found or used,
/// which is reported, and the game runs without these sounds.
pub fn load_screen_sounds<'a>(
    db_path: &str,
    sounds: &ScreenSounds,
    container_sounds: impl IntoIterator<Item = &'a str>,
    audio_dir: &Path,
    seed: u64,
) -> Option<(ScreenSounds, OneShotSounds)> {
    let loaded = DbClient::new(db_path).and_then(|db| {
        let records = sounds.find_records(&db)?;
        let roots: BTreeSet<String> = records
            .all()
            .into_iter()
            .map(str::to_owned)
            .chain(container_sounds.into_iter().map(str::to_owned))
            .collect();
        let catalog = db.get_sound_catalog(roots.iter().cloned())?;
        let roots: Vec<&str> = roots.iter().map(String::as_str).collect();
        let one_shots = OneShotSounds::new(catalog, &roots, "menu sound", audio_dir, seed)?;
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

    fn named() -> ScreenSounds {
        ScreenSounds {
            focus: "TestFocus".to_owned(),
            to_player: "TestLeft".to_owned(),
            to_container: "TestRight".to_owned(),
        }
    }

    const DESCRIPTORS: &str = "INSERT INTO sound_descriptors (form_key, editor_id) VALUES
        ('0F0001:Test.esm', 'TestFocus'),
        ('0F0002:Test.esm', 'TestLeft'),
        ('0F0003:Test.esm', 'TestRight');";

    #[test]
    fn the_named_sounds_are_found_by_their_editor_ids() {
        let db = database_with(DESCRIPTORS);

        assert_eq!(
            named().find_records(&db).unwrap(),
            ScreenSounds {
                focus: "0F0001:Test.esm".to_owned(),
                to_player: "0F0002:Test.esm".to_owned(),
                to_container: "0F0003:Test.esm".to_owned(),
            }
        );
    }

    #[test]
    fn a_sound_the_database_lacks_is_an_error_naming_it() {
        let db = database_with(
            "INSERT INTO sound_descriptors (form_key, editor_id) VALUES ('0F0001:Test.esm', 'TestFocus');",
        );

        let error = named().find_records(&db).unwrap_err();

        assert!(error.to_string().contains("TestLeft"), "{error}");
    }
}
