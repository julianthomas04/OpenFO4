//! The static boxes of placed collision markers: a marker has no model, so its primitive is its
//! only geometry. Which primitives are solid is decided by [`PrimitiveRole`], the same decision
//! the trigger volumes use.

use std::collections::HashMap;

use glam::Vec3;

use super::ref_model::spawns;
use crate::assets::db::DbClient;
use crate::assets::db::collision_layers::{LayerSolidity, PlayerCollisionLayers};
use crate::assets::db::placed_objects::PlacedObject;
use crate::assets::db::placed_primitives::{
    COLLISION_MARKER_BASE, PlacedPrimitive, PrimitiveLayer, PrimitiveRole,
};
use crate::bethesda_space::{UNITS_TO_ENGINE, position_to_engine, rotation_to_engine};
use crate::papyrus::LOG_TARGET;
use crate::sim::collision::PrimitiveCollider;

/// The primitives of the collision-marker references among `placements`, by reference key. A
/// failed read is logged and leaves them without colliders.
pub(super) fn read_marker_primitives<'a>(
    db: &DbClient,
    placements: impl Iterator<Item = &'a PlacedObject>,
) -> HashMap<String, PlacedPrimitive> {
    let keys: Vec<&str> = placements
        .filter(|obj| obj.base_object.as_deref() == Some(COLLISION_MARKER_BASE))
        .filter_map(|obj| obj.form_key.as_deref())
        .collect();
    if keys.is_empty() {
        return HashMap::new();
    }
    db.get_placed_primitives(&keys).unwrap_or_else(|error| {
        tracing::error!(target: LOG_TARGET, "the primitives of the collision markers cannot be read ({error:#}); they have no collider");
        HashMap::new()
    })
}

/// How a cell's collision markers become colliders.
pub(super) struct MarkerColliders<'a> {
    pub(super) primitives: &'a HashMap<String, PlacedPrimitive>,
    pub(super) layers: &'a PlayerCollisionLayers,
}

impl MarkerColliders<'_> {
    /// The boxes of the collision markers among `placements` that spawn (by `overlay`, else by
    /// their initial state, as for every other reference).
    pub(super) fn colliders<'a>(
        &self,
        placements: impl Iterator<Item = &'a PlacedObject>,
        overlay: &HashMap<String, bool>,
    ) -> Vec<PrimitiveCollider> {
        placements
            .filter(|obj| spawns(obj, overlay))
            .filter_map(|obj| self.collider_of(obj))
            .collect()
    }

    /// The box of `obj` when it is a collision marker with a box primitive on a layer that
    /// touches the player; a primitive without a layer is solid. A marker whose primitive is not a
    /// box gets none and is reported once.
    fn collider_of(&self, obj: &PlacedObject) -> Option<PrimitiveCollider> {
        let key = obj.form_key.as_deref()?;
        let primitive = self.primitives.get(key)?;
        if PrimitiveRole::of(obj.base_object.as_deref(), primitive.shape) != PrimitiveRole::Solid {
            crate::utils::warn_once(&format!("primitive-collider:{key}"), || {
                format!(
                    "{key} is a collision marker with a {:?} primitive; only boxes collide, so it has no collider",
                    primitive.shape
                )
            });
            return None;
        }
        let layer = match primitive.collision_layer {
            PrimitiveLayer::Unreadable => return None,
            PrimitiveLayer::Unset => None,
            PrimitiveLayer::On(layer) => Some(layer),
        };
        (self.layers.solidity(layer) != LayerSolidity::NeverTouchesPlayer)
            .then(|| box_of(key, obj, primitive))
    }
}

