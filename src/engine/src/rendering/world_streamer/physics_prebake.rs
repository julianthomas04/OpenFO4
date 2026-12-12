//! The offline physics cache bake: puts on disk every collider blob the full-detail cell loads of
//! an install build, so the game finds them warm. Cells are walked exactly as the streaming
//! worker assembles them, so the blob keys match.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::Context;
use rayon::prelude::*;
use tracing::warn;

use super::cell_collision::CollisionPlacements;
use super::ref_model::{RefModel, resolve_ref_model};
use super::weapons::WeaponSinks;
use super::{
    WorkerShared, WorldStreamer, expand_weapon_refr, joint_fingerprint, load_collision_shapes,
    new_bake_cache, ragdoll_sidecar_path, refr_world, resolve_cell_terrain, terrain_collider_spec,
    worldspace_persistents,
};
use crate::assets::db::DbClient;
use crate::assets::db::placed_objects::PlacedObject;
use crate::assets::types::terrain;
use crate::game_flow::spawn_locations::COMMONWEALTH;
use crate::rendering::game_settings::GameSettings;
use crate::rendering::texture_streaming::policy::ResidencyPolicy;
use crate::sim::bake::{BlobStats, ShapeBakeCache};
use crate::sim::collision::{CellColliderBatch, ObjectColliderGroup, TerrainCollision};

/// How far a bake has come, in work units: one per cell plus one for the item bases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrebakeProgress {
    Total(u64),
    Completed(u64),
}

/// Bakes the collider blobs of every exterior cell of every worldspace, every interior cell and
/// every pick-upable item base of the install whose database is `db_path`. Blobs already on disk
/// are trusted, not decoded. `report` hears the total first, then each completed unit in order;
/// its error stops the bake.
pub(crate) fn prebake_install(
    db_path: &str,
    asset_root: &str,
    settings: &GameSettings,
    report: impl Fn(PrebakeProgress) -> anyhow::Result<()> + Sync,
) -> anyhow::Result<BlobStats> {
    let streamer = headless_streamer(db_path, asset_root, settings)?;
    prebake(&streamer.worker_shared, db_path, report)
}

/// A streamer whose workers never get a request: only its shared lookups are used.
fn headless_streamer(
    db_path: &str,
    asset_root: &str,
    settings: &GameSettings,
) -> anyhow::Result<WorldStreamer> {
    WorldStreamer::new(
        db_path,
        asset_root,
        COMMONWEALTH,
        Arc::new(Mutex::new(HashSet::new())),
        ResidencyPolicy {
            global_skip: 0,
            max_anisotropy: 1,
        },
        settings.loaded_grid,
        settings.grass_placement,
    )
    .context("the cell lookups could not be loaded")
}

