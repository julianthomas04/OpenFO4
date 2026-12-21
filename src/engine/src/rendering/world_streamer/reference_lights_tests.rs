//! The lights a placed reference put in its cell, from the cell worker's load to a script's
//! `Disable` and `Enable`, in a staged cell, a drawn cell and a cell that is retired.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use bytemuck::Zeroable;
use glam::{Quat, Vec3};

use super::physics_prebake::headless_workers;
use super::physics_prebake::test_install::{PLAYER_LAYERS, TestInstall};
use super::staging::{DeferredSpawn, Ring};
use super::{
    CellLoadResult, CellObjectGroup, CellRequest, CellResources, CellScripts, EnableOverlay,
    PlacedItem, ScriptPlacement, VisibilityError, WorkerResponse, WorldStreamer, native_type_of,
    process_request,
};
use crate::assets::db::DbClient;
use crate::assets::db::scripts::{EnableChild, EnableChildren};
use crate::assets::world_settings::test_support::grid_of_side;
use crate::audio::test_support::SharedBuffer;
use crate::bethesda_space::position_to_engine;
use crate::rendering::gpu_driven::GpuInstance;
use crate::rendering::placed_light::{GpuPlacedLight, LIGHT_FLAG_OFF_BY_DEFAULT};
use crate::rendering::script_link::test_access::ScriptWorld;
use crate::rendering::texture_streaming::policy::ResidencyPolicy;
use crate::sim::collision::{CellColliderBatch, PrimitiveCollider};
use crate::sim::{EntityId, SimCommand, refr_entity_id};

const WORLDSPACE: &str = "000001:T.esm";
const GRID: (i32, i32) = (0, 0);
const RESIDENCY: u64 = 7;

const LAMP: &str = "000700:T.esm";
const CHANDELIER: &str = "000701:T.esm";
const MARKER: &str = "000702:T.esm";
const NEIGHBOUR: &str = "000703:T.esm";

/// A streamer over an empty install, holding the cells a test hands it.
struct Fixture {
    streamer: WorldStreamer,
    _install: TestInstall,
}

impl Fixture {
    fn new() -> Self {
        let install = TestInstall::new(PLAYER_LAYERS, &[]);
        let streamer = WorldStreamer::new(
            &install.db_path(),
            install.asset_root(),
            WORLDSPACE,
            Arc::new(Mutex::new(HashSet::new())),
            ResidencyPolicy {
                global_skip: 0,
                max_anisotropy: 1,
            },
            grid_of_side(5),
            install.settings().grass_placement,
        )
        .unwrap();
        Self {
            streamer,
            _install: install,
        }
    }

    /// Hands the streamer a cell of `light_count` lights, the lights of each reference named by
    /// `owners`, as its worker would, and registers the cell's references.
    fn cell(
        &mut self,
        owners: &[(&str, &[u32])],
        light_count: usize,
    ) -> (CellResources, Vec<GpuPlacedLight>) {
        let mut res = CellResources {
            residency: RESIDENCY,
            ..CellResources::default()
        };
        for &(key, indices) in owners {
            res.ref_lights
                .by_ref
                .insert(refr_entity_id(key), indices.to_vec());
        }
        res.index_references(GRID, &mut self.streamer.entity_cell);
        (res, vec![GpuPlacedLight::zeroed(); light_count])
    }

    fn load(&mut self, (mut res, lights): (CellResources, Vec<GpuPlacedLight>)) {
        res.lights = lights;
        self.streamer.loaded.insert(GRID, res);
    }

    fn stage(&mut self, (res, lights): (CellResources, Vec<GpuPlacedLight>)) {
        self.streamer.staging.stage(
            Ring::Full,
            GRID,
            res,
            DeferredSpawn {
                lights,
                ..DeferredSpawn::default()
            },
        );
    }

    /// What the cell's promotion does with the lights of the staged cell.
    fn promote(&mut self) {
        let staged = self.streamer.staging.take(Ring::Full, GRID).unwrap();
        let mut res = staged.res;
        res.lights = staged.spawn.lights;
        self.streamer.loaded.insert(GRID, res);
    }

    fn flags(&self) -> Vec<u32> {
        let lights = match self.streamer.loaded.get(&GRID) {
            Some(res) => &res.lights,
            None => {
                &self
                    .streamer
                    .staging
                    .get(Ring::Full, GRID)
                    .unwrap()
                    .spawn
                    .lights
            }
        };
        lights.iter().map(|light| light.flags).collect()
    }

    fn set_flags(&mut self, index: usize, flags: u32) {
        self.streamer.loaded.get_mut(&GRID).unwrap().lights[index].flags = flags;
    }
}