/// The box of `primitive` at the reference's pose, its half-extents (stored in the reference's
/// x, y, z) in engine axes and scaled by the reference.
fn box_of(key: &str, obj: &PlacedObject, primitive: &PlacedPrimitive) -> PrimitiveCollider {
    let [x, y, z] = primitive.half_extents;
    PrimitiveCollider {
        ref_key: key.to_owned(),
        translation: position_to_engine(
            obj.position_x as f32,
            obj.position_y as f32,
            obj.position_z as f32,
        ),
        rotation: rotation_to_engine(
            obj.rotation_x as f32,
            obj.rotation_y as f32,
            obj.rotation_z as f32,
        ),
        half_extents: Vec3::new(x, z, y) * UNITS_TO_ENGINE * obj.scale as f32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::collision_layers::fixtures::dropping_layer;
    use crate::assets::db::placed_primitives::PrimitiveShape;
    use crate::assets::db::test_support::database_with;
    use crate::audio::test_support::SharedBuffer;

    const MARKER_REF: &str = "00AB01:Fallout4.esm";
    const OTHER_REF: &str = "00AB02:Fallout4.esm";

    fn reference(key: &str, base: &str) -> PlacedObject {
        let mut obj = PlacedObject::runtime(
            key.to_owned(),
            base.to_owned(),
            [100.0, 200.0, 300.0],
            0.0,
            1,
        );
        obj.scale = 2.0;
        obj
    }

    fn primitive(shape: PrimitiveShape) -> PlacedPrimitive {
        PlacedPrimitive {
            shape,
            half_extents: [10.0, 20.0, 30.0],
            collision_layer: PrimitiveLayer::Unset,
        }
    }

    fn colliders_of(
        objects: &[PlacedObject],
        primitives: &[(&str, PlacedPrimitive)],
        overlay: &HashMap<String, bool>,
    ) -> Vec<PrimitiveCollider> {
        let primitives = primitives
            .iter()
            .map(|(key, primitive)| ((*key).to_owned(), *primitive))
            .collect();
        MarkerColliders {
            primitives: &primitives,
            layers: &PlayerCollisionLayers::all_solid(),
        }
        .colliders(objects.iter(), overlay)
    }

    #[test]
    fn a_collision_marker_box_is_a_box_at_its_pose_scaled_by_the_reference() {
        let marker = reference(MARKER_REF, COLLISION_MARKER_BASE);

        let colliders = colliders_of(
            std::slice::from_ref(&marker),
            &[(MARKER_REF, primitive(PrimitiveShape::Box))],
            &HashMap::new(),
        );

        assert_eq!(colliders.len(), 1);
        assert_eq!(colliders[0].ref_key, MARKER_REF);
        assert_eq!(
            colliders[0].translation,
            position_to_engine(100.0, 200.0, 300.0)
        );
        assert_eq!(
            colliders[0].half_extents,
            Vec3::new(10.0, 30.0, 20.0) * UNITS_TO_ENGINE * 2.0
        );
    }

    #[test]
    fn a_box_of_a_model_bearing_static_is_no_collider() {
        let occluder = reference(OTHER_REF, "0A1B2C:Fallout4.esm");

        let colliders = colliders_of(
            std::slice::from_ref(&occluder),
            &[(OTHER_REF, primitive(PrimitiveShape::Box))],
            &HashMap::new(),
        );

        assert_eq!(colliders, Vec::new());
    }

    #[test]
    fn a_plane_and_a_sphere_marker_get_no_collider_and_one_warning_each() {
        let log = SharedBuffer::default();
        let _capture = log.capture("warn");
        let plane = reference(MARKER_REF, COLLISION_MARKER_BASE);
        let sphere = reference(OTHER_REF, COLLISION_MARKER_BASE);
        let objects = [plane, sphere];
        let primitives = [
            (MARKER_REF, primitive(PrimitiveShape::Plane)),
            (OTHER_REF, primitive(PrimitiveShape::Sphere)),
        ];

        let first = colliders_of(&objects, &primitives, &HashMap::new());
        let again = colliders_of(&objects, &primitives, &HashMap::new());

        assert!(first.is_empty() && again.is_empty());
        let warnings = log.drain();
        assert_eq!(warnings.matches(MARKER_REF).count(), 1, "{warnings}");
        assert_eq!(warnings.matches(OTHER_REF).count(), 1, "{warnings}");
        assert!(warnings.contains("Plane") && warnings.contains("Sphere"));
    }

    #[test]
    fn a_marker_that_starts_hidden_has_no_collider_until_a_script_enables_it() {
        let mut marker = reference(MARKER_REF, COLLISION_MARKER_BASE);
        marker.initially_hidden = true;
        let objects = [marker];
        let primitives = [(MARKER_REF, primitive(PrimitiveShape::Box))];

        let hidden = colliders_of(&objects, &primitives, &HashMap::new());
        let enabled = colliders_of(
            &objects,
            &primitives,
            &HashMap::from([(MARKER_REF.to_owned(), true)]),
        );

        assert_eq!(hidden, Vec::new());
        assert_eq!(enabled.len(), 1);
    }

    #[test]
    fn a_scripted_disable_leaves_an_initially_enabled_marker_without_a_collider() {
        let marker = reference(MARKER_REF, COLLISION_MARKER_BASE);

        let colliders = colliders_of(
            std::slice::from_ref(&marker),
            &[(MARKER_REF, primitive(PrimitiveShape::Box))],
            &HashMap::from([(MARKER_REF.to_owned(), false)]),
        );

        assert_eq!(colliders, Vec::new());
    }

    #[test]
    fn a_collision_marker_box_is_turned_clockwise_by_the_heading_of_its_reference() {
        const HEADING: f32 = 0.7;
        let mut marker = reference(MARKER_REF, COLLISION_MARKER_BASE);
        marker.rotation_z = f64::from(HEADING);
        marker.scale = 1.0;
        // The corner of the box at +half_extents in engine axes: east, south (engine +z), up.
        let (east, north, up) = (10.0, -20.0, 30.0);
        let (sin, cos) = HEADING.sin_cos();
        let corner_in_the_game = [
            100.0 + east * cos + north * sin,
            200.0 - east * sin + north * cos,
            300.0 + up,
        ];

        let colliders = colliders_of(
            std::slice::from_ref(&marker),
            &[(MARKER_REF, primitive(PrimitiveShape::Box))],
            &HashMap::new(),
        );

        let corner = colliders[0].translation + colliders[0].rotation * colliders[0].half_extents;
        let [x, y, z] = corner_in_the_game;
        assert!(
            corner.abs_diff_eq(position_to_engine(x, y, z), 1e-4),
            "the box's far corner is at {corner}, expected {}",
            position_to_engine(x, y, z)
        );
    }

    #[test]
    fn a_marker_box_on_a_layer_that_never_touches_the_player_is_no_collider() {
        const DEAF_LAYER: u8 = 12;
        let marker = reference(MARKER_REF, COLLISION_MARKER_BASE);
        let layers = dropping_layer(i64::from(DEAF_LAYER));
        let on_layer = |layer| {
            let primitives = HashMap::from([(
                MARKER_REF.to_owned(),
                PlacedPrimitive {
                    collision_layer: layer,
                    ..primitive(PrimitiveShape::Box)
                },
            )]);
            MarkerColliders {
                primitives: &primitives,
                layers: &layers,
            }
            .colliders(std::iter::once(&marker), &HashMap::new())
        };

        assert_eq!(on_layer(PrimitiveLayer::On(DEAF_LAYER)), Vec::new());
        assert_eq!(on_layer(PrimitiveLayer::On(DEAF_LAYER + 1)).len(), 1);
        assert_eq!(on_layer(PrimitiveLayer::Unset).len(), 1);
        assert_eq!(on_layer(PrimitiveLayer::Unreadable), Vec::new());
    }

    const READ_MARKERS: &str = "
        INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type,
            position_x, position_y, position_z, rotation_x, rotation_y, rotation_z, scale) VALUES
          ('MARKER', 'C', '000021:Fallout4.esm', 'PlacedObject', 0, 0, 0, 0, 0, 0, 1),
          ('MODELLED', 'C', '0A1B2C:Fallout4.esm', 'PlacedObject', 0, 0, 0, 0, 0, 0, 1),
          ('BARE', 'C', '000021:Fallout4.esm', 'PlacedObject', 0, 0, 0, 0, 0, 0, 1);
        INSERT INTO placed_primitives VALUES
          ('MARKER', 1, 20, 40, 60, 0, 0, 0, 0, NULL),
          ('MODELLED', 1, 20, 40, 60, 0, 0, 0, 0, NULL);";

    #[test]
    fn only_the_primitives_of_collision_markers_are_read() {
        let db = database_with(READ_MARKERS);
        let placed = db.get_placed_objects("C").unwrap();

        let primitives = read_marker_primitives(&db, placed.iter());

        assert_eq!(primitives.keys().collect::<Vec<_>>(), ["MARKER"]);
        assert_eq!(primitives["MARKER"].half_extents, [10.0, 20.0, 30.0]);
    }

    #[test]
    fn a_stored_layer_decides_which_marker_boxes_of_a_cell_become_colliders() {
        const NAV_CUT: i64 = 49;
        const SOLID: i64 = 1;
        let db = database_with(&format!(
            "INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type,
                position_x, position_y, position_z, rotation_x, rotation_y, rotation_z, scale) VALUES
              ('CUT', 'C', '000021:Fallout4.esm', 'PlacedObject', 0, 0, 0, 0, 0, 0, 1),
              ('WALL', 'C', '000021:Fallout4.esm', 'PlacedObject', 0, 0, 0, 0, 0, 0, 1),
              ('BARE', 'C', '000021:Fallout4.esm', 'PlacedObject', 0, 0, 0, 0, 0, 0, 1);
            INSERT INTO placed_primitives VALUES
              ('CUT', 1, 20, 40, 60, 0, 0, 0, 0, {NAV_CUT}),
              ('WALL', 1, 20, 40, 60, 0, 0, 0, 0, {SOLID}),
              ('BARE', 1, 20, 40, 60, 0, 0, 0, 0, NULL);"
        ));
        let placed = db.get_placed_objects("C").unwrap();
        let primitives = read_marker_primitives(&db, placed.iter());

        let colliders = MarkerColliders {
            primitives: &primitives,
            layers: &dropping_layer(NAV_CUT),
        }
        .colliders(placed.iter(), &HashMap::new());

        let mut built: Vec<&str> = colliders.iter().map(|c| c.ref_key.as_str()).collect();
        built.sort_unstable();
        assert_eq!(built, ["BARE", "WALL"]);
    }

    #[test]
    fn a_cell_without_collision_markers_reads_nothing() {
        let db = database_with(&format!("{READ_MARKERS}DROP TABLE placed_primitives;"));
        let placed: Vec<_> = db
            .get_placed_objects("C")
            .unwrap()
            .into_iter()
            .filter(|obj| obj.form_key.as_deref() == Some("MODELLED"))
            .collect();

        assert_eq!(read_marker_primitives(&db, placed.iter()), HashMap::new());
    }

    #[test]
    fn markers_whose_primitives_cannot_be_read_get_no_collider_and_the_failure_is_logged() {
        let log = SharedBuffer::default();
        let _capture = log.capture("error");
        let db = database_with(&format!("{READ_MARKERS}DROP TABLE placed_primitives;"));
        let placed = db.get_placed_objects("C").unwrap();

        let primitives = read_marker_primitives(&db, placed.iter());

        assert_eq!(primitives, HashMap::new());
        let errors = log.drain();
        assert!(
            errors.contains("primitives of the collision markers cannot be read"),
            "{errors}"
        );
    }
}

#[cfg(test)]
mod wiring_tests;
