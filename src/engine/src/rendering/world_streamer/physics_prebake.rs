//! The offline physics cache bake: puts on disk every collider blob the full-detail cell loads of
//! an install build, so the game finds them warm. Cells are walked with the streaming worker's own
//! reference filter and collision grouping, so the blob keys match.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::Context;
use rayon::prelude::*;

use super::cell_collision::{CollisionPlacements, mesh_ref_collision};
use super::ref_model::{RefModel, Rolls, walk_refs};
use super::weapons::WeaponSinks;
use super::{
    WorkerShared, expand_weapon_refr, joint_fingerprint, load_collision_shapes,
    ragdoll_sidecar_path, refr_world, try_worldspace_persistents,
};
use crate::anim::object_graph::model_index::GraphModels;
use crate::assets::db::DbClient;
use crate::assets::db::placed_objects::PlacedObject;
use crate::assets::types::grass_placement::GrassSettings;
use crate::rendering::texture_streaming::policy::ResidencyPolicy;
use crate::sim::bake::BlobStats;
use crate::sim::collision::ObjectColliderGroup;

/// How far a bake has come, in work units: one per cell plus one for the item bases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrebakeProgress {
    Total(u64),
    Completed(u64),
}

/// Bakes the collider blobs of every exterior cell of every worldspace, every interior cell and
/// every pick-upable item base of the install whose database is `db_path`. Blobs already on disk
/// are trusted, not decoded. `report` hears the total first, then each completed unit in order;
/// its error stops the bake, as does any query or blob that fails.
pub(crate) fn prebake_install(
    db_path: &str,
    asset_root: &str,
    grass: GrassSettings,
    report: impl Fn(PrebakeProgress) -> anyhow::Result<()> + Sync,
) -> anyhow::Result<BlobStats> {
    let db = DbClient::new(db_path).context("the database could not be opened")?;
    let mut shared = headless_workers(&db, asset_root, grass)?;
    shared.bake_cache.trust_existing_blobs();
    prebake(&shared, &db, report)
}

/// The cell workers' lookups and caches, for work that never streams cells to a renderer. Unlike
/// the game, it does not run on with a part of the install it could not read.
pub(super) fn headless_workers(
    db: &DbClient,
    asset_root: &str,
    grass: GrassSettings,
) -> anyhow::Result<WorkerShared> {
    let (shared, fallbacks) = WorkerShared::load(
        db,
        asset_root,
        Arc::default(),
        ResidencyPolicy {
            global_skip: 0,
            max_anisotropy: 1,
        },
        grass,
        Arc::default(),
        Arc::default(),
        GraphModels::NoObjectGraphs,
    )
    .context("the cell lookups could not be loaded")?;
    fallbacks.into_result()?;
    Ok(shared)
}