const OFF: u32 = LIGHT_FLAG_OFF_BY_DEFAULT;

#[test]
fn a_staged_light_follows_disable_and_enable_into_promotion() {
    let mut fixture = Fixture::new();
    let cell = fixture.cell(&[(LAMP, &[0])], 1);
    fixture.stage(cell);

    fixture.streamer.hide_placed_ref(LAMP).unwrap();
    assert_eq!(fixture.flags(), [OFF]);
    fixture.streamer.show_placed_ref(LAMP).unwrap();
    assert_eq!(fixture.flags(), [0]);
    fixture.streamer.hide_placed_ref(LAMP).unwrap();
    fixture.promote();
    assert_eq!(fixture.flags(), [OFF]);
    fixture.streamer.show_placed_ref(LAMP).unwrap();
    assert_eq!(fixture.flags(), [0]);
    fixture.streamer.hide_placed_ref(LAMP).unwrap();
    assert_eq!(fixture.flags(), [OFF]);
}

#[test]
fn enabling_a_lit_staged_light_changes_nothing_and_disabling_it_afterwards_darkens_it() {
    let mut fixture = Fixture::new();
    let cell = fixture.cell(&[(LAMP, &[0])], 1);
    fixture.stage(cell);

    fixture.streamer.show_placed_ref(LAMP).unwrap();
    assert_eq!(fixture.flags(), [0]);
    fixture.streamer.hide_placed_ref(LAMP).unwrap();
    fixture.promote();

    assert_eq!(fixture.flags(), [OFF]);
}

#[test]
fn a_switch_in_a_staged_cell_queues_no_slab_write_and_in_a_drawn_cell_one_per_light() {
    let mut fixture = Fixture::new();
    let cell = fixture.cell(&[(CHANDELIER, &[0, 1]), (LAMP, &[2])], 3);
    fixture.stage(cell);

    fixture.streamer.lamp_candidates_dirty = false;
    fixture.streamer.hide_placed_ref(CHANDELIER).unwrap();
    assert!(!fixture.streamer.has_pending_light_writes());
    assert!(fixture.streamer.lamp_candidates_dirty);

    fixture.promote();
    fixture.streamer.lamp_candidates_dirty = false;
    fixture.streamer.show_placed_ref(CHANDELIER).unwrap();
    assert!(fixture.streamer.lamp_candidates_dirty);
    let queued: Vec<u32> = fixture
        .streamer
        .light_writes
        .iter()
        .map(|write| write.index)
        .collect();
    assert_eq!(queued, [0, 1]);
    assert!(
        fixture
            .streamer
            .light_writes
            .iter()
            .all(|write| { write.grid == GRID && write.residency == RESIDENCY })
    );
}

#[test]
fn a_repeated_switch_changes_and_queues_nothing() {
    let mut fixture = Fixture::new();
    let cell = fixture.cell(&[(LAMP, &[0])], 1);
    fixture.load(cell);

    fixture.streamer.hide_placed_ref(LAMP).unwrap();
    fixture.streamer.light_writes.clear();
    fixture.streamer.lamp_candidates_dirty = false;
    fixture.streamer.hide_placed_ref(LAMP).unwrap();

    assert!(!fixture.streamer.has_pending_light_writes());
    assert!(!fixture.streamer.lamp_candidates_dirty);
    assert_eq!(fixture.flags(), [OFF]);
}

#[test]
fn hiding_a_reference_with_a_row_and_no_switchable_light_queues_nothing() {
    let mut fixture = Fixture::new();
    let (mut res, lights) = fixture.cell(&[(CHANDELIER, &[0])], 1);
    with_a_row(&mut res, NEIGHBOUR);
    res.index_references(GRID, &mut fixture.streamer.entity_cell);
    fixture.load((res, lights));
    fixture.set_flags(0, OFF);
    fixture.streamer.lamp_candidates_dirty = false;

    fixture.streamer.hide_placed_ref(NEIGHBOUR).unwrap();
    fixture.streamer.hide_placed_ref(CHANDELIER).unwrap();

    assert!(!fixture.streamer.has_pending_light_writes());
    assert!(!fixture.streamer.lamp_candidates_dirty);
    assert_eq!(fixture.flags(), [OFF]);
}

#[test]
fn enable_restores_only_the_lights_disable_switched_off() {
    let mut fixture = Fixture::new();
    let cell = fixture.cell(&[(CHANDELIER, &[0, 1]), (NEIGHBOUR, &[2])], 3);
    fixture.load(cell);
    fixture.set_flags(1, OFF);
    fixture.set_flags(2, OFF);

    fixture.streamer.hide_placed_ref(CHANDELIER).unwrap();
    assert_eq!(fixture.flags(), [OFF, OFF, OFF]);
    fixture.streamer.show_placed_ref(CHANDELIER).unwrap();

    assert_eq!(fixture.flags(), [0, OFF, OFF]);
}

