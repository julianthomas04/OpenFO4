//! The interface sounds the container screen's movie plays by name: on a new selection, and on
//! switching to the player's or the container's pane. The names are sound descriptor editor ids;
//! startup finds their records.

use crate::assets::db::DbClient;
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
