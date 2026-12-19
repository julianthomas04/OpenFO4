//! Where the placed references of the data stand, for the sounds scripts start at them: read from
//! the database, so a reference counts whether or not its cell is drawn. A reference moved at run
//! time (an actor) is still found where it was placed.

use std::cell::RefCell;
use std::collections::HashMap;

use glam::Vec3;

use crate::assets::db::DbClient;

pub(in crate::rendering) struct PlacedPositions {
    /// `None` when the database could not be opened, reported once.
    db: Option<DbClient>,
    known: RefCell<HashMap<String, Option<Vec3>>>,
}

impl PlacedPositions {
    pub(in crate::rendering) fn open(db_path: &str) -> Self {
        match DbClient::new(db_path) {
            Ok(db) => Self::from_database(db),
            Err(error) => {
                tracing::error!("the sources of script sounds cannot be placed: {error:#}");
                Self {
                    db: None,
                    known: RefCell::default(),
                }
            }
        }
    }

    pub(in crate::rendering) fn from_database(db: DbClient) -> Self {
        Self {
            db: Some(db),
            known: RefCell::default(),
        }
    }

    /// Where the reference `key` was placed, in game units; none when the data does not say.
    pub(in crate::rendering) fn position_of(&self, key: &str) -> Option<Vec3> {
        if let Some(known) = self.known.borrow().get(key) {
            return *known;
        }
        let position = self.read(key);
        self.known.borrow_mut().insert(key.to_owned(), position);
        position
    }

    fn read(&self, key: &str) -> Option<Vec3> {
        match self.db.as_ref()?.get_placed_position(key) {
            Ok(position) => position.map(|[x, y, z]| Vec3::new(x as f32, y as f32, z as f32)),
            Err(error) => {
                crate::utils::error_once(&format!("placed-position:{key}"), || {
                    format!("the placement of {key} cannot be read: {error:#}")
                });
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::test_support::database_with;

    fn positions() -> PlacedPositions {
        PlacedPositions::from_database(database_with(
            "INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type,
                 position_x, position_y, position_z)
             VALUES ('0A:T.esm', 'C1:T.esm', '0B:T.esm', 'PlacedObject', 100, -200, 300.5);",
        ))
    }

    #[test]
    fn a_reference_stands_where_the_data_placed_it() {
        assert_eq!(
            positions().position_of("0A:T.esm"),
            Some(Vec3::new(100.0, -200.0, 300.5))
        );
    }

    #[test]
    fn a_reference_the_data_does_not_know_has_no_position_and_is_asked_once() {
        let positions = positions();

        assert_eq!(positions.position_of("0F:T.esm"), None);
        assert_eq!(positions.position_of("0F:T.esm"), None);
        assert!(positions.known.borrow().contains_key("0F:T.esm"));
    }

    #[test]
    fn without_a_database_nothing_has_a_position() {
        let positions = PlacedPositions {
            db: None,
            known: RefCell::default(),
        };

        assert_eq!(positions.position_of("0A:T.esm"), None);
    }
}