#[test]
fn a_reference_without_rows_switches_its_lights_and_a_neighbour_keeps_its_own() {
    let mut fixture = Fixture::new();
    let cell = fixture.cell(&[(LAMP, &[0]), (NEIGHBOUR, &[1])], 2);
    fixture.load(cell);

    fixture.streamer.hide_placed_ref(LAMP).unwrap();

    assert_eq!(fixture.flags(), [OFF, 0]);
}

#[test]
fn a_reference_that_is_in_no_drawn_cell_is_reported_and_changes_nothing() {
    let mut fixture = Fixture::new();
    let cell = fixture.cell(&[(LAMP, &[0])], 1);
    fixture.load(cell);

    let hidden = fixture.streamer.hide_placed_ref(NEIGHBOUR);
    let shown = fixture.streamer.show_placed_ref(NEIGHBOUR);

    assert!(matches!(hidden, Err(VisibilityError::NotDrawn(key)) if key == NEIGHBOUR));
    assert!(matches!(shown, Err(VisibilityError::NotDrawn(key)) if key == NEIGHBOUR));
    assert_eq!(fixture.flags(), [0]);
}

fn marker_box(key: &str) -> PrimitiveCollider {
    PrimitiveCollider {
        ref_key: key.to_owned(),
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        half_extents: Vec3::ONE,
    }
}

fn with_marker_box(res: &mut CellResources, key: &str) {
    res.collider_payload = Some((
        Arc::new(CellColliderBatch {
            primitives: vec![marker_box(key)],
            ..CellColliderBatch::default()
        }),
        None,
    ));
}

fn with_a_row(res: &mut CellResources, key: &str) {
    res.object_groups.push(CellObjectGroup {
        mega_key: "rock".into(),
        instances: vec![GpuInstance::zeroed()],
    });
    res.ref_rows.insert(refr_entity_id(key), vec![(0, 0)]);
}

fn taken(res: &mut CellResources, key: &str) {
    let entity = refr_entity_id(key);
    res.items.insert(
        entity,
        PlacedItem {
            entity,
            base: "BASE".into(),
            count: 1,
            owner: None,
            position: Vec3::ZERO,
        },
    );
    super::world_edits::take_item(&mut res.items, &mut res.edits, entity).unwrap();
}

#[test]
fn a_taken_item_keeps_its_lookup_for_its_light_and_stays_dark_after_a_show() {
    let mut fixture = Fixture::new();
    let (mut res, lights) = fixture.cell(&[(LAMP, &[0])], 1);
    with_a_row(&mut res, LAMP);
    taken(&mut res, LAMP);
    fixture.load((res, lights));
    let entity = refr_entity_id(LAMP);
    fixture.streamer.collision_registered.insert(GRID);

    fixture.streamer.forget_taken_lookup(GRID, entity);
    assert_eq!(fixture.streamer.entity_cell.get(&entity), Some(&GRID));
    let hidden = fixture.streamer.hide_placed_ref(LAMP).unwrap();
    let shown = fixture.streamer.show_placed_ref(LAMP).unwrap();

    assert!(matches!(
        hidden,
        Some(SimCommand::RemoveRefColliders { grid: GRID, ref_key }) if ref_key == LAMP
    ));
    assert!(shown.is_none());
    assert_eq!(fixture.flags(), [OFF]);
    assert!(fixture.streamer.loaded[&GRID].hidden.is_empty());
}

#[test]
fn a_taken_item_keeps_its_lookup_for_its_marker_primitive() {
    let mut fixture = Fixture::new();
    let (mut res, lights) = fixture.cell(&[], 0);
    with_marker_box(&mut res, MARKER);
    res.index_references(GRID, &mut fixture.streamer.entity_cell);
    taken(&mut res, MARKER);
    fixture.load((res, lights));
    let entity = refr_entity_id(MARKER);

    fixture.streamer.forget_taken_lookup(GRID, entity);

    assert_eq!(fixture.streamer.entity_cell.get(&entity), Some(&GRID));
}

#[test]
fn a_taken_item_with_neither_light_nor_primitive_loses_its_lookup() {
    let mut fixture = Fixture::new();
    let (mut res, lights) = fixture.cell(&[(LAMP, &[0])], 1);
    with_a_row(&mut res, NEIGHBOUR);
    res.index_references(GRID, &mut fixture.streamer.entity_cell);
    taken(&mut res, NEIGHBOUR);
    fixture.load((res, lights));
    let neighbour = refr_entity_id(NEIGHBOUR);

    fixture.streamer.forget_taken_lookup(GRID, neighbour);

    assert!(!fixture.streamer.entity_cell.contains_key(&neighbour));
    assert!(
        fixture
            .streamer
            .entity_cell
            .contains_key(&refr_entity_id(LAMP))
    );
}

