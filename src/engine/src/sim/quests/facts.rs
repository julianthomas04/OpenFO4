//! What the quest system knows about references from the data: which ones are actors.

use std::collections::HashSet;

use super::keys::{RefKey, RefScriptType};
use crate::assets::db::placed_objects::PlacedActor;

/// The player's reference; it has no placed reference row.
pub const PLAYER_REF: &str = "000014:Fallout4.esm";

/// The player and the placed actors. Types the references that fills find in data.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RefTypes {
    actors: HashSet<RefKey>,
}

impl RefTypes {
    pub fn new(actors: impl IntoIterator<Item = RefKey>) -> Self {
        Self {
            actors: actors.into_iter().collect(),
        }
    }

    pub fn from_placed_actors(actors: &[PlacedActor]) -> Self {
        Self::new(
            actors
                .iter()
                .map(|actor| RefKey::new(actor.form_key.as_str())),
        )
    }

    /// The player or a placed actor.
    pub fn is_actor(&self, reference: &RefKey) -> bool {
        reference.as_str() == PLAYER_REF || self.actors.contains(reference)
    }

    /// For a reference a fill finds in data: an actor is `Actor`, every other placed reference
    /// `ObjectReference`.
    pub fn of_placed(&self, reference: &RefKey) -> RefScriptType {
        if self.is_actor(reference) {
            RefScriptType::Actor
        } else {
            RefScriptType::ObjectReference
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_player_is_an_actor_without_any_placed_row() {
        assert_eq!(
            RefTypes::default().of_placed(&RefKey::new(PLAYER_REF)),
            RefScriptType::Actor
        );
    }

    #[test]
    fn placed_actors_are_actors_and_other_references_are_object_references() {
        let types = RefTypes::from_placed_actors(&[PlacedActor {
            form_key: "000B01:Test.esm".into(),
            base: "000B02:Test.esm".into(),
        }]);

        assert_eq!(
            types.of_placed(&RefKey::new("000B01:Test.esm")),
            RefScriptType::Actor
        );
        assert_eq!(
            types.of_placed(&RefKey::new("000B03:Test.esm")),
            RefScriptType::ObjectReference
        );
    }
}