fn prebake(
    shared: &WorkerShared,
    db: &DbClient,
    report: impl Fn(PrebakeProgress) -> anyhow::Result<()> + Sync,
) -> anyhow::Result<BlobStats> {
    let units = work_units(db)?;
    report(PrebakeProgress::Total(units.len() as u64))?;
    let pool = rayon::ThreadPoolBuilder::new()
        .thread_name(|index| format!("physics_prebake_{index}"))
        .build()
        .context("the bake threads could not be started")?;
    let baker = Baker {
        shared,
        connections: Connections::open(db, pool.current_num_threads())?,
        claimed: Mutex::new(HashSet::new()),
        joint_fingerprints: Mutex::new(HashMap::new()),
    };
    let completed = Mutex::new(0u64);
    pool.install(|| {
        units.par_iter().try_for_each(|unit| {
            baker
                .bake(unit)
                .with_context(|| format!("the physics cache of {unit} could not be baked"))?;
            let mut done = locked(&completed);
            *done += 1;
            report(PrebakeProgress::Completed(*done))
        })
    })?;
    shared.bake_cache.flush_sidecar_index();
    Ok(shared.bake_cache.stats())
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One read-only database connection per bake thread: `DbClient` is not `Sync`.
struct Connections(Vec<Mutex<DbClient>>);

impl Connections {
    fn open(db: &DbClient, threads: usize) -> anyhow::Result<Self> {
        (0..threads.max(1))
            .map(|_| db.try_clone().map(Mutex::new))
            .collect::<anyhow::Result<_>>()
            .map(Self)
            .context("a database connection could not be opened")
    }

    /// Runs `query` on the calling bake thread's connection. The connection is held only for the
    /// query: a thread waiting on nested parallel work may take up another unit meanwhile.
    fn query<R>(&self, query: impl FnOnce(&DbClient) -> R) -> R {
        let connection = rayon::current_thread_index()
            .and_then(|index| self.0.get(index))
            .unwrap_or(&self.0[0]);
        query(&locked(connection))
    }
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

impl fmt::Display for WorkUnit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exterior {
                worldspace,
                grid: (gx, gy),
                cell_form_key,
            } => write!(
                f,
                "cell {cell_form_key} at ({gx}, {gy}) of worldspace {worldspace}"
            ),
            Self::Interior { cell_form_key } => write!(f, "interior cell {cell_form_key}"),
            Self::ItemBases => f.write_str("the item bases"),
        }
    }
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
            tracing::warn!("physics cache: a worldspace row has no form key; skipped");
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
                (form_key, ..) => tracing::warn!(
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
    units.extend(interiors.into_iter().filter_map(|cell| {
        let Some(cell_form_key) = cell.form_key else {
            tracing::warn!("physics cache: an interior cell has no form key; skipped");
            return None;
        };
        Some(WorkUnit::Interior { cell_form_key })
    }));
    Ok(units)
}

/// Builds each blob once across all bake threads.
struct Baker<'a> {
    shared: &'a WorkerShared,
    connections: Connections,
    /// The (mesh path, scale bits, dynamic) sources some batch already ensures.
    claimed: Mutex<HashSet<(String, u32, bool)>>,
    /// Per mesh path, memoized: the parsed model behind it may leave the mesh cache between two
    /// scales of the mesh.
    joint_fingerprints: Mutex<HashMap<String, Option<u64>>>,
}