#[test]
fn a_taken_lookup_of_another_grid_is_left_alone() {
    let mut fixture = Fixture::new();
    let (mut res, lights) = fixture.cell(&[], 0);
    with_a_row(&mut res, NEIGHBOUR);
    res.index_references(GRID, &mut fixture.streamer.entity_cell);
    fixture.load((res, lights));
    let neighbour = refr_entity_id(NEIGHBOUR);

    fixture.streamer.forget_taken_lookup((9, 9), neighbour);

    assert_eq!(fixture.streamer.entity_cell.get(&neighbour), Some(&GRID));
}

#[test]
fn a_retired_cell_forgets_the_references_it_held_only_as_lights() {
    let mut fixture = Fixture::new();
    let cell = fixture.cell(&[(LAMP, &[0])], 1);
    fixture.load(cell);
    let entity = refr_entity_id(LAMP);
    assert_eq!(fixture.streamer.entity_cell.get(&entity), Some(&GRID));

    let res = fixture.streamer.loaded.remove(&GRID).unwrap();
    fixture.streamer.defer_retire(res);

    assert!(!fixture.streamer.entity_cell.contains_key(&entity));
    assert!(matches!(
        fixture.streamer.hide_placed_ref(LAMP),
        Err(VisibilityError::NotDrawn(_))
    ));
}

#[test]
fn a_reference_owned_by_two_full_cells_is_reported_and_retirement_keeps_the_other_grid() {
    let log = SharedBuffer::default();
    let _capture = log.capture("warn");
    let entity = refr_entity_id(LAMP);
    for (first, second) in [((1, 0), (2, 0)), ((2, 0), (1, 0))] {
        for owner_retires_first in [false, true] {
            let mut a = CellResources::default();
            let mut b = CellResources::default();
            a.ref_lights.by_ref.insert(entity, vec![0]);
            b.ref_lights.by_ref.insert(entity, vec![0]);
            let mut owners = HashMap::new();
            a.index_references(first, &mut owners);
            b.index_references(second, &mut owners);
            assert_eq!(owners.get(&entity), Some(&first));
            if owner_retires_first {
                a.forget_references(&mut owners);
                assert!(owners.is_empty());
                b.forget_references(&mut owners);
            } else {
                b.forget_references(&mut owners);
                assert_eq!(owners.get(&entity), Some(&first));
                a.forget_references(&mut owners);
            }
            assert!(owners.is_empty());
        }
    }
    assert!(
        log.drain()
            .contains("references belong to more than one full cell")
    );
}

#[test]
fn a_conflict_names_the_reference_by_its_form_key_when_the_cell_has_its_script_data() {
    use super::{CellScripts, ScriptPlacement, native_type_of};

    let log = SharedBuffer::default();
    let _capture = log.capture("warn");
    let entity = refr_entity_id(LAMP);
    let mut owner = CellResources::default();
    owner.ref_lights.by_ref.insert(entity, vec![0]);
    let mut other = CellResources {
        scripts: Some(Arc::new(CellScripts {
            placements: vec![ScriptPlacement {
                key: LAMP.to_owned(),
                native_type: native_type_of(None),
                initially_enabled: true,
                activated: false,
                base: None,
            }],
            ..CellScripts::default()
        })),
        ..CellResources::default()
    };
    other.ref_lights.by_ref.insert(entity, vec![0]);
    let mut owners = HashMap::new();
    owner.index_references((1, 0), &mut owners);

    other.index_references((2, 0), &mut owners);

    assert!(log.drain().contains(LAMP));
}

#[test]
fn a_reference_owned_by_two_full_cells_switches_only_the_first_owners_lights() {
    let mut fixture = Fixture::new();
    let first = fixture.cell(&[(LAMP, &[0])], 1);
    fixture.load(first);
    let mut second = CellResources {
        residency: RESIDENCY + 1,
        ..CellResources::default()
    };
    second
        .ref_lights
        .by_ref
        .insert(refr_entity_id(LAMP), vec![0]);
    second.lights = vec![GpuPlacedLight::zeroed()];
    second.index_references((1, 0), &mut fixture.streamer.entity_cell);
    fixture.streamer.loaded.insert((1, 0), second);

    fixture.streamer.hide_placed_ref(LAMP).unwrap();

    assert_eq!(fixture.flags(), [OFF]);
    assert_eq!(fixture.streamer.loaded[&(1, 0)].lights[0].flags, 0);
    fixture.streamer.show_placed_ref(LAMP).unwrap();
    assert_eq!(fixture.flags(), [0]);
    assert_eq!(fixture.streamer.loaded[&(1, 0)].lights[0].flags, 0);
}