fn prebake(
    shared: &WorkerShared,
    db_path: &str,
    report: impl Fn(PrebakeProgress) -> anyhow::Result<()> + Sync,
) -> anyhow::Result<BlobStats> {
    let db = DbClient::new(db_path).context("the database could not be opened")?;
    let units = work_units(&db)?;
    report(PrebakeProgress::Total(units.len() as u64))?;
    let baker = Baker {
        shared,
        cache: new_bake_cache(&shared.asset_root, &shared.player_layers).trusting_existing_blobs(),
        claimed: Mutex::new(HashSet::new()),
        joint_fingerprints: Mutex::new(HashMap::new()),
    };
    let template = Mutex::new(db);
    let completed = Mutex::new(0u64);
    units.par_iter().try_for_each_init(
        || locked(&template).try_clone(),
        |db, unit| {
            let db = db
                .as_ref()
                .map_err(|error| anyhow::anyhow!("a database connection failed: {error:#}"))?;
            baker.bake(unit, db);
            let mut done = locked(&completed);
            *done += 1;
            report(PrebakeProgress::Completed(*done))
        },
    )?;
    baker.cache.flush_sidecar_index();
    Ok(baker.cache.stats())
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One progress unit of the bake.
enum WorkUnit {
    Exterior {
        worldspace: String,
        grid: (i32, i32),
        cell_form_key: String,
    },
    Interior {
        cell_form_key: String,
    },
    ItemBases,
}

/// The full-detail cells the streamer can load, plus the item bases. Grid cells come without the
/// worldspace persistent cell, whose references are folded into their grid cells.
fn work_units(db: &DbClient) -> anyhow::Result<Vec<WorkUnit>> {
    let mut units = vec![WorkUnit::ItemBases];
    for worldspace in db
        .get_worldspaces()
        .context("the worldspaces could not be listed")?
    {
        let Some(worldspace) = worldspace.form_key else {
            warn!("physics cache: a worldspace row has no form key; skipped");
            continue;
        };
        let cells = db
            .get_cells(&worldspace)
            .with_context(|| format!("the cells of worldspace {worldspace} could not be listed"))?;
        for cell in cells {
            match (cell.form_key, cell.grid_x, cell.grid_y) {
                (Some(cell_form_key), Some(gx), Some(gy)) => units.push(WorkUnit::Exterior {
                    worldspace: worldspace.clone(),
                    grid: (i32::from(gx), i32::from(gy)),
                    cell_form_key,
                }),
                (form_key, ..) => warn!(
                    "physics cache: cell {} of worldspace {worldspace} has no form key or grid; \
                     the streamer never loads it",
                    form_key.as_deref().unwrap_or("?")
                ),
            }
        }
    }
    let interiors = db
        .get_interior_cells()
        .context("the interior cells could not be listed")?;
    units.extend(
        interiors
            .into_iter()
            .filter_map(|cell| cell.form_key)
            .map(|cell_form_key| WorkUnit::Interior { cell_form_key }),
    );
    Ok(units)
}

/// Builds each blob once across all workers.
struct Baker<'a> {
    shared: &'a WorkerShared,
    cache: ShapeBakeCache,
    /// The (mesh path, scale bits, dynamic) sources some batch already ensures.
    claimed: Mutex<HashSet<(String, u32, bool)>>,
    /// Per mesh path, memoized: the parsed model behind it may leave the mesh cache between two
    /// scales of the mesh.
    joint_fingerprints: Mutex<HashMap<String, Option<u64>>>,
}

