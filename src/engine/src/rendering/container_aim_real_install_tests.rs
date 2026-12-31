//! Aiming at placed containers of an installed interior: the cell built by the streaming worker,
//! its collision installed in the sim, the crosshair picked and classified as the frame does.
//! Ignored: needs a converted installation (`OPENFO4_INSTALL_DIR`).

use std::collections::HashSet;

use glam::Vec3;

use super::activation;
use super::grab_input::{AimTarget, pick_class};
use super::pick_settings::ORIGINAL_PICK_DEFAULTS;
use super::world_streamer::real_install::{InstalledInterior, interior_cell};
use crate::assets::db::test_support::installed_database;
use crate::bethesda_space::{UNITS_TO_ENGINE, position_to_engine};
use crate::sim::{
    EntityId, EyeHeights, PickClass, PlayerMovement, SimCommand, SimWorld, WorldClock,
    refr_entity_id,
};

const VAULT_111_CRYO: &str = "Vault111Cryo";
const GRID: (i32, i32) = (0, 0);
const FRAME_DT: f32 = 1.0 / 60.0;
/// How far in front of a container's collision centre the eye stands, in game units.
const EYE_DISTANCE: f32 = 70.0;

/// The cell's collision installed in a sim of its own, with the containers and items the worker
/// found in it.
struct AimWorld {
    sim: SimWorld,
    containers: HashSet<EntityId>,
    items: HashSet<EntityId>,
}

impl AimWorld {
    fn load(cell_editor_id: &str) -> Self {
        let cell_form_key = installed_database()
            .get_cell_by_editor_id(cell_editor_id)
            .expect("the cell query runs")
            .and_then(|cell| cell.form_key)
            .unwrap_or_else(|| panic!("the installed database has the cell {cell_editor_id}"));
        let InstalledInterior {
            colliders,
            baked_colliders,
            containers,
            items,
            ..
        } = interior_cell(&cell_form_key);
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        sim.apply(SimCommand::SetInteriorMode(true));
        sim.apply(SimCommand::AddCellColliders {
            grid: GRID,
            batch: colliders,
            baked: Some(baked_colliders),
        });
        sim.apply(SimCommand::SetPhysicsCenter {
            grid: GRID,
            radius: 1,
        });
        sim.tick(FRAME_DT);
        Self {
            sim,
            containers: containers
                .iter()
                .map(|container| container.entity)
                .collect(),
            items: items.iter().map(|item| item.entity).collect(),
        }
    }

    fn is_container(&self, entity: EntityId) -> bool {
        self.containers.contains(&entity)
    }

    /// As the frame classifies a ref; the cryo wing's load doors, furniture and animated objects
    /// play no part.
    fn pick_class_of(&self, ref_id: &str) -> PickClass {
        let activation = activation::resolve(
            ref_id,
            activation::FurnitureUse::Seats,
            |_| false,
            |entity| self.is_container(entity),
            |_| false,
            |_| false,
        );
        pick_class(activation.is_some(), || {
            self.items.contains(&refr_entity_id(ref_id))
        })
    }

    /// What the crosshair at `eye` looking along `dir` aims at, and the ref it hit.
    fn aim(&self, eye: Vec3, dir: Vec3) -> (Option<String>, AimTarget) {
        let hit = self
            .sim
            .pick_hit(ORIGINAL_PICK_DEFAULTS.aim_from(eye, dir), |ref_id| {
                self.pick_class_of(ref_id)
            });
        let Some(ref_id) = hit.and_then(|hit| hit.ref_id) else {
            return (None, AimTarget::Nothing);
        };
        let target = AimTarget::resolve(
            self.pick_class_of(&ref_id),
            refr_entity_id(&ref_id),
            |entity| self.is_container(entity),
            |_| false,
            |_| false,
        );
        (Some(ref_id), target)
    }
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn a_crosshair_in_front_of_a_vault_111_container_aims_at_that_container() {
    // The file cabinet and the bathroom mirror of the cryo wing, each with the side of the room
    // the player stands on, as a Bethesda direction from the container.
    let cases = [
        ("0ADF3B:Fallout4.esm", position_to_engine(-1.0, 0.0, 0.0)),
        ("0B9579:Fallout4.esm", position_to_engine(0.0, -1.0, 0.0)),
    ];
    let world = AimWorld::load(VAULT_111_CRYO);
    for (container, room_side) in cases {
        assert!(
            world.is_container(refr_entity_id(container)),
            "{container} is not registered"
        );
        let centre = world
            .sim
            .ref_collider_centre(container)
            .unwrap_or_else(|| panic!("{container} has no collider"));
        let eye = centre + room_side.normalize() * EYE_DISTANCE * UNITS_TO_ENGINE;

        let (ref_id, target) = world.aim(eye, centre - eye);

        assert_eq!(ref_id.as_deref(), Some(container));
        assert_eq!(target, AimTarget::Container(refr_entity_id(container)));
    }
}