#[test]
fn a_cell_that_registers_its_references_twice_reports_no_conflict() {
    let log = SharedBuffer::default();
    let _capture = log.capture("warn");
    let mut res = CellResources::default();
    res.ref_lights
        .by_ref
        .insert(refr_entity_id(LAMP), vec![0, 1]);
    let mut owners = HashMap::new();

    res.index_references(GRID, &mut owners);
    res.index_references(GRID, &mut owners);

    assert_eq!(owners.get(&refr_entity_id(LAMP)), Some(&GRID));
    assert_eq!(log.drain(), "");
}

fn world_of(children: &[(&str, &str, bool)], placements: &[(&str, bool)]) -> ScriptWorld {
    let index = EnableChildren::from_iter(children.iter().map(|&(parent, child, opposite)| {
        (
            parent.to_owned(),
            EnableChild {
                child: child.to_owned(),
                opposite,
            },
        )
    }));
    let mut world = ScriptWorld::new(EnableOverlay::default(), Arc::new(OnceLock::from(index)));
    world.cell_loaded(&Arc::new(CellScripts {
        placements: placements
            .iter()
            .map(|&(key, initially_enabled)| ScriptPlacement {
                key: key.to_owned(),
                native_type: native_type_of(None),
                initially_enabled,
                activated: false,
                base: None,
            })
            .collect(),
        ..CellScripts::default()
    }));
    world
}

/// Hides or shows each reference the changes of one `set_enabled` name, as the engine does; by key,
/// whether the reference was in a drawn cell.
fn apply(streamer: &mut WorldStreamer, changes: &[(String, bool)]) -> HashMap<String, bool> {
    changes
        .iter()
        .map(|(key, enabled)| {
            let outcome = if *enabled {
                streamer.show_placed_ref(key)
            } else {
                streamer.hide_placed_ref(key)
            };
            (key.clone(), outcome.is_ok())
        })
        .collect()
}

#[test]
fn an_enable_parent_switches_the_lights_of_its_opposite_children_the_other_way() {
    const PARENT: &str = "000710:T.esm";
    const OPPOSITE: &str = "000711:T.esm";
    const UNBUILT: &str = "000712:T.esm";
    let mut world = world_of(
        &[(PARENT, OPPOSITE, true), (PARENT, UNBUILT, false)],
        &[(PARENT, false), (OPPOSITE, true), (UNBUILT, false)],
    );
    let mut fixture = Fixture::new();
    let cell = fixture.cell(&[(OPPOSITE, &[0, 1])], 2);
    fixture.load(cell);
    fixture.set_flags(1, OFF);

    let enabled = world.set_enabled(PARENT, true);
    let drawn = apply(&mut fixture.streamer, &enabled);
    assert_eq!(fixture.flags(), [OFF, OFF]);
    assert!(drawn[OPPOSITE]);
    assert!(!drawn[PARENT]);
    assert!(
        !drawn[UNBUILT],
        "a child the load never built stays unbuilt"
    );
    assert!(
        !fixture
            .streamer
            .entity_cell
            .contains_key(&refr_entity_id(UNBUILT))
    );

    let disabled = world.set_enabled(PARENT, false);
    apply(&mut fixture.streamer, &disabled);
    assert_eq!(fixture.flags(), [0, OFF]);
}

#[test]
fn a_non_opposite_child_follows_its_parent_in_both_directions() {
    const PARENT: &str = "000720:T.esm";
    const CHILD: &str = "000721:T.esm";
    let mut world = world_of(&[(PARENT, CHILD, false)], &[(PARENT, true), (CHILD, true)]);
    let mut fixture = Fixture::new();
    let cell = fixture.cell(&[(CHILD, &[0])], 1);
    fixture.load(cell);

    apply(&mut fixture.streamer, &world.set_enabled(PARENT, false));
    assert_eq!(fixture.flags(), [OFF]);
    apply(&mut fixture.streamer, &world.set_enabled(PARENT, true));
    assert_eq!(fixture.flags(), [0]);
}

fn requested(sql: &str, request: &CellRequest) -> CellLoadResult {
    let install = TestInstall::new(&format!("{sql}{PLAYER_LAYERS}"), &[]);
    let db = DbClient::new(&install.db_path()).unwrap();
    let shared = headless_workers(
        &db,
        install.asset_root(),
        install.settings().grass_placement,
    )
    .unwrap();
    match process_request(request, &db, &shared) {
        WorkerResponse::Full(result) | WorkerResponse::Lod(result) => result,
        WorkerResponse::RuntimeObject(_) => panic!("a cell request answers with a cell"),
    }
}