impl Baker<'_> {
    fn bake(&self, unit: &WorkUnit, db: &DbClient) {
        match unit {
            WorkUnit::Exterior {
                worldspace,
                grid,
                cell_form_key,
            } => self.ensure(self.exterior_batch(db, worldspace, *grid, cell_form_key)),
            WorkUnit::Interior { cell_form_key } => {
                self.ensure(self.interior_batch(db, cell_form_key));
            }
            WorkUnit::ItemBases => {
                for batch in item_base_batches(self.shared) {
                    self.ensure(batch);
                }
            }
        }
    }

    fn exterior_batch(
        &self,
        db: &DbClient,
        worldspace: &str,
        (gx, gy): (i32, i32),
        cell_form_key: &str,
    ) -> CellColliderBatch {
        let terrain = resolve_cell_terrain(
            db.get_landscape_at(worldspace, gx, gy),
            gx,
            gy,
            |landscape| {
                let cpu = terrain::build_cell_cpu(landscape, &self.shared.ltex_to_diffuse)?;
                Ok(((), TerrainCollision::Present(terrain_collider_spec(&cpu))))
            },
        )
        .collision;
        let placed = match db.get_placed_objects(cell_form_key) {
            Ok(placed) => placed,
            Err(error) => {
                warn!(
                    "physics cache: the objects of cell ({gx}, {gy}) could not be loaded: {error:#}"
                );
                return CellColliderBatch {
                    terrain: terrain.without_objects(),
                    objects: Vec::new(),
                };
            }
        };
        let persistents = worldspace_persistents(db, self.shared, worldspace);
        let persistent = persistents.get(&(gx, gy)).map_or(&[][..], Vec::as_slice);
        collision_batch(self.shared, placed.iter().chain(persistent), terrain, false)
    }

    fn interior_batch(&self, db: &DbClient, cell_form_key: &str) -> CellColliderBatch {
        match db.get_placed_objects(cell_form_key) {
            Ok(placed) => {
                collision_batch(self.shared, placed.iter(), TerrainCollision::Absent, false)
            }
            Err(error) => {
                warn!(
                    "physics cache: the objects of interior {cell_form_key} could not be loaded: {error:#}"
                );
                CellColliderBatch::default()
            }
        }
    }

    fn ensure(&self, mut batch: CellColliderBatch) {
        self.claim_unbaked(&mut batch.objects);
        self.cache.ensure_cell_blobs(
            &batch,
            |path| load_collision_shapes(self.shared, path),
            |path| self.joint_fingerprint(path),
            |path| ragdoll_sidecar_path(&self.shared.asset_root, path),
        );
    }

    /// Keeps one placement per (path, scale, dynamic) source no earlier batch claimed. The bake
    /// keys every group of a path as dynamic once any group of that path in the batch is, so the
    /// groups are marked that way before the claim.
    fn claim_unbaked(&self, objects: &mut Vec<ObjectColliderGroup>) {
        let dynamic_paths: HashSet<String> = objects
            .iter()
            .filter(|group| group.dynamic)
            .map(|group| group.path.clone())
            .collect();
        let mut claimed = locked(&self.claimed);
        for group in objects.iter_mut() {
            group.dynamic = dynamic_paths.contains(&group.path);
            group.placements.retain(|placement| {
                claimed.insert((group.path.clone(), placement.scale.to_bits(), group.dynamic))
            });
        }
        objects.retain(|group| !group.placements.is_empty());
    }

    fn joint_fingerprint(&self, path: &str) -> Option<u64> {
        if let Some(&fingerprint) = locked(&self.joint_fingerprints).get(path) {
            return fingerprint;
        }
        let fingerprint = joint_fingerprint(self.shared, path);
        locked(&self.joint_fingerprints).insert(path.to_owned(), fingerprint);
        fingerprint
    }
}

/// Every pick-upable item base once at scale 1, placed and dropped: what a leveled roll places
/// and what the player drops, neither of which a cell walk can foresee.
fn item_base_batches(shared: &WorkerShared) -> [CellColliderBatch; 2] {
    let items: Vec<PlacedObject> = shared
        .base_object_lookup
        .iter()
        .filter(|(_, info)| info.pickable)
        .map(|(base, _)| PlacedObject::runtime(base.clone(), base.clone(), [0.0; 3], 0.0, 1))
        .collect();
    [false, true]
        .map(|dropped| collision_batch(shared, items.iter(), TerrainCollision::Absent, dropped))
}

/// The collision batch a full-detail load of `placements` assembles, except that a reference with
/// a leveled link stands for nothing: its roll differs per load (see `item_base_batches`).
fn collision_batch<'a>(
    shared: &WorkerShared,
    placements: impl Iterator<Item = &'a PlacedObject>,
    terrain: TerrainCollision,
    dropped: bool,
) -> CellColliderBatch {
    let mut collision = CollisionPlacements::default();
    let mut weapon_draws = HashMap::new();
    let mut expanded_weapon_refs = HashSet::new();
    for obj in placements {
        if obj.initially_hidden || obj.is_in_precombined {
            continue;
        }
        let effective = shared.placeholders.at_reduced_detail(obj);
        match resolve_ref_model(obj, &effective, false, shared) {
            Some(RefModel::Weapon { weapon, info, .. }) => {
                expand_weapon_refr(
                    obj,
                    weapon,
                    info,
                    shared,
                    &mut WeaponSinks {
                        placements_by_path: &mut collision.plain,
                        groups_by_key: &mut weapon_draws,
                        expanded_refs: &mut expanded_weapon_refs,
                    },
                );
            }
            Some(RefModel::Mesh(mesh)) if !mesh.is_marker => {
                let item = mesh.info.pickable && obj.form_key.is_some();
                collision.add_ref(obj, &mesh.mesh_path, refr_world(obj), item);
            }
            Some(RefModel::Mesh(_)) | None => {}
        }
    }
    CellColliderBatch {
        terrain,
        objects: collision.into_groups(shared, dropped).objects,
    }
}