impl Baker<'_> {
    fn bake(&self, unit: &WorkUnit) -> anyhow::Result<()> {
        match unit {
            WorkUnit::Exterior {
                worldspace,
                grid,
                cell_form_key,
            } => self.ensure(self.exterior_groups(worldspace, *grid, cell_form_key)?),
            WorkUnit::Interior { cell_form_key } => {
                let placed = self.placed_objects(cell_form_key)?;
                self.ensure(collision_groups(self.shared, placed.iter(), false))
            }
            WorkUnit::ItemBases => item_base_groups(self.shared)
                .into_iter()
                .try_for_each(|groups| self.ensure(groups)),
        }
    }

    fn exterior_groups(
        &self,
        worldspace: &str,
        (gx, gy): (i32, i32),
        cell_form_key: &str,
    ) -> anyhow::Result<Vec<ObjectColliderGroup>> {
        let placed = self.placed_objects(cell_form_key)?;
        let persistents = self
            .connections
            .query(|db| try_worldspace_persistents(db, self.shared, worldspace))
            .context("the worldspace's persistent references could not be loaded")?;
        let persistent = persistents.get(&(gx, gy)).map_or(&[][..], Vec::as_slice);
        Ok(collision_groups(
            self.shared,
            placed.iter().chain(persistent),
            false,
        ))
    }

    fn placed_objects(&self, cell_form_key: &str) -> anyhow::Result<Vec<PlacedObject>> {
        self.connections
            .query(|db| db.get_placed_objects(cell_form_key))
            .context("its placed objects could not be loaded")
    }

    fn ensure(&self, mut objects: Vec<ObjectColliderGroup>) -> anyhow::Result<()> {
        self.claim_unbaked(&mut objects);
        Ok(self.shared.bake_cache.ensure_cell_blobs(
            &objects,
            |path| load_collision_shapes(self.shared, path),
            |path| self.joint_fingerprint(path),
            |path| ragdoll_sidecar_path(&self.shared.asset_root, path),
        )?)
    }

    /// Keeps one placement per (path, scale, dynamic) source no earlier batch claimed. Every
    /// group of one path in a batch has the same `dynamic` (the mesh's, or a drop's), which is
    /// what the bake keys the path's blobs by.
    fn claim_unbaked(&self, objects: &mut Vec<ObjectColliderGroup>) {
        let mut claimed = locked(&self.claimed);
        for group in objects.iter_mut() {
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

/// Every pick-upable item base once at scale 1, placed and dropped: what the player drops, which
/// no cell walk can foresee.
fn item_base_groups(shared: &WorkerShared) -> [Vec<ObjectColliderGroup>; 2] {
    let items: Vec<PlacedObject> = shared
        .base_object_lookup
        .iter()
        .filter(|(_, info)| info.pickable)
        .map(|(base, _)| PlacedObject::runtime(base.clone(), base.clone(), [0.0; 3], 0.0, 1))
        .collect();
    [false, true].map(|dropped| collision_groups(shared, items.iter(), dropped))
}

/// The object collider groups of every full-detail load of `placements`: a reference with a
/// leveled link collides as each item its list can roll, at the reference's scale. Terrain is not
/// baked into blobs (the heightfield is built at load), so only the object groups are returned.
fn collision_groups<'a>(
    shared: &WorkerShared,
    placements: impl Iterator<Item = &'a PlacedObject>,
    dropped: bool,
) -> Vec<ObjectColliderGroup> {
    let mut collision = CollisionPlacements::default();
    let rolls = if dropped {
        Rolls::Unrolled
    } else {
        Rolls::Every
    };
    let overlay = shared.scripts.overlay.snapshot();
    for (obj, model) in walk_refs(placements, false, rolls, shared, overlay, |_| {}) {
        add_ref_collision(shared, &mut collision, obj, model);
    }
    collision.into_groups(shared, dropped).objects
}

fn add_ref_collision(
    shared: &WorkerShared,
    collision: &mut CollisionPlacements,
    obj: &PlacedObject,
    model: RefModel<'_>,
) {
    match model {
        RefModel::Weapon { weapon, info, .. } => {
            // A fresh claim per roll: every weapon a linked reference can roll is expanded.
            expand_weapon_refr(
                obj,
                weapon,
                info,
                shared,
                &mut WeaponSinks {
                    placements_by_path: &mut collision.plain,
                    groups_by_key: &mut HashMap::new(),
                    expanded_refs: &mut HashSet::new(),
                },
            );
        }
        RefModel::Mesh(mesh) => {
            if let Some(role) = mesh_ref_collision(obj, mesh.is_marker, mesh.info) {
                collision.add_ref(obj, &mesh.mesh_path, refr_world(obj), role);
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod test_install;

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use glam::Vec3;

    use super::test_install::{PLAYER_LAYERS, TestInstall};
    use super::*;
    use crate::assets::layout::{behavior_graph_index_path, collision_manifest_path};
    use crate::assets::types::glb_key::glb_key;
    use crate::rendering::world_streamer::{
        CellRequest, DroppedItemSpec, RuntimeObjectRequest, process_request, runtime_object_payload,
    };
    use crate::sim::bake::physics_cache_dir;

    const WORLDSPACE: &str = "000001:T.esm";
    const CELL: &str = "000010:T.esm";
    const INTERIOR: &str = "000012:T.esm";
    const CAN: &str = "000200:T.esm";
    const WRENCH: &str = "000201:T.esm";
    const GUN: &str = "000202:T.esm";

    /// One exterior cell, a worldspace persistent rock folded into it and an
    /// interior. Rocks sit at four scales; the can is a placed item; the bottle is dynamic; a
    /// leveled reference at scale 2 rolls the wrench or the gun, neither placed anywhere else.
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
            ('000201:T.esm', 'MISC', 'Wrench', 'wrench.nif', 0),
            ('000202:T.esm', 'WEAP', 'Pistol', 'gun.nif', 0);
        INSERT INTO weapons (form_key) VALUES ('000202:T.esm');
        INSERT INTO leveled_items (form_key, chance_none, flags, entries) VALUES
            ('000300:T.esm', 0, '0', '[{"ref":"000201:T.esm","level":1,"count":1},{"ref":"000202:T.esm","level":1,"count":1}]');
        INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type,
                position_x, position_y, position_z, rotation_x, rotation_y, rotation_z,
                scale, is_persistent, leveled_item) VALUES
            ('000400:T.esm', '000010:T.esm', '000100:T.esm', 'PlacedObject', 100, 100, 0, 0, 0, 0, 1.0, 0, NULL),
            ('000401:T.esm', '000010:T.esm', '000100:T.esm', 'PlacedObject', 200, 200, 0, 0, 0, 0, 2.0, 0, NULL),
            ('000402:T.esm', '000010:T.esm', '000200:T.esm', 'PlacedObject', 300, 300, 0, 0, 0, 0, 1.0, 0, NULL),
            ('000403:T.esm', '000010:T.esm', '000101:T.esm', 'PlacedObject', 400, 400, 0, 0, 0, 0, 1.0, 0, NULL),
            ('000404:T.esm', '000010:T.esm', '000200:T.esm', 'PlacedObject', 500, 500, 0, 0, 0, 0, 2.0, 0, '000300:T.esm'),
            ('000405:T.esm', '000011:T.esm', '000100:T.esm', 'PlacedObject', 600, 600, 0, 0, 0, 0, 4.0, 1, NULL),
            ('000406:T.esm', '000012:T.esm', '000100:T.esm', 'PlacedObject', 0, 0, 0, 0, 0, 0, 3.0, 0, NULL);
    "#;
    const COLLISION_MODELS: [(&str, bool); 5] = [
        ("rock.nif", false),
        ("bottle.nif", true),
        ("can.nif", false),
        ("wrench.nif", false),
        ("gun.nif", false),
    ];
    /// The rock at four scales, the bottle, the can placed and dropped, and the
    /// wrench and the gun each rolled at scale 2 and placed and dropped at scale 1.
    const DISTINCT_BLOBS: u64 = 13;
    /// What loading the exterior and the interior reads: the four rocks, the bottle, the can and
    /// the one roll.
    const CELL_LOAD_BLOBS: u64 = 7;

    fn install_with(statements: &str) -> TestInstall {
        let install = TestInstall::new(
            &format!("{INSTALL}{PLAYER_LAYERS}{statements}"),
            &COLLISION_MODELS,
        );
        install.add_weapon_model("gun.nif");
        install
    }

    fn install() -> TestInstall {
        install_with("")
    }

    fn prebaked(install: &TestInstall) -> anyhow::Result<BlobStats> {
        prebake_install(
            &install.db_path(),
            install.asset_root(),
            install.settings().grass_placement,
            |_| Ok(()),
        )
    }

    /// The game's cell workers, with an empty in-memory collider tier.
    fn game_workers(install: &TestInstall) -> WorkerShared {
        let db = DbClient::new(&install.db_path()).unwrap();
        headless_workers(
            &db,
            install.asset_root(),
            install.settings().grass_placement,
        )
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
        let stats = prebaked(&install).unwrap();
        assert_eq!((stats.built, stats.reused), (DISTINCT_BLOBS, 0));
        assert_eq!(install.blob_count() as u64, DISTINCT_BLOBS);
        assert!(stats.bytes_written > 0);
    }

    #[test]
    fn after_a_prebake_loading_every_cell_builds_no_blob() {
        let install = install();
        prebaked(&install).unwrap();
        let shared = game_workers(&install);
        load_cells(&install, &shared);
        let stats = shared.bake_cache.stats();
        assert_eq!((stats.built, stats.reused), (0, CELL_LOAD_BLOBS));
    }

    #[test]
    fn after_a_prebake_dropping_an_item_builds_no_blob() {
        let install = install();
        prebaked(&install).unwrap();
        for item in [CAN, WRENCH, GUN] {
            let shared = game_workers(&install);
            drop_item(&shared, item);
            let stats = shared.bake_cache.stats();
            assert_eq!((stats.built, stats.reused), (0, 1), "{item}");
        }
    }

    /// Every file of the install's physics cache, by name.
    fn cache_files(install: &TestInstall) -> BTreeMap<String, Vec<u8>> {
        std::fs::read_dir(physics_cache_dir(install.asset_root()))
            .unwrap()
            .map(|entry| {
                let path = entry.unwrap().path();
                (
                    path.file_name().unwrap().to_string_lossy().into_owned(),
                    std::fs::read(&path).unwrap(),
                )
            })
            .collect()
    }

    /// The bake of `install` by workers that were given `graph_models`: the seam the bake itself
    /// never offers, so a test can hand it the index the game would load.
    fn baked_with_graph_models(
        install: &TestInstall,
        graph_models: GraphModels,
    ) -> anyhow::Result<BlobStats> {
        let db = DbClient::new(&install.db_path())?;
        let (mut shared, fallbacks) = WorkerShared::load(
            &db,
            install.asset_root(),
            Arc::default(),
            ResidencyPolicy {
                global_skip: 0,
                max_anisotropy: 1,
            },
            install.settings().grass_placement,
            Arc::default(),
            Arc::default(),
            graph_models,
        )?;
        fallbacks.into_result()?;
        shared.bake_cache.trust_existing_blobs();
        prebake(&shared, &db, |_| Ok(()))
    }

    #[test]
    fn the_cache_is_the_same_whether_the_workers_hold_an_index_naming_a_baked_model_or_none() {
        let install = install();
        std::fs::write(
            behavior_graph_index_path(install.asset_root()),
            r#"{"version":1,"models":{"rock.nif":["genericbehaviors/stagescycle/stagescycle.hkx"]}}"#,
        )
        .unwrap();
        let index = GraphModels::of_install(install.asset_root());
        assert_eq!(
            index.engaged_project(&glb_key("rock.nif")),
            Some("genericbehaviors/stagescycle/stagescycle.hkx"),
            "the index names the rock the cell places"
        );

        baked_with_graph_models(&install, GraphModels::NoObjectGraphs).unwrap();
        let without_graphs = cache_files(&install);
        assert!(!without_graphs.is_empty());
        std::fs::remove_dir_all(physics_cache_dir(install.asset_root())).unwrap();
        baked_with_graph_models(&install, index).unwrap();

        assert_eq!(without_graphs, cache_files(&install));
    }

    #[test]
    fn a_second_prebake_reuses_every_blob() {
        let install = install();
        prebaked(&install).unwrap();
        let again = prebaked(&install).unwrap();
        assert_eq!((again.built, again.reused), (0, DISTINCT_BLOBS));
        assert_eq!(again.bytes_written, 0);
    }

    #[test]
    fn progress_counts_every_cell_and_the_item_bases_in_order() {
        let install = install();
        let heard = Mutex::new(Vec::new());
        prebake_install(
            &install.db_path(),
            install.asset_root(),
            install.settings().grass_placement,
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
        let error = prebake_install(
            &install.db_path(),
            install.asset_root(),
            install.settings().grass_placement,
            |_| Err(anyhow::anyhow!("the installer went away")),
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "the installer went away");
        assert_eq!(install.blob_count(), 0);
    }

    #[test]
    fn a_cell_whose_objects_cannot_be_read_fails_the_bake_naming_the_cell() {
        let install = install_with(
            "UPDATE placed_objects SET position_x = 'not a number' WHERE form_key = '000400:T.esm';",
        );
        let error = format!("{:#}", prebaked(&install).unwrap_err());
        assert!(error.contains(CELL), "{error}");
        assert!(error.contains("placed objects"), "{error}");
    }

    #[test]
    fn unreadable_persistent_references_fail_the_bake_naming_the_cell() {
        let install = install_with(
            "UPDATE placed_objects SET position_x = 'not a number' WHERE form_key = '000405:T.esm';",
        );
        let error = format!("{:#}", prebaked(&install).unwrap_err());
        assert!(error.contains(CELL), "{error}");
        assert!(error.contains("persistent references"), "{error}");
    }

    #[test]
    fn unlistable_worldspaces_fail_the_bake() {
        let install = install_with("INSERT INTO worldspaces (form_key) VALUES (x'00ff');");
        let error = format!("{:#}", prebaked(&install).unwrap_err());
        assert!(error.contains("worldspaces could not be listed"), "{error}");
    }

    #[test]
    fn a_physics_cache_that_cannot_be_created_fails_the_bake() {
        let install = install();
        std::fs::write(
            install.install_root().join("cache"),
            b"a file, not a folder",
        )
        .unwrap();
        let error = format!("{:#}", prebaked(&install).unwrap_err());
        assert!(error.contains("physics cache has no directory"), "{error}");
    }

    #[test]
    fn an_unreadable_collision_layer_table_fails_the_bake() {
        let install = install_with("UPDATE collision_layers SET collides_with = 'not json';");
        let error = format!("{:#}", prebaked(&install).unwrap_err());
        assert!(error.contains("the collision layers"), "{error}");
    }

    #[test]
    fn an_unreadable_material_swap_table_fails_the_bake() {
        let install = install_with("DROP TABLE base_material_swaps;");
        let error = format!("{:#}", prebaked(&install).unwrap_err());
        assert!(error.contains("the base material swaps"), "{error}");
    }

    #[test]
    fn an_unreadable_collision_manifest_fails_the_bake() {
        let install = install();
        std::fs::write(
            collision_manifest_path(install.asset_root()),
            b"{ truncated",
        )
        .unwrap();
        let error = format!("{:#}", prebaked(&install).unwrap_err());
        assert!(error.contains("collision manifest"), "{error}");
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
        let stats = prebaked(&install).unwrap();
        assert_eq!((stats.built, stats.reused), (0, 0));
        assert_eq!(install.blob_count(), 0);
    }

    mod real_install {
        use std::path::Path;

        use super::*;
        use crate::assets::db::test_support::installed_database_path;
        use crate::assets::{AssetRootEnv, resolve_asset_root};
        use crate::bethesda_space;
        use crate::game_flow::spawn_locations::{
            COMMONWEALTH, SpawnPlace, resolve_spawn_locations,
        };
        use crate::rendering::game_settings::GameSettings;
        use crate::rendering::world_streamer::WorldStreamer;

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
            let grass = GameSettings::load(Path::new(asset_root))
                .unwrap()
                .grass_placement;
            prebake_install(&db_path, asset_root, grass, |_| Ok(())).unwrap();

            let db = DbClient::new(&db_path).unwrap();
            let shared = headless_workers(&db, asset_root, grass).unwrap();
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
                    drop(process_request(&request, &db, &shared));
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
                drop(process_request(&request, &db, &shared));
            }
            let stats = shared.bake_cache.stats();
            assert_eq!(stats.built, 0, "{} blobs reused", stats.reused);
            assert!(stats.reused > 0);
        }
    }

    /// A script disables a reference after the cell worker read the enable state and before it
    /// draws the cell: the cell is drawn with what the scripts were told it builds.
    #[test]
    fn a_cell_draws_what_its_script_data_says_it_built_when_the_enable_state_changes_meanwhile() {
        use crate::rendering::world_streamer::{CellLoadResult, assemble_cell_payload};
        const ROCK: &str = "000406:T.esm";
        let install = install();
        let shared = game_workers(&install);
        let db = DbClient::new(&install.db_path()).unwrap();
        let placed = db.get_placed_objects(INTERIOR).unwrap();
        let mut result = CellLoadResult::empty((0, 0), 0);
        result.scripts = shared.scripts.cell(&db, placed.iter());
        shared.scripts.overlay.set_all(&[(ROCK.to_owned(), false)]);

        assemble_cell_payload(
            &mut result,
            placed.iter(),
            placed.len(),
            crate::sim::collision::TerrainCollision::Absent,
            false,
            false,
            &shared,
        );

        let scripts = result
            .scripts
            .as_ref()
            .expect("the test install has script tables");
        let built: Vec<&str> = scripts
            .placements
            .iter()
            .filter(|placement| scripts.built(placement))
            .map(|placement| placement.key.as_str())
            .collect();
        let drawn: Vec<&str> = result
            .colliders
            .iter()
            .flat_map(|batch| &batch.objects)
            .flat_map(|group| &group.placements)
            .filter_map(|placement| placement.ref_key.as_deref())
            .collect();
        assert_eq!(built, [ROCK]);
        assert_eq!(drawn, built);
    }
}