const LIT_EXTERIOR: &str = "
    INSERT INTO worldspaces (form_key, editor_id) VALUES ('000001:T.esm', 'TestWorld');
    INSERT INTO cells (form_key, worldspace, grid_x, grid_y) VALUES
        ('000010:T.esm', '000001:T.esm', 0, 0);
    INSERT INTO lights (form_key, radius, color, flags, fade_value) VALUES
        ('000200:T.esm', 100, 16777215, 0, 1);
    INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type,
        position_x, position_y, position_z, rotation_x, rotation_y, rotation_z, scale)
        VALUES ('000700:T.esm', '000010:T.esm', '000200:T.esm',
            'PlacedObject', 10, 0, 0, 0, 0, 0, 1);";

#[test]
fn a_full_load_indexes_its_lights_and_a_lod_load_places_none() {
    let full = CellRequest::Full {
        gx: 0,
        gy: 0,
        worldspace: WORLDSPACE.to_owned(),
        epoch: 0,
    };
    let lod = CellRequest::Lod {
        gx: 0,
        gy: 0,
        worldspace: WORLDSPACE.to_owned(),
        epoch: 0,
    };

    let full = requested(LIT_EXTERIOR, &full);
    let distant = requested(LIT_EXTERIOR, &lod);

    assert_eq!(
        full.ref_lights.by_ref.get(&refr_entity_id(LAMP)),
        Some(&vec![0])
    );
    assert_eq!(full.lights.len(), 1);
    assert!(distant.lights.is_empty());
    assert!(distant.ref_lights.by_ref.is_empty());
}

#[test]
fn a_staged_cell_receives_the_light_index_of_its_load() {
    let mut fixture = Fixture::new();
    let mut result = CellLoadResult::empty(GRID, 0);
    result
        .ref_lights
        .by_ref
        .insert(refr_entity_id(LAMP), vec![0]);

    let res = fixture.streamer.cell_resources_from(&mut result);

    assert_eq!(
        res.ref_lights.by_ref.get(&refr_entity_id(LAMP)),
        Some(&vec![0])
    );
    assert!(result.ref_lights.by_ref.is_empty());
}

#[test]
fn a_reload_follows_the_enable_state_scripts_gave_the_light() {
    let install = TestInstall::new(&format!("{LIT_EXTERIOR}{PLAYER_LAYERS}"), &[]);
    let db = DbClient::new(&install.db_path()).unwrap();
    let shared = headless_workers(
        &db,
        install.asset_root(),
        install.settings().grass_placement,
    )
    .unwrap();
    let full = CellRequest::Full {
        gx: 0,
        gy: 0,
        worldspace: WORLDSPACE.to_owned(),
        epoch: 0,
    };
    let load = || match process_request(&full, &db, &shared) {
        WorkerResponse::Full(result) => result,
        _ => panic!("a full request answers with a full cell"),
    };
    let entity = refr_entity_id(LAMP);

    shared.scripts.overlay.set_all(&[(LAMP.to_owned(), false)]);
    let disabled = load();
    shared.scripts.overlay.set_all(&[(LAMP.to_owned(), true)]);
    let enabled = load();

    assert!(disabled.lights.is_empty());
    assert!(!disabled.ref_lights.by_ref.contains_key(&entity));
    assert_eq!(enabled.ref_lights.by_ref.get(&entity), Some(&vec![0]));
    assert_eq!(enabled.lights.len(), 1);
}

