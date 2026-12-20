//! A collision marker's primitive from the database to the cell's collision batch, as the cell
//! worker builds it.

use super::super::physics_prebake::headless_workers;
use super::super::physics_prebake::test_install::{PLAYER_LAYERS, TestInstall};
use super::read_marker_primitives;
use crate::assets::db::DbClient;
use crate::bethesda_space::position_to_engine;
use crate::rendering::world_streamer::{
    CellLoadResult, CellRequest, WorkerResponse, WorkerShared, assemble_cell_payload,
    process_request,
};
use crate::sim::collision::{PrimitiveCollider, TerrainCollision};

const WORLDSPACE: &str = "000001:T.esm";
const EXTERIOR: &str = "000010:T.esm";
const INTERIOR: &str = "000012:T.esm";
const EXTERIOR_MARKER: &str = "000500:T.esm";
const INTERIOR_MARKER: &str = "000501:T.esm";
const INTERIOR_MODELLED: &str = "000502:T.esm";

/// A marker in the exterior cell, and in the interior a marker and a reference of another base,
/// each with a box primitive.
const CELLS: &str = "
    INSERT INTO worldspaces (form_key, editor_id) VALUES ('000001:T.esm', 'TestWorld');
    INSERT INTO cells (form_key, worldspace, grid_x, grid_y) VALUES
        ('000010:T.esm', '000001:T.esm', 0, 0);
    INSERT INTO cells (form_key, editor_id, is_interior) VALUES
        ('000012:T.esm', 'TestInterior', 1);
    INSERT INTO landscapes (form_key, cell, vertex_height_map) VALUES
        ('000013:T.esm', '000010:T.esm', zeroblob(1093));
    INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type,
            position_x, position_y, position_z, rotation_x, rotation_y, rotation_z, scale) VALUES
        ('000500:T.esm', '000010:T.esm', '000021:Fallout4.esm', 'PlacedObject', 100, 200, 300, 0, 0, 0, 1),
        ('000501:T.esm', '000012:T.esm', '000021:Fallout4.esm', 'PlacedObject', 10, 20, 30, 0, 0, 0, 1),
        ('000502:T.esm', '000012:T.esm', '000100:T.esm', 'PlacedObject', 40, 50, 60, 0, 0, 0, 1);
    INSERT INTO placed_primitives VALUES
        ('000500:T.esm', 1, 20, 40, 60, 0, 0, 0, 0),
        ('000501:T.esm', 1, 20, 40, 60, 0, 0, 0, 0),
        ('000502:T.esm', 1, 20, 40, 60, 0, 0, 0, 0);";

struct Worker {
    install: TestInstall,
    shared: WorkerShared,
}

impl Worker {
    fn new() -> Self {
        let install = TestInstall::new(&format!("{CELLS}{PLAYER_LAYERS}"), &[]);
        let db = DbClient::new(&install.db_path()).unwrap();
        let shared = headless_workers(
            &db,
            install.asset_root(),
            install.settings().grass_placement,
        )
        .unwrap();
        Self { install, shared }
    }

    fn db(&self) -> DbClient {
        DbClient::new(&self.install.db_path()).unwrap()
    }

    fn requested(&self, request: &CellRequest) -> CellLoadResult {
        match process_request(request, &self.db(), &self.shared) {
            WorkerResponse::Full(result) | WorkerResponse::Lod(result) => result,
            WorkerResponse::RuntimeObject(_) => panic!("a cell request answers with a cell"),
        }
    }

    fn assembled(&self, is_lod: bool) -> CellLoadResult {
        let db = self.db();
        let placed = db.get_placed_objects(INTERIOR).unwrap();
        let mut result = CellLoadResult::empty((0, 0), 0);
        result.marker_primitives = read_marker_primitives(&db, placed.iter());
        assemble_cell_payload(
            &mut result,
            placed.iter(),
            placed.len(),
            TerrainCollision::Absent,
            is_lod,
            false,
            &self.shared,
        );
        result
    }
}

fn primitives_of(result: &CellLoadResult) -> Vec<&PrimitiveCollider> {
    result
        .colliders
        .iter()
        .flat_map(|batch| &batch.primitives)
        .collect()
}

#[test]
fn an_exterior_cell_is_built_with_the_box_of_its_collision_marker() {
    let worker = Worker::new();

    let result = worker.requested(&CellRequest::Full {
        gx: 0,
        gy: 0,
        worldspace: WORLDSPACE.to_owned(),
        epoch: 0,
    });

    let primitives = primitives_of(&result);
    assert_eq!(primitives.len(), 1, "{EXTERIOR}");
    assert_eq!(primitives[0].ref_key, EXTERIOR_MARKER);
    assert_eq!(
        primitives[0].translation,
        position_to_engine(100.0, 200.0, 300.0)
    );
}

#[test]
fn an_interior_cell_is_built_with_the_box_of_its_collision_marker_and_of_no_other_reference() {
    let worker = Worker::new();

    let result = worker.requested(&CellRequest::Interior {
        cell_form_key: INTERIOR.to_owned(),
        grid: (0, 0),
        epoch: 0,
    });

    let keys: Vec<&str> = primitives_of(&result)
        .iter()
        .map(|primitive| primitive.ref_key.as_str())
        .collect();
    assert_eq!(keys, [INTERIOR_MARKER], "not {INTERIOR_MODELLED}");
}

#[test]
fn a_full_detail_payload_carries_the_marker_boxes_it_was_given_the_primitives_of() {
    let worker = Worker::new();

    let result = worker.assembled(false);

    assert_eq!(primitives_of(&result).len(), 1);
}

#[test]
fn a_distant_lod_cell_has_no_collision_so_no_marker_box() {
    let worker = Worker::new();

    let result = worker.assembled(true);

    assert!(result.colliders.is_none());
}