#[cfg(test)]
pub(crate) mod test_install;

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use super::test_install::{PLAYER_LAYERS, TestInstall};
    use super::*;
    use crate::rendering::world_streamer::{
        CellRequest, DroppedItemSpec, RuntimeObjectRequest, process_request, runtime_object_payload,
    };

    const WORLDSPACE: &str = "000001:T.esm";
    const CAN: &str = "000200:T.esm";
    const WRENCH: &str = "000201:T.esm";
    const INTERIOR: &str = "000012:T.esm";

    /// One exterior cell with terrain, a worldspace persistent rock folded into it and an
    /// interior. Rocks sit at four scales; the can is a placed item; the bottle is dynamic; a
    /// leveled reference rolls the wrench, which is placed nowhere else.
    const INSTALL: &str = r#"
        INSERT INTO worldspaces (form_key, editor_id) VALUES ('000001:T.esm', 'TestWorld');
        INSERT INTO cells (form_key, worldspace, grid_x, grid_y) VALUES
            ('000010:T.esm', '000001:T.esm', 0, 0);
        INSERT INTO cells (form_key, worldspace, is_worldspace_persistent_cell) VALUES
            ('000011:T.esm', '000001:T.esm', 1);
        INSERT INTO cells (form_key, editor_id, is_interior) VALUES
            ('000012:T.esm', 'TestInterior', 1);
        INSERT INTO landscapes (form_key, cell, vertex_height_map) VALUES
            ('000013:T.esm', '000010:T.esm', zeroblob(1093));
        INSERT INTO statics (form_key, model_path) VALUES
            ('000100:T.esm', 'rock.nif'), ('000101:T.esm', 'bottle.nif');
        INSERT INTO items (form_key, item_type, name, model_path, is_marker) VALUES
            ('000200:T.esm', 'MISC', 'Tin Can', 'can.nif', 0),
            ('000201:T.esm', 'MISC', 'Wrench', 'wrench.nif', 0);
        INSERT INTO leveled_items (form_key, chance_none, flags, entries) VALUES
            ('000300:T.esm', 0, '0', '[{"ref":"000201:T.esm","level":1,"count":1}]');
        INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type,
                position_x, position_y, position_z, rotation_x, rotation_y, rotation_z,
                scale, is_persistent, leveled_item) VALUES
            ('000400:T.esm', '000010:T.esm', '000100:T.esm', 'PlacedObject', 100, 100, 0, 0, 0, 0, 1.0, 0, NULL),
            ('000401:T.esm', '000010:T.esm', '000100:T.esm', 'PlacedObject', 200, 200, 0, 0, 0, 0, 2.0, 0, NULL),
            ('000402:T.esm', '000010:T.esm', '000200:T.esm', 'PlacedObject', 300, 300, 0, 0, 0, 0, 1.0, 0, NULL),
            ('000403:T.esm', '000010:T.esm', '000101:T.esm', 'PlacedObject', 400, 400, 0, 0, 0, 0, 1.0, 0, NULL),
            ('000404:T.esm', '000010:T.esm', '000200:T.esm', 'PlacedObject', 500, 500, 0, 0, 0, 0, 1.0, 0, '000300:T.esm'),
            ('000405:T.esm', '000011:T.esm', '000100:T.esm', 'PlacedObject', 600, 600, 0, 0, 0, 0, 4.0, 1, NULL),
            ('000406:T.esm', '000012:T.esm', '000100:T.esm', 'PlacedObject', 0, 0, 0, 0, 0, 0, 3.0, 0, NULL);
    "#;
    const COLLISION_MODELS: [(&str, bool); 4] = [
        ("rock.nif", false),
        ("bottle.nif", true),
        ("can.nif", false),
        ("wrench.nif", false),
    ];
    /// The terrain; the rock at four scales; the bottle; the can and the wrench each static
    /// (placed) and dynamic (dropped).
    const DISTINCT_BLOBS: u64 = 10;

    fn install() -> TestInstall {
        TestInstall::new(&format!("{INSTALL}{PLAYER_LAYERS}"), &COLLISION_MODELS)
    }

    fn streamer(install: &TestInstall) -> WorldStreamer {
        headless_streamer(
            &install.db_path(),
            install.asset_root(),
            &install.settings(),
        )
        .unwrap()
    }

    fn prebaked(install: &TestInstall) -> BlobStats {
        prebake(&streamer(install).worker_shared, &install.db_path(), |_| {
            Ok(())
        })
        .unwrap()
    }

    fn load_cells(install: &TestInstall, shared: &WorkerShared) {
        let db = DbClient::new(&install.db_path()).unwrap();
        let requests = [
            CellRequest::Full {
                gx: 0,
                gy: 0,
                worldspace: WORLDSPACE.to_owned(),
                epoch: 0,
            },
            CellRequest::Interior {
                cell_form_key: INTERIOR.to_owned(),
                grid: (0, 0),
                epoch: 0,
            },
        ];
        for request in &requests {
            drop(process_request(request, &db, shared));
        }
    }

    fn drop_item(shared: &WorkerShared, base: &str) {
        let request = RuntimeObjectRequest {
            spec: DroppedItemSpec {
                base: base.to_owned(),
                count: 1,
                position: Vec3::ZERO,
                yaw: 0.0,
            },
            ref_key: "FF0001:T.esm".to_owned(),
            grid: (0, 0),
            residency: 0,
            epoch: 0,
        };
        drop(runtime_object_payload(&request, shared));
    }

    #[test]
    fn a_cold_prebake_builds_every_distinct_blob_once() {
        let install = install();
        let stats = prebaked(&install);
        assert_eq!((stats.built, stats.reused), (DISTINCT_BLOBS, 0));
        assert_eq!(install.blob_count() as u64, DISTINCT_BLOBS);
        assert!(stats.bytes_written > 0);
    }

    #[test]
    fn after_a_prebake_loading_every_cell_builds_no_blob() {
        let install = install();
        prebaked(&install);
        let streamer = streamer(&install);
        load_cells(&install, &streamer.worker_shared);
        let stats = streamer.worker_shared.bake_cache.stats();
        assert_eq!((stats.built, stats.reused), (0, DISTINCT_BLOBS - 2));
    }

    #[test]
    fn after_a_prebake_dropping_an_item_builds_no_blob() {
        let install = install();
        prebaked(&install);
        for item in [CAN, WRENCH] {
            let streamer = streamer(&install);
            drop_item(&streamer.worker_shared, item);
            let stats = streamer.worker_shared.bake_cache.stats();
            assert_eq!((stats.built, stats.reused), (0, 1), "{item}");
        }
    }

    #[test]
    fn a_second_prebake_reuses_every_blob() {
        let install = install();
        prebaked(&install);
        let again = prebaked(&install);
        assert_eq!((again.built, again.reused), (0, DISTINCT_BLOBS));
        assert_eq!(again.bytes_written, 0);
    }

    #[test]
    fn progress_counts_every_cell_and_the_item_bases_in_order() {
        let install = install();
        let heard = Mutex::new(Vec::new());
        prebake(
            &streamer(&install).worker_shared,
            &install.db_path(),
            |progress| {
                heard.lock().unwrap().push(progress);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            heard.into_inner().unwrap(),
            [
                PrebakeProgress::Total(3),
                PrebakeProgress::Completed(1),
                PrebakeProgress::Completed(2),
                PrebakeProgress::Completed(3),
            ]
        );
    }

    #[test]
    fn a_failing_report_stops_the_bake_with_its_error() {
        let install = install();
        let error = prebake(
            &streamer(&install).worker_shared,
            &install.db_path(),
            |_| Err(anyhow::anyhow!("the installer went away")),
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "the installer went away");
        assert_eq!(install.blob_count(), 0);
    }

    #[test]
    fn hidden_marker_and_precombined_references_bake_nothing() {
        let install = TestInstall::new(
            &format!(
                "{PLAYER_LAYERS}
                INSERT INTO cells (form_key, is_interior) VALUES ('000012:T.esm', 1);
                INSERT INTO statics (form_key, model_path, is_marker) VALUES
                    ('000100:T.esm', 'rock.nif', 0), ('000102:T.esm', 'marker.nif', 1);
                INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type,
                        position_x, position_y, position_z, rotation_x, rotation_y, rotation_z,
                        scale, initially_hidden, is_in_precombined) VALUES
                    ('000400:T.esm', '000012:T.esm', '000100:T.esm', 'PlacedObject', 0, 0, 0, 0, 0, 0, 1.0, 1, 0),
                    ('000401:T.esm', '000012:T.esm', '000100:T.esm', 'PlacedObject', 0, 0, 0, 0, 0, 0, 2.0, 0, 1),
                    ('000402:T.esm', '000012:T.esm', '000102:T.esm', 'PlacedObject', 0, 0, 0, 0, 0, 0, 1.0, 0, 0);"
            ),
            &[("rock.nif", false), ("marker.nif", false)],
        );
        let stats = prebaked(&install);
        assert_eq!((stats.built, stats.reused), (0, 0));
        assert_eq!(install.blob_count(), 0);
    }

    mod real_install {
        use std::path::Path;

        use super::*;
        use crate::assets::db::test_support::installed_database_path;
        use crate::assets::{AssetRootEnv, resolve_asset_root};
        use crate::bethesda_space;
        use crate::game_flow::spawn_locations::{SpawnPlace, resolve_spawn_locations};

        /// The start ring's half side, as the streamer loads it.
        const RING_RADIUS: i32 = 8;

        #[test]
        #[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR); bakes its whole physics cache"]
        fn after_a_prebake_the_start_ring_and_three_interiors_build_no_blob() {
            let asset_root = resolve_asset_root(
                &AssetRootEnv::from_process(),
                Path::new(env!("CARGO_MANIFEST_DIR")),
            )
            .expect("set OPENFO4_INSTALL_DIR to a converted installation");
            let asset_root = asset_root.to_str().unwrap();
            let db_path = installed_database_path();
            let settings = GameSettings::load(Path::new(asset_root)).unwrap();
            let streamer = headless_streamer(&db_path, asset_root, &settings).unwrap();
            let shared = &streamer.worker_shared;
            prebake(shared, &db_path, |_| Ok(())).unwrap();

            let db = DbClient::new(&db_path).unwrap();
            let locations = resolve_spawn_locations(&db).unwrap();
            let sanctuary = locations
                .iter()
                .find(|location| location.name == "SANCTUARY HILLS")
                .unwrap();
            let [x, y, z] = sanctuary.position.map(|c| c as f32);
            let (cx, cy) =
                WorldStreamer::camera_to_grid(bethesda_space::position_to_engine(x, y, z));
            for gx in cx - RING_RADIUS..=cx + RING_RADIUS {
                for gy in cy - RING_RADIUS..=cy + RING_RADIUS {
                    let request = CellRequest::Full {
                        gx,
                        gy,
                        worldspace: COMMONWEALTH.to_owned(),
                        epoch: 0,
                    };
                    drop(process_request(&request, &db, shared));
                }
            }
            let museum = locations.iter().find_map(|location| match &location.place {
                SpawnPlace::Interior { cell_form_key } => Some(cell_form_key.clone()),
                SpawnPlace::Exterior { .. } => None,
            });
            let interiors = museum.into_iter().chain(
                db.get_interior_cells()
                    .unwrap()
                    .into_iter()
                    .filter_map(|cell| cell.form_key)
                    .take(2),
            );
            for cell_form_key in interiors {
                let request = CellRequest::Interior {
                    cell_form_key,
                    grid: (0, 0),
                    epoch: 0,
                };
                drop(process_request(&request, &db, shared));
            }
            let stats = shared.bake_cache.stats();
            assert_eq!(stats.built, 0, "{} blobs reused", stats.reused);
            assert!(stats.reused > 0);
        }
    }
}