/// A fixture whose references and lights are known: the load of a cell with a mesh-less light, a
/// modelled light, a light with no radius, a hidden light, a precombined light and a mesh with a
/// scripted trigger and a marker primitive. The golden text was recorded from the code before
/// the light index existed and must not change with it.
#[test]
#[allow(
    clippy::float_cmp,
    reason = "the light position is matched to the exact value the load wrote"
)]
fn a_cell_load_places_the_same_references_and_indexes_its_lights() {
    const FIXTURE: &str = r#"
        INSERT INTO cells (form_key, editor_id, is_interior)
            VALUES ('000012:T.esm', 'TestInterior', 1);
        INSERT INTO statics (form_key, model_path) VALUES ('000100:T.esm', 'rock.nif');
        INSERT INTO lights (form_key, model_path, radius, color, flags, fade_value) VALUES
            ('000200:T.esm', NULL, 100, 16777215, 0, 1),
            ('000201:T.esm', 'rock.nif', 200, 16777215, 0, 1),
            ('000202:T.esm', NULL, 0, 16777215, 0, 1);
        INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type,
            position_x, position_y, position_z, rotation_x, rotation_y, rotation_z, scale,
            initially_hidden, is_in_precombined) VALUES
            ('000400:T.esm', '000012:T.esm', '000100:T.esm', 'PlacedObject', 10, 0, 0, 0, 0, 0, 1, 0, 0),
            ('000401:T.esm', '000012:T.esm', '000200:T.esm', 'PlacedObject', 20, 0, 0, 0, 0, 0, 1, 0, 0),
            ('000402:T.esm', '000012:T.esm', '000201:T.esm', 'PlacedObject', 30, 0, 0, 0, 0, 0, 1, 0, 0),
            ('000403:T.esm', '000012:T.esm', '000200:T.esm', 'PlacedObject', 40, 0, 0, 0, 0, 0, 1, 1, 0),
            ('000404:T.esm', '000012:T.esm', '000021:Fallout4.esm', 'PlacedObject', 50, 0, 0, 0, 0, 0, 1, 0, 0),
            ('000405:T.esm', '000012:T.esm', '000202:T.esm', 'PlacedObject', 60, 0, 0, 0, 0, 0, 1, 0, 0),
            ('000406:T.esm', '000012:T.esm', '000201:T.esm', 'PlacedObject', 70, 0, 0, 0, 0, 0, 1, 0, 1);
        INSERT INTO placed_primitives VALUES
            ('000404:T.esm', 1, 20, 40, 60, 0, 0, 0, 0, NULL),
            ('000402:T.esm', 1, 20, 40, 60, 0, 0, 0, 0, NULL);
        INSERT INTO script_attachments VALUES ('000402:T.esm', 'ref', NULL, 0, 'FixtureTrigger', 0, '[]');
        INSERT INTO collision_layers (form_key, editor_id, layer_index, flags, collides_with)
            VALUES ('00C003:T.esm', 'L_TRIGGER', 29, 1, '["00C001:T.esm"]');
    "#;
    const INTERIOR: &str = "000012:T.esm";
    let install = TestInstall::new(&format!("{FIXTURE}{PLAYER_LAYERS}"), &[("rock.nif", false)]);
    std::fs::write(
        format!("{}/meshes/rock.glb", install.asset_root()),
        r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
        "nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
        "buffers":[{"byteLength":36,"uri":"data:application/octet-stream;base64,AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAgD8AAAAA"}],
        "bufferViews":[{"buffer":0,"byteLength":36}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}]}"#,
    )
    .unwrap();
    let db = DbClient::new(&install.db_path()).unwrap();
    let shared = headless_workers(
        &db,
        install.asset_root(),
        install.settings().grass_placement,
    )
    .unwrap();
    let WorkerResponse::Full(result) = process_request(
        &CellRequest::Interior {
            cell_form_key: INTERIOR.to_owned(),
            grid: (0, 0),
            epoch: 0,
        },
        &db,
        &shared,
    ) else {
        panic!("interior request did not return a full cell")
    };
    let mut snapshot = Vec::new();
    for group in &result.meshes {
        for (transform, entity) in group.transforms.iter().zip(&group.entities) {
            let key = [
                "000400:T.esm",
                "000402:T.esm",
                "000403:T.esm",
                "000406:T.esm",
            ]
            .into_iter()
            .find(|key| *entity == Some(refr_entity_id(key)))
            .unwrap_or("unknown");
            snapshot.push(format!(
                "mesh {} {key} {:?}",
                group.model_path,
                transform.to_cols_array()
            ));
        }
    }
    if let Some(colliders) = &result.colliders {
        for group in &colliders.objects {
            for placement in &group.placements {
                snapshot.push(format!(
                    "collider {} {:?} {:?}",
                    group.path, placement.ref_key, placement.translation
                ));
            }
        }
        for primitive in &colliders.primitives {
            snapshot.push(format!(
                "primitive {} {:?} {:?}",
                primitive.ref_key, primitive.translation, primitive.half_extents
            ));
        }
    }
    for (index, light) in result.lights.iter().enumerate() {
        let key = [
            ("000401:T.esm", 20.0),
            ("000402:T.esm", 30.0),
            ("000406:T.esm", 70.0),
        ]
        .into_iter()
        .find(|(_, x)| light.position == position_to_engine(*x, 0.0, 0.0).to_array())
        .map_or("unknown", |(key, _)| key);
        snapshot.push(format!(
            "light {key} {index} {:?} {} {:?}",
            light.position, light.flags, light.radius
        ));
    }
    if let Some(scripts) = &result.scripts {
        for trigger in &scripts.triggers {
            snapshot.push(format!(
                "trigger {} {:?} {:?}",
                trigger.key,
                trigger.source,
                trigger.bounds()
            ));
        }
    }
    snapshot.sort();
    assert_eq!(
        snapshot.join("\n"),
        r#"collider meshes\rock.glb Some("000400:T.esm") Vec3(1.0, 0.0, 0.0)
collider meshes\rock.glb Some("000402:T.esm") Vec3(3.0, 0.0, 0.0)
light 000401:T.esm 0 [2.0, 0.0, -0.0] 0 10.0
light 000402:T.esm 1 [3.0, 0.0, -0.0] 0 20.0
light 000406:T.esm 2 [7.0, 0.0, -0.0] 0 20.0
mesh meshes\rock.glb 000400:T.esm [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0]
mesh meshes\rock.glb 000402:T.esm [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 3.0, 0.0, 0.0, 1.0]
primitive 000404:T.esm Vec3(5.0, 0.0, -0.0) Vec3(1.0, 3.0, 2.0)
trigger 000402:T.esm Primitive (Vec3(2.0, -3.0, -2.0), Vec3(4.0, 3.0, 2.0))"#
    );
    let indexed: HashMap<EntityId, Vec<u32>> = HashMap::from([
        (refr_entity_id("000401:T.esm"), vec![0]),
        (refr_entity_id("000402:T.esm"), vec![1]),
        (refr_entity_id("000406:T.esm"), vec![2]),
    ]);
    assert_eq!(result.ref_lights.by_ref, indexed);
}

/// `Vault111Cryo`.
const VAULT_111_CRYO: &str = "0016D8:Fallout4.esm";
/// The reference whose enable state its opposite children follow.
const CRYO_PARENT: &str = "2075E4:Fallout4.esm";
/// What the install's data gives `CRYO_PARENT`: 50 opposite children, 31 of them lights placed
/// without a model, and 10 non-opposite children that are disabled at load.
const OPPOSITE_LIGHTS: usize = 31;
const OPPOSITE_OTHERS: usize = 19;
const HIDDEN_CHILDREN: usize = 10;

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn enabling_the_cryo_parent_switches_off_its_opposite_lights_and_builds_none_of_the_others() {
    use super::real_install::{installed_db, installed_streamer};

    let mut streamer = installed_streamer();
    let db = installed_db();
    streamer.worker_shared.scripts.load_enable_index(&db);
    let WorkerResponse::Full(mut result) = process_request(
        &CellRequest::Interior {
            cell_form_key: VAULT_111_CRYO.to_owned(),
            grid: GRID,
            epoch: 0,
        },
        &db,
        &streamer.worker_shared,
    ) else {
        panic!("an interior request answers with a full cell");
    };
    let scripts = result.scripts.take().expect("the cell has script data");
    let mut res = CellResources {
        residency: RESIDENCY,
        lights: std::mem::take(&mut result.lights),
        ref_lights: std::mem::take(&mut result.ref_lights),
        ..CellResources::default()
    };
    res.index_references(GRID, &mut streamer.entity_cell);
    let lit_before = res
        .lights
        .iter()
        .filter(|light| light.flags & OFF != 0)
        .count();
    streamer.loaded.insert(GRID, res);
    let mut world = ScriptWorld::new(streamer.enable_overlay(), streamer.enable_index());
    world.cell_loaded(&scripts);

    let changes = world.set_enabled(CRYO_PARENT, true);
    apply(&mut streamer, &changes);

    let res = &streamer.loaded[&GRID];
    let has_light = |key: &String| res.ref_lights.by_ref.contains_key(&refr_entity_id(key));
    let opposite: Vec<&String> = changes
        .iter()
        .filter(|(_, enabled)| !enabled)
        .map(|(key, _)| key)
        .collect();
    assert_eq!(
        opposite.iter().filter(|key| has_light(key)).count(),
        OPPOSITE_LIGHTS
    );
    assert_eq!(
        opposite.iter().filter(|key| !has_light(key)).count(),
        OPPOSITE_OTHERS
    );
    let switched_off = res
        .lights
        .iter()
        .filter(|light| light.flags & OFF != 0)
        .count();
    assert_eq!(switched_off - lit_before, OPPOSITE_LIGHTS);
    let hidden_children: Vec<&String> = changes
        .iter()
        .filter(|(key, enabled)| *enabled && key != CRYO_PARENT)
        .map(|(key, _)| key)
        .collect();
    assert_eq!(hidden_children.len(), HIDDEN_CHILDREN);
    for key in hidden_children {
        assert!(
            !has_light(key),
            "{key} has a light though the load never built it"
        );
    }
}
