//! All rapier state lives here. Nothing outside `sim` may touch these types.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use glam::Vec3;
use rapier3d::prelude::*;

use self::pass_sleep_state::PassSleepState;
use super::bake::{BakedCellColliders, CachedShape, RagdollBake, ShapeKey};
use super::carry::{ReleaseReason, THROW_MAX_SPEED};
use super::collider_user_data::{
    ColliderTag, REF_BITS, pack_grid, pack_path, pack_ref, unpack_path, unpack_ref,
};
use super::collision::{CellColliderBatch, ObjectColliderGroup, Placement, TerrainCollision};
use super::commands::KinematicPose;
use super::dynamic_body::{
    DYN_ANGULAR_DAMPING, DYN_LINEAR_DAMPING, DYN_SOFT_CCD_PREDICTION, GRAVITY_DYN, body_builder,
    clamp_linvel, density_for_mass, is_at_rest, sanitize_body, state_is_bounded, within_radius,
};
use super::kinematic::{BodyMotion, KinematicBodies};
use super::mirror::{KinematicMirror, scene_query_filter, static_scene_query_filter};
use super::ragdoll::{RagdollManager, RagdollPlacement, RagdollPoses, RagdollRejection};
use super::ragdoll_pose::authored_body_poses;
use super::ragdoll_tuning::RagdollSettings;
use super::solid_mass::solid_collider;
use super::sound_pose::{pose_is_sound, vec_is_sound};
use super::terrain_field::TerrainField;
use super::water_materials::{MaterialBuoyancy, WaterBodyProps};
use super::water_physics::{WaterBodyState, WaterPhysics, WaterQuery, WaterTarget};
use super::{
    CellGrid, DynamicPose, EntityId, FIXED_DT, RUNTIME_REF_PLUGIN, RayHit, refr_entity_id,
};
use crate::bethesda_space::ENGINE_UNITS_PER_METER;
use crate::footsteps::events::SurfaceMaterial;
use crate::utils::warn_once;

/// Max speed the player may leave on a body it drives: a shove, the carry servo or a throw. It
/// is the measured throw plateau, so the fastest throw and the push share one cap. A hard
/// impulse onto a light prop can impart enough velocity that, in a single 1/60 s step, the
/// prop travels farther than soft-CCD's prediction window — punching it clean
/// through a wall before any contact is generated. Capping the push at the
/// source keeps per-step motion (`PLAYER_DRIVEN_MAX_LINVEL * FIXED_DT` ≈ 2.5 u) inside
/// `DYN_SOFT_CCD_PREDICTION`, so soft-CCD reliably catches the prop instead.
const PLAYER_DRIVEN_MAX_LINVEL: f32 = THROW_MAX_SPEED;
const _: () = assert!(PLAYER_DRIVEN_MAX_LINVEL * FIXED_DT < DYN_SOFT_CCD_PREDICTION);
/// Fixed steps the world keeps stepping after the player mirror last moved
/// next to dynamic bodies: one for the kinematic body to reach its target, one
/// for the narrow phase to see the contact start there and wake the island.
const MIRROR_SETTLE_STEPS: u8 = 2;
/// How far around the mirror a dynamic body counts as "near" (engine units):
/// above the player's per-tick travel at sprint speed.
const MIRROR_NEAR_RANGE: f32 = 2.0;

/// How clutter entering the dynamic radius is activated
/// (`OPENFO4_PHYSICS_ACTIVATION`).
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
enum ActivationMode {
    /// Flip to `Dynamic` and wake: every new body is simulated until it
    /// settles on its own (about 2 s), so each cell crossing runs full world
    /// steps over the freshly activated clutter.
    Wake,
    /// Flip to `Dynamic` and let the body sleep right after its first contact
    /// update (vanilla Havok keeps placed clutter inactive until disturbed).
    /// The update runs in a zero-time pass while the body is awake (see
    /// [`PhysicsContext::settle_activated_bodies`]), so a body resting on its
    /// support sleeps without moving; one placed deep inside a neighbour is
    /// pushed out and simulates until it settles. A contact with an awake body
    /// or a player push wakes it through rapier's islands, so resting clutter
    /// costs no solver time.
    Sleep,
}

impl ActivationMode {
    const ENV_VAR: &'static str = "OPENFO4_PHYSICS_ACTIVATION";

    fn from_env() -> Self {
        match std::env::var(Self::ENV_VAR).as_deref() {
            Ok("wake") => Self::Wake,
            Ok("sleep") | Err(std::env::VarError::NotPresent) => Self::Sleep,
            Ok(other) => {
                tracing::warn!("{}={other:?} is not wake|sleep; using sleep", Self::ENV_VAR);
                Self::Sleep
            }
            Err(error) => {
                tracing::warn!("{} unreadable ({error}); using sleep", Self::ENV_VAR);
                Self::Sleep
            }
        }
    }
}

struct CacheEntry {
    /// Arc-shared with the worker's `ShapeBakeCache` (and any in-flight baked
    /// payloads): a shape resident in both caches costs its memory once.
    shapes: Arc<Vec<CachedShape>>,
    /// One count per placement using this entry; evicted at zero.
    refcount: usize,
}

/// A placed reference promoted to a rapier rigid body. Spawned `Fixed` by
/// `add_cell`, flipped `Dynamic`↔`Fixed` by the radius reconcile, despawned by
/// `remove_cell`. `prev/cur_pose` feed render interpolation.
struct DynBody {
    handle: RigidBodyHandle,
    /// Spawn cell — the radius test keys off this (not the live position), so a
    /// body that drifts a little stays owned by the cell that created it.
    grid: CellGrid,
    prev_pose: Pose,
    cur_pose: Pose,
    /// True while `Dynamic` (inside the radius); false while `Fixed` (frozen).
    active: bool,
    /// Whether the body has been `Dynamic` before. Only the first activation
    /// may force sleep: a body that already joined a rapier island must not be
    /// slept by hand (the island would stay awake around a sleeping body).
    ever_active: bool,
    /// Collision layer and materials from the collision manifest; `None` for a
    /// manifest written before water data existed.
    water_props: Option<Arc<WaterBodyProps>>,
    water: WaterBodyState,
    /// Built from the parts of an assembled weapon: further parts of the same
    /// REFR attach their colliders here instead of counting as a duplicate.
    compound: bool,
    /// A pick-upable item: stays `Fixed` whatever the radius, so it is never grabbable.
    pinned: bool,
}

/// Why objects could not be added to a cell.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AddObjectsError {
    #[error("cell {0:?} has no registered colliders")]
    CellNotRegistered(CellGrid),
}

/// How far the start of a scene ray moves along X, in engine units, at least; Z moves by
/// [`SCENE_RAY_SHIFT_Z_RATIO`] of it. The components differ so that a ray along a quad diagonal
/// does not stay on that diagonal.
const SCENE_RAY_SHIFT: f32 = 1.0e-3;
const SCENE_RAY_SHIFT_Z_RATIO: f32 = 0.6;
/// Far from the origin one engine unit step of an `f32` coordinate is larger than the shift, so
/// the shift is at least this many steps of the coordinate it moves.
const SCENE_RAY_SHIFT_MIN_ULPS: f32 = 4.0;
/// The signs the shift is tried with: a shift that moves a ray off the field, or into a removed
/// quad, is covered by the opposite one, and a corner of the field needs a mixed pair.
const SCENE_RAY_SHIFT_SIGNS: [(f32, f32); 4] = [(1.0, 1.0), (-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0)];

/// The size of the step from `coordinate` to the next `f32`.
fn ulp(coordinate: f32) -> f32 {
    let magnitude = coordinate.abs();
    magnitude.next_up() - magnitude
}

/// The four offsets a ray starting at `origin` is cast with: [`SCENE_RAY_SHIFT`] along X and its
/// ratio along Z with each sign pair, grown until both components move their coordinate by at
/// least [`SCENE_RAY_SHIFT_MIN_ULPS`] steps (the cells the game loads reach 4e4 units, where a
/// millimetre is below half a step and would leave the ray where it was), keeping the ratio.
fn scene_ray_shifts(origin: Vec3) -> [Vec3; 4] {
    let along_x = SCENE_RAY_SHIFT
        .max(SCENE_RAY_SHIFT_MIN_ULPS * ulp(origin.x))
        .max(SCENE_RAY_SHIFT_MIN_ULPS * ulp(origin.z) / SCENE_RAY_SHIFT_Z_RATIO);
    let along_z = along_x * SCENE_RAY_SHIFT_Z_RATIO;
    SCENE_RAY_SHIFT_SIGNS.map(|(sign_x, sign_z)| Vec3::new(sign_x * along_x, 0.0, sign_z * along_z))
}

/// The nearest hit of the rays every scene query casts, one from `origin` moved by each of
/// [`scene_ray_shifts`]; `aim` gives the direction and the reach of the ray from a start.
///
/// Parry's heightfield traversal misses a ray that runs exactly along a grid line, a vertex or
/// a quad diagonal (up to a quarter of such rays measured, for vertical, axis-aligned and
/// near-vertical ones alike). A ray moved off the line finds the surface at a height off by the
/// shift times the slope. The nearest of four moves is taken, not the first hit: a move off the
/// edge of the field misses the terrain and may hit something far below it instead.
fn cast_shifted(
    world: &PhysicsWorld,
    origin: Vec3,
    filter: QueryFilter,
    aim: impl Fn(Vec3) -> Option<(Vec3, f32)>,
) -> Option<(ColliderHandle, f32)> {
    scene_ray_shifts(origin)
        .into_iter()
        .filter_map(|shift| {
            let start = origin + shift;
            let (dir, reach) = aim(start)?;
            world.cast_ray(&Ray::new(start, dir), reach, true, filter)
        })
        .min_by(|(_, near), (_, far)| near.total_cmp(far))
}

/// The nearest hit of the ray from `origin` along `dir` (unit length) within `max_dist`; the
/// distance is along the ray from its moved start.
fn cast_scene_ray(
    world: &PhysicsWorld,
    origin: Vec3,
    dir: Vec3,
    max_dist: f32,
    filter: QueryFilter,
) -> Option<(ColliderHandle, f32)> {
    cast_shifted(world, origin, filter, |_| Some((dir, max_dist)))
}

/// The nearest hit on the way from `from` to `to`. Every ray starts moved but ends exactly at
/// `to`, so a target on sloped terrain is neither pushed into the ground nor lifted out of view
/// by the move.
fn cast_scene_segment(
    world: &PhysicsWorld,
    from: Vec3,
    to: Vec3,
    filter: QueryFilter,
) -> Option<(ColliderHandle, f32)> {
    cast_shifted(world, from, filter, |start| {
        let reach = (to - start).length();
        (reach > 0.0).then(|| ((to - start) / reach, reach))
    })
}

/// What a scene ray hit, before it is shaped for a caller.
struct RayProbe {
    mesh_path: String,
    material: u32,
    ref_id: Option<String>,
    user_data: u128,
    dist: f32,
    terrain: bool,
}

impl RayProbe {
    fn into_hit(self) -> RayHit {
        RayHit {
            mesh_path: self.mesh_path,
            ref_id: self.ref_id,
            dist: self.dist,
        }
    }
}

/// Interns (mesh path, material) pairs into the 32-bit path slot of the
/// collider `user_data`. Slot 0 is reserved for terrain, so slots start at 1.
/// A mesh has one slot per distinct material it carries; shapes without one
/// use material 0.
#[derive(Default)]
struct PathRegistry {
    entries: Vec<(Arc<str>, u32)>,
    slots: HashMap<Arc<str>, Vec<(u32, u32)>>,
}

impl PathRegistry {
    fn intern(&mut self, path: &str, material: u32) -> u32 {
        if let Some(&(_, slot)) = self
            .slots
            .get(path)
            .and_then(|by_material| by_material.iter().find(|(known, _)| *known == material))
        {
            return slot;
        }
        let path: Arc<str> = Arc::from(path);
        self.entries.push((path.clone(), material));
        let slot = u32::try_from(self.entries.len()).expect("path slot space exhausted");
        self.slots.entry(path).or_default().push((material, slot));
        slot
    }

    fn get(&self, slot: u32) -> Option<(&str, u32)> {
        let index = usize::try_from(slot).ok()?.checked_sub(1)?;
        self.entries
            .get(index)
            .map(|(path, material)| (&**path, *material))
    }
}

/// The registry slots of one object group's materials, interned the first time a shape of the
/// group carries the material rather than once per placement.
struct GroupSlots<'a> {
    path: &'a str,
    by_material: HashMap<u32, u32>,
}

impl<'a> GroupSlots<'a> {
    fn new(path: &'a str) -> Self {
        Self {
            path,
            by_material: HashMap::new(),
        }
    }

    fn slot(&mut self, paths: &mut PathRegistry, material: u32) -> u32 {
        *self
            .by_material
            .entry(material)
            .or_insert_with(|| paths.intern(self.path, material))
    }

    /// The tag whose colliders carry the slot of their shape's material, for shapes with these
    /// `materials`.
    fn tag(
        &mut self,
        paths: &mut PathRegistry,
        base_user_data: u128,
        materials: impl IntoIterator<Item = u32>,
    ) -> ColliderTag {
        ColliderTag::new(base_user_data, materials, |material| {
            self.slot(paths, material)
        })
    }
}

pub(crate) struct PhysicsContext {
    pub world: PhysicsWorld,
    cell_colliders: HashMap<CellGrid, Vec<ColliderHandle>>,
    /// Cells whose collision batch is installed with its ground usable: the terrain heights are
    /// registered, or the cell has no terrain at all and stands on its objects. The player only
    /// moves inside ready cells, so it can never fall through unloaded world.
    ground_ready: HashSet<CellGrid>,
    /// The heights of the loaded cells' terrain; their colliders are rebuilt at the start of a
    /// step or a fold, after the cells arrived or left.
    terrain: TerrainField,
    /// The terrain colliders (one per group of neighbouring cells, so not tied to a cell); any
    /// other collider is attributed through the path registry.
    terrain_colliders: HashSet<ColliderHandle>,
    shape_cache: HashMap<ShapeKey, CacheEntry>,
    /// Cache keys each cell holds a refcount on (one entry per placement).
    cell_cache_keys: HashMap<CellGrid, Vec<ShapeKey>>,
    /// (mesh path, material) intern table for hit attribution: collider
    /// `user_data` packs the slot into bits 64..96 (0 = terrain). Pairs are few
    /// and recurring, so this never shrinks.
    paths: PathRegistry,
    /// Plugin-name intern table for REFR hit attribution: `user_data` packs
    /// `index + 1` into bits 120..128 (0 = no ref). A handful of plugins
    /// exist game-wide, so this never shrinks either.
    plugin_registry: Vec<Arc<str>>,
    plugin_index: HashMap<Arc<str>, u32>,
    /// Interior view active: the world holds one interior cell (object colliders
    /// only, no LAND terrain). The player then grounds against object colliders
    /// and the per-grid ground-ready gate is bypassed (see `spawn_ready` and
    /// `step_player`). Toggled via `SimCommand::SetInteriorMode`.
    interior_mode: bool,
    /// Colliders changed since the last step. With a static-only world the
    /// pipeline step exists solely to fold insertions/removals into the
    /// broad-phase BVH, so clean ticks skip it entirely.
    dirty: bool,
    /// Bumped whenever a step folds collider changes into the broad phase —
    /// i.e. exactly when AABB queries start seeing the new collider set.
    /// Consumers (debug wireframe) rebuild when this moves.
    change_counter: u64,
    pub last_step_micros: u64,
    /// Dynamic rigid bodies keyed by REFR entity id (the same id the renderer
    /// derives, so poses map back to instances across the sim/render split).
    /// Built for `dynamic` collider groups (Havok-movable clutter); everything
    /// else stays a parentless static collider.
    dyn_bodies: HashMap<EntityId, DynBody>,
    /// Which dynamic bodies each cell owns, so `remove_cell` despawns them —
    /// every teardown path (unload, LOD demotion, worldspace switch, interior
    /// entry) routes through `RemoveCellColliders`, so this is the single
    /// despawn site.
    cell_dyn: HashMap<CellGrid, Vec<EntityId>>,
    /// Center + radius (Chebyshev cells) of the dynamic-simulation region,
    /// driven by `SimCommand::SetPhysicsCenter`. Bodies inside it are `Dynamic`.
    dyn_center: CellGrid,
    dyn_radius: i32,
    activation: ActivationMode,
    /// Bodies activated awake in `ActivationMode::Sleep` that still wait for
    /// the zero-time contact pass after which they are let sleep. Kept by
    /// handle, not by entity: a body removed and added back under the same
    /// entity before its pass is a new body with a new handle, which must not
    /// be settled as if it had been activated at the old one's pose.
    awaiting_contact_pass: Vec<RigidBodyHandle>,
    /// Bodies whose contact pass found them resting on something. They are made
    /// sleep-eligible right before the next real step, not at the pass: every
    /// zero-time step (a fold) resets rapier's sleep timer.
    settled_awaiting_step: Vec<RigidBodyHandle>,
    /// A collider of an NPC body was added, moved, switched or removed since the last step: the
    /// pipeline owes a step before a query sees it. Kept apart from `dirty`, whose step moves the
    /// generation of the queryable scene and wakes every sleeping NPC body.
    npc_colliders_changed: bool,
    /// Whether the bodies of NPCs are solid for the player, see `npc_colliders`.
    solid_npc_bodies: bool,
    /// Kinematic stand-in for the player capsule, created on first sync. Lets
    /// rapier's contact-start wake handle sleeping clutter the player touches.
    player_mirror: Option<KinematicMirror>,
    /// Steps still owed so the mirror's latest move is simulated (see
    /// `MIRROR_SETTLE_STEPS`); stays 0 while the player is idle or far from
    /// any dynamic body, so the idle-step gate keeps its perf guarantee.
    mirror_settle_steps: u8,
    /// Kinematic bodies of animated parts, commanded by the renderer.
    kinematic: KinematicBodies,
    /// Skeleton props that become ragdolls inside the simulation radius.
    ragdolls: RagdollManager,
    /// FO4 water physics for clutter; `None` (the default) costs nothing.
    water: WaterPhysics,
    /// The body the player carries, if any.
    carry: carried::Carry,
}

/// A rapier world with the engine's unit scale, clutter gravity and solver settings.
pub(super) fn engine_world() -> PhysicsWorld {
    let mut world = PhysicsWorld::new();
    world.integration_parameters.dt = FIXED_DT;
    // Tell rapier the world is 7× metre-scale so its tolerances (contact
    // margin, sleep thresholds, CCD) are calibrated for this engine's units
    // rather than the metre-scale default — otherwise clutter jitters and
    // sleeps poorly.
    world.integration_parameters.length_unit = ENGINE_UNITS_PER_METER;
    // Dynamic clutter falls at the player's engine-unit gravity, not
    // rapier's metric default (the kinematic player still integrates its
    // own). Acts only on rigid bodies; static colliders are inert.
    world.gravity = Vec3::new(0.0, -GRAVITY_DYN, 0.0);
    // The default 4 solver iterations leave residual constraint error in
    // clutter piles and across large mass ratios that the next step
    // amplifies into jitter; rapier recommends 8-12 for stacks of objects.
    // The extra stabilization pass resolves penetration by position
    // correction rather than corrective-velocity ejection. The cost is paid
    // only while bodies are awake (radius- and sleep-gated by `needs_step`).
    world.integration_parameters.num_solver_iterations = 8;
    world
        .integration_parameters
        .num_internal_stabilization_iterations = 2;
    world
}

/// The contact pairs through which `rb` touches something.
fn touching_pairs<'a>(
    world: &'a PhysicsWorld,
    rb: &'a RigidBody,
) -> impl Iterator<Item = &'a ContactPair> {
    rb.colliders()
        .iter()
        .flat_map(|&collider| world.contact_pairs_with(collider))
        .filter(|pair| pair.has_any_active_contact())
}

impl PhysicsContext {
    pub(super) fn contact_identity(&self, collider: &Collider) -> (Option<String>, Option<String>) {
        let reference = self.ref_id_of(collider.user_data);
        let bone = collider
            .parent()
            .and_then(|body| self.ragdolls.bone_for_body(body))
            .map(str::to_owned);
        (reference, bone)
    }

    pub(super) fn hinge_diagnostic_lines(&self, step: u64) -> Vec<String> {
        self.ragdolls.hinge_diagnostic_lines(&self.world, step)
    }

    pub fn new() -> Self {
        let world = engine_world();
        let ragdolls = RagdollManager::new(&world.integration_parameters);
        let activation = ActivationMode::from_env();
        tracing::info!("physics: clutter activation mode {activation:?}");
        let mut context = Self {
            world,
            cell_colliders: HashMap::new(),
            ground_ready: HashSet::new(),
            terrain: TerrainField::default(),
            terrain_colliders: HashSet::new(),
            shape_cache: HashMap::new(),
            cell_cache_keys: HashMap::new(),
            paths: PathRegistry::default(),
            plugin_registry: Vec::new(),
            plugin_index: HashMap::new(),
            interior_mode: false,
            dirty: false,
            change_counter: 0,
            last_step_micros: 0,
            dyn_bodies: HashMap::new(),
            cell_dyn: HashMap::new(),
            dyn_center: (0, 0),
            dyn_radius: 2,
            activation,
            awaiting_contact_pass: Vec::new(),
            settled_awaiting_step: Vec::new(),
            npc_colliders_changed: false,
            solid_npc_bodies: false,
            player_mirror: None,
            mirror_settle_steps: 0,
            kinematic: KinematicBodies::default(),
            ragdolls,
            water: WaterPhysics::new(),
            carry: carried::Carry::default(),
        };
        let runtime_slot = context.plugin_slot(RUNTIME_REF_PLUGIN);
        debug_assert_eq!(
            runtime_slot,
            Some(1),
            "the runtime plugin takes the first slot"
        );
        context
    }

    /// The interned slot (`index + 1`) of a plugin name; `None` once the slots are exhausted.
    fn plugin_slot(&mut self, plugin: &str) -> Option<u32> {
        if let Some(&slot) = self.plugin_index.get(plugin) {
            return Some(slot);
        }
        let slot = self.plugin_registry.len() as u32 + 1;
        if slot > 0xFF {
            return None;
        }
        let arc: Arc<str> = Arc::from(plugin);
        self.plugin_registry.push(arc.clone());
        self.plugin_index.insert(arc, slot);
        Some(slot)
    }

    /// Pack a REFR form key ("001ED5:Fallout4.esm") for hit attribution:
    /// 24-bit hex id + interned plugin slot. 0 (= no attribution) for keys
    /// that don't fit the scheme.
    fn pack_ref_key(&mut self, ref_key: Option<&str>) -> u128 {
        let Some((form_id, plugin)) = ref_key.and_then(split_ref_key) else {
            return 0;
        };
        // Out of plugin slots: drop attribution.
        self.plugin_slot(plugin)
            .map_or(0, |slot| pack_ref(form_id, slot))
    }

    /// The packing `pack_ref_key` gave `ref_key`, without interning its plugin: `None` when no
    /// collider can carry it (a plugin no placement registered, a key outside the scheme).
    pub(super) fn packed_ref_key(&self, ref_key: &str) -> Option<u128> {
        let (form_id, plugin) = split_ref_key(ref_key)?;
        let slot = self.plugin_index.get(plugin)?;
        Some(pack_ref(form_id, *slot))
    }

    /// What the ray from `origin` along `dir` hits first: mesh path (or
    /// "terrain"), REFR form key when known, and distance.
    pub fn ray_attribution(&self, origin: Vec3, dir: Vec3, max_dist: f32) -> Option<RayHit> {
        Some(
            self.probe(origin, dir, max_dist, scene_query_filter())?
                .into_hit(),
        )
    }

    pub fn static_ray_distance(&self, origin: Vec3, dir: Vec3, max_dist: f32) -> Option<f32> {
        cast_scene_ray(
            &self.world,
            origin,
            dir,
            max_dist,
            static_scene_query_filter(false),
        )
        .map(|(_, dist)| dist)
    }

    /// Surface under `origin` along a straight-down ray. Dynamic bodies are
    /// hit like static colliders (a crate under the foot reports its own
    /// material); the player's mirror capsule and the carried body are excluded.
    pub(crate) fn ground_surface(&self, origin: Vec3, max_dist: f32) -> SurfaceMaterial {
        let filter = self.player_scene_filter();
        let Some(probe) = self.probe(origin, Vec3::NEG_Y, max_dist, filter) else {
            return SurfaceMaterial::None;
        };
        if probe.terrain {
            let point = origin + Vec3::NEG_Y * probe.dist;
            return SurfaceMaterial::Terrain {
                point: point.to_array(),
            };
        }
        match probe.material {
            0 => SurfaceMaterial::None,
            hash => SurfaceMaterial::Hash(hash),
        }
    }

    fn probe(
        &self,
        origin: Vec3,
        dir: Vec3,
        max_dist: f32,
        filter: QueryFilter,
    ) -> Option<RayProbe> {
        let (handle, dist) = cast_scene_ray(&self.world, origin, dir, max_dist, filter)?;
        self.attribute(handle, dist)
    }

    /// What the collider `handle` is, for a query that reached it at `dist`.
    fn attribute(&self, handle: ColliderHandle, dist: f32) -> Option<RayProbe> {
        let collider = self.world.colliders.get(handle)?;
        let terrain = self.terrain_colliders.contains(&handle);
        let (mesh_path, material) = if terrain {
            ("terrain".to_string(), 0)
        } else {
            let slot = unpack_path(collider.user_data);
            self.paths.get(slot).map_or_else(
                || {
                    warn_once(&format!("physics-slot:{slot}"), || {
                        format!(
                            "physics: a collider is neither terrain nor attributed to a mesh path \
                             (slot {slot}); it reports no material"
                        )
                    });
                    ("?".to_string(), 0)
                },
                |(path, material)| (path.to_string(), material),
            )
        };
        Some(RayProbe {
            mesh_path,
            material,
            ref_id: self.ref_id_of(collider.user_data),
            user_data: collider.user_data,
            dist,
            terrain,
        })
    }

    /// The mesh path and reference a collider is attributed to, so a test can name the body a cast hit.
    #[cfg(test)]
    pub(crate) fn describe_collider(
        &self,
        handle: ColliderHandle,
    ) -> Option<(String, Option<String>)> {
        let probe = self.attribute(handle, 0.0)?;
        Some((probe.mesh_path, probe.ref_id))
    }

    /// The REFR form key a collider's `user_data` names, `None` without attribution.
    pub(super) fn ref_id_of(&self, user_data: u128) -> Option<String> {
        let mut ref_id = String::new();
        self.write_ref_id(user_data, &mut ref_id).then_some(ref_id)
    }

    /// [`Self::ref_id_of`] into a caller's buffer, so a query visiting many colliders reuses one
    /// allocation. False, with `out` untouched, without attribution.
    fn write_ref_id(&self, user_data: u128, out: &mut String) -> bool {
        use std::fmt::Write as _;
        let (form_id, plugin_slot) = unpack_ref(user_data);
        let Some(plugin) = (plugin_slot != 0)
            .then(|| self.plugin_registry.get(plugin_slot as usize - 1))
            .flatten()
        else {
            return false;
        };
        out.write_fmt(format_args!("{form_id:06X}:{plugin}"))
            .is_ok()
    }

    /// The world bounds of every collider attributed to `ref_id`, `None` when it has none.
    #[cfg(test)]
    pub(crate) fn ref_bounds(&self, ref_id: &str) -> Option<Aabb> {
        self.world
            .colliders
            .iter()
            .filter(|(_, collider)| self.ref_id_of(collider.user_data).as_deref() == Some(ref_id))
            .map(|(_, collider)| collider.compute_aabb())
            .reduce(|bounds, other| bounds.merged(&other))
    }

    /// Whether a fixed tick must step the pipeline. Steps on a pending collider
    /// change (the dirty-flag fold), while the player mirror's latest move is
    /// still owed a step, or while any in-radius body is awake.
    /// Settled clutter sleeps (rapier islands), so the world goes idle and stops
    /// re-stepping the whole collision ring every tick — restoring the
    /// dirty-flag's perf guarantee. A push impulse or a fresh radius activation
    /// wakes bodies and resumes stepping.
    pub fn needs_step(&self) -> bool {
        self.dirty
            || self.npc_colliders_changed
            || self.mirror_settle_steps > 0
            || self.kinematic.needs_step()
            || self.ragdolls.needs_step(&self.world)
            || self.dyn_bodies.values().any(|db| {
                db.active
                    && self
                        .world
                        .bodies
                        .get(db.handle)
                        .is_some_and(|rb| !rb.is_sleeping())
            })
    }

    /// Installs (or removes) the water source for clutter bodies. Replacing
    /// the source keeps which bodies are already in the water.
    pub fn set_water_query(&mut self, query: Option<WaterQuery>) {
        self.water.set_query(query);
    }

    /// Installs the MATT buoyancy table the bodies' materials resolve against.
    /// Install it before the first cell is added.
    pub fn set_material_buoyancy_table(&mut self, table: Arc<MaterialBuoyancy>) {
        self.water.set_materials(table);
    }

    /// Fixes the mean MATT `BNAM` buoyancy of a clutter body, overriding its
    /// materials; a no-op for an entity that has no body.
    pub fn set_material_buoyancy(&mut self, entity: EntityId, buoyancy: f32) {
        if let Some(body) = self.dyn_bodies.get_mut(&entity) {
            body.water.set_material_buoyancy(buoyancy);
        }
    }

    /// Moves the bodies' water entries since the last call into `out`.
    pub fn drain_water_entries(&mut self, out: &mut Vec<Vec3>) {
        self.water.drain_entries(out);
    }

    /// Runs the water pass for the fixed tick about to be stepped. Separate
    /// from [`step`](Self::step) so a sleeping body resting in water is woken
    /// even while the world is otherwise idle; dry scenes (no water source, or
    /// every body above the surface) only read bodies and never wake them.
    pub fn update_water(&mut self, lod_center: Vec3) {
        let clutter = self
            .dyn_bodies
            .iter_mut()
            .filter(|(_, db)| db.active)
            .map(|(entity, db)| WaterTarget {
                entity: *entity,
                handle: db.handle,
                props: db.water_props.as_deref(),
                state: &mut db.water,
            });
        let bones = self.ragdolls.water_targets();
        self.water
            .update(&mut self.world, clutter.chain(bones), lod_center, FIXED_DT);
    }

    pub fn step(&mut self) {
        let _span = tracing::info_span!("sim_physics_step", dirty = self.dirty).entered();
        let t = Instant::now();
        // Snapshot the previous pose of each active body before integrating, so
        // the render frame can interpolate prev->cur (render outruns the tick).
        for db in self.dyn_bodies.values_mut() {
            if db.active {
                db.prev_pose = db.cur_pose;
            }
        }
        self.sync_terrain();
        self.audit_before_step();
        // Freshly activated bodies must have their contact pass before they
        // integrate: the pass is what lets them sleep without moving.
        if !self.awaiting_contact_pass.is_empty() {
            self.run_contact_pass();
        }
        self.arm_settled_bodies_for_sleep();
        let watched_before = self.kinematic.pose_before_step(&self.world);
        {
            let _span = tracing::info_span!("sim_world_step").entered();
            self.world.step_with_events(self.ragdolls.hooks(), &());
        }
        self.kinematic.record_motion(&self.world, watched_before);
        self.wake_bodies_touching_mirror();
        let _sync_span = tracing::info_span!("sim_body_sync").entered();
        for db in self.dyn_bodies.values_mut() {
            if !db.active {
                continue;
            }
            // Read-only fast path: a finite, in-bounds body (the common case)
            // must NOT go through `get_mut` — that flags every active body
            // `modified` each tick and defeats the idle-step gate. Only a body
            // that genuinely needs clamping or recovery is taken mutably.
            let (pos, ok) = match self.world.bodies.get(db.handle) {
                Some(rb) => (*rb.position(), state_is_bounded(rb)),
                None => continue,
            };
            if ok {
                db.cur_pose = pos;
                continue;
            }
            if let Some(rb) = self.world.bodies.get_mut(db.handle) {
                db.cur_pose = sanitize_body(rb, db.cur_pose);
            }
        }
        let ragdoll_changed_colliders = self.ragdolls.after_step(&mut self.world);
        if self.dirty || self.kinematic.needs_step() {
            self.change_counter += 1;
        }
        self.dirty = ragdoll_changed_colliders;
        self.npc_colliders_changed = false;
        self.mirror_settle_steps = self.mirror_settle_steps.saturating_sub(1);
        self.kinematic.step_done();
        self.last_step_micros = t.elapsed().as_micros() as u64;
    }

    /// Fold pending collider insertions/removals into the broad-phase BVH
    /// without advancing dynamics. A zero-dt pipeline step refreshes the BVH —
    /// so freshly streamed colliders become queryable — but integrates no
    /// motion, so a streaming frame's fold never double-steps awake clutter on
    /// top of the fixed `tick` (which owns time advancement). The same pass is
    /// the contact pass of freshly activated bodies. No-op when clean and no
    /// body awaits its contact pass.
    pub fn fold(&mut self) {
        if !self.dirty && self.awaiting_contact_pass.is_empty() {
            return;
        }
        let _span = tracing::info_span!("sim_fold_world_step").entered();
        self.sync_terrain();
        self.audit_before_step();
        self.run_contact_pass();
        if self.dirty {
            self.change_counter += 1;
        }
        self.dirty = false;
        self.npc_colliders_changed = false;
    }

    /// A zero-time pipeline step, then the settling of the bodies that waited for it. Every
    /// other body that was ready to sleep keeps the sleep state it had (see [`PassSleepState`]).
    fn run_contact_pass(&mut self) {
        let resting = PassSleepState::of_resting_bodies(&self.world);
        let dt = self.world.integration_parameters.dt;
        self.world.integration_parameters.dt = 0.0;
        self.world.step_with_events(self.ragdolls.hooks(), &());
        self.world.integration_parameters.dt = dt;
        resting.restore(&mut self.world);
        self.settle_activated_bodies();
    }

    /// Lets the bodies activated in `ActivationMode::Sleep` sleep after their
    /// contact pass. They were awake during the pass on purpose: rapier's contact
    /// recycling keeps the solver hint of a pair's first full update, and a hint
    /// written while the body slept leaves its resting contact out of the solver
    /// once it wakes, so it would fall into its support for up to
    /// `normalized_contact_recycle_distance * length_unit`.
    ///
    /// A body that something already pushed keeps simulating. A body resting on
    /// something is made sleep-eligible before the next real step (see
    /// [`Self::arm_settled_bodies_for_sleep`]): rapier's own island sleep then
    /// takes it in that step before it integrates, and keeps it awake if a moving
    /// neighbour shares its island. A body touching nothing is alone in its
    /// island and safe to sleep by hand.
    fn settle_activated_bodies(&mut self) {
        for handle in std::mem::take(&mut self.awaiting_contact_pass) {
            if !self.body_is_dynamic_and_at_rest(handle) {
                continue;
            }
            if self.body_touches_anything(handle) {
                self.settled_awaiting_step.push(handle);
            } else if let Some(rb) = self.world.bodies.get_mut(handle) {
                rb.sleep();
            }
        }
    }

    /// Makes the settled bodies sleep-eligible for the step about to run, unless
    /// something pushed them since their contact pass: rapier's sleep check
    /// reads only how far a body moved, so an eligible body would sleep with
    /// its push and never move.
    fn arm_settled_bodies_for_sleep(&mut self) {
        for handle in std::mem::take(&mut self.settled_awaiting_step) {
            if !self.body_is_dynamic_and_at_rest(handle) {
                continue;
            }
            if let Some(rb) = self.world.bodies.get_mut(handle) {
                let activation = rb.activation_mut();
                activation.time_since_can_sleep = activation.time_until_sleep;
            }
        }
    }

    /// A body removed since it was listed is gone (its handle's generation is not reused), and
    /// one frozen since by the radius reconcile is no longer dynamic: neither may be slept.
    fn body_is_dynamic_and_at_rest(&self, handle: RigidBodyHandle) -> bool {
        let length_unit = self.world.integration_parameters.length_unit;
        self.world
            .bodies
            .get(handle)
            .is_some_and(|rb| rb.is_dynamic() && is_at_rest(rb, length_unit))
    }

    fn body_touches_anything(&self, handle: RigidBodyHandle) -> bool {
        self.world
            .bodies
            .get(handle)
            .is_some_and(|rb| touching_pairs(&self.world, rb).next().is_some())
    }

    /// Rebuilds the terrain colliders after cells arrived or left, so that the step or fold that
    /// follows (and every query after it) sees the ground of all loaded cells.
    fn sync_terrain(&mut self) {
        if self
            .terrain
            .sync(&mut self.world, &mut self.terrain_colliders)
        {
            self.dirty = true;
        }
    }

    /// Generation of the queryable collider set (see `change_counter`).
    pub fn collider_generation(&self) -> u64 {
        self.change_counter
    }

    pub fn set_interior_mode(&mut self, enabled: bool) {
        self.interior_mode = enabled;
    }

    pub fn interior_mode(&self) -> bool {
        self.interior_mode
    }

    /// Whether the player may spawn/move at `grid`: its cell's collision is installed.
    /// Interiors ignore the grid: the interior is the only resident cell, and a large one
    /// spans grids other than its anchor, where a per-grid check would freeze the player.
    pub fn spawn_ready(&self, grid: CellGrid) -> bool {
        if self.interior_mode {
            !self.ground_ready.is_empty()
        } else {
            self.ground_ready.contains(&grid)
        }
    }

    pub fn collider_count(&self) -> usize {
        self.world.colliders.len()
    }

    pub fn cell_count(&self) -> usize {
        self.cell_colliders.len()
    }

    /// Tessellate every collider near `center` into world-space line
    /// segments (consecutive point pairs) for the debug wireframe overlay.
    /// The bool is true when output hit the segment cap.
    ///
    /// rapier's debug pipeline has no public per-collider entry point and
    /// `render_colliders` iterates the WHOLE set (180k+ here), so the AABB
    /// hits are cloned into a throwaway `ColliderSet` first — Collider clones
    /// are cheap (shapes are Arc-shared) and the cost stays proportional to
    /// what's actually near the camera. The clones' parent handles point at
    /// a deliberately empty body set; the pipeline treats them as
    /// parentless, which only affects its color suggestion (ignored here).
    pub fn wireframe_lines(&self, center: Vec3, half_extent: f32) -> (Vec<Vec3>, bool) {
        use rapier3d::pipeline::{
            DebugColor, DebugRenderBackend, DebugRenderMode, DebugRenderObject,
            DebugRenderPipeline, DebugRenderStyle,
        };

        /// Backstop against a pathological collider set building an
        /// unbounded vertex blob (8M segments ≈ 192 MB of line vertices).
        /// The query radius always spans the whole collision ring, so this
        /// must comfortably exceed the densest ring's segment count or
        /// colliders silently lose their overlay.
        const MAX_SEGMENTS: usize = 8_000_000;

        struct LineCollector {
            out: Vec<Vec3>,
            truncated: bool,
        }
        impl DebugRenderBackend for LineCollector {
            fn draw_line(
                &mut self,
                _object: DebugRenderObject,
                a: Vector,
                b: Vector,
                _color: DebugColor,
            ) {
                if self.out.len() >= MAX_SEGMENTS * 2 {
                    self.truncated = true;
                    return;
                }
                self.out.push(a);
                self.out.push(b);
            }
        }

        let aabb = Aabb::from_half_extents(center, Vec3::splat(half_extent));
        let mut nearby = ColliderSet::new();
        for (_, collider) in self
            .world
            .intersect_aabb_conservative(aabb, scene_query_filter())
        {
            nearby.insert(collider.clone());
        }
        if nearby.is_empty() {
            return (Vec::new(), false);
        }

        let mut backend = LineCollector {
            out: Vec::new(),
            truncated: false,
        };
        let mut pipeline = DebugRenderPipeline::new(
            DebugRenderStyle::default(),
            DebugRenderMode::COLLIDER_SHAPES,
        );
        pipeline.render_colliders(&mut backend, &RigidBodySet::new(), &nearby);
        if backend.truncated {
            tracing::warn!(
                "collision wireframe truncated at {MAX_SEGMENTS} segments — \
                 some colliders have no overlay"
            );
        }
        (backend.out, backend.truncated)
    }

    /// Cast a ray straight down from `origin` onto the first collider of any
    /// group (terrain or object); returns the hit's world-space Y. Used by the
    /// spawn ground-snap — worldspace spawn/switch and the freecam fly->walk
    /// handoff both stand the player on whatever surface is directly below.
    pub fn raycast_down(&self, origin: Vec3, max_dist: f32) -> Option<f32> {
        cast_scene_ray(
            &self.world,
            origin,
            -Vec3::Y,
            max_dist,
            scene_query_filter(),
        )
        .map(|(_, dist)| origin.y - dist)
    }

    /// `baked` is the streaming worker's pre-built shape payload for this
    /// batch (see `sim::bake`). Building shapes here is only the fallback —
    /// the trimesh BVH builds are exactly the main-thread stall the bake
    /// exists to avoid.
    #[cfg(test)]
    pub fn add_cell(
        &mut self,
        grid: CellGrid,
        batch: &CellColliderBatch,
        baked: Option<&BakedCellColliders>,
    ) {
        self.add_cell_skipping(grid, batch, baked, &HashSet::new());
    }

    /// [`add_cell`](Self::add_cell) for a cell with edits: placements whose reference is in
    /// `skip` (picked up earlier) are not built at all, so none of them ever exists as a body,
    /// a collider or a shape-cache count.
    pub fn add_cell_skipping(
        &mut self,
        grid: CellGrid,
        batch: &CellColliderBatch,
        baked: Option<&BakedCellColliders>,
        skip: &HashSet<EntityId>,
    ) {
        if self.cell_colliders.contains_key(&grid) {
            // Shouldn't happen (the streamer removes before re-adding), but
            // never leak handles if it does.
            tracing::warn!("sim: add_cell on already-registered cell {grid:?}");
            self.remove_cell(grid);
        }

        let mut handles = Vec::new();

        match &batch.terrain {
            TerrainCollision::Present(terrain) => match self.terrain.set_cell(grid, terrain) {
                Ok(()) => {
                    self.ground_ready.insert(grid);
                    self.dirty = true;
                }
                Err(e) => {
                    tracing::warn!("collision: terrain of cell {grid:?} is unusable: {e}");
                }
            },
            TerrainCollision::Absent => {
                self.ground_ready.insert(grid);
            }
            TerrainCollision::Failed => {}
        }

        let (object_handles, keys) = self.insert_object_groups(grid, batch, baked, skip, false);
        handles.extend(object_handles);

        if !handles.is_empty() {
            self.dirty = true;
        }
        let dyn_count = self.cell_dyn.get(&grid).map_or(0, std::vec::Vec::len);
        tracing::debug!(
            "sim: add_cell {grid:?} colliders={} dynamic={} world_total={} bodies={}",
            handles.len(),
            dyn_count,
            self.world.colliders.len(),
            self.world.bodies.len()
        );
        self.cell_colliders.insert(grid, handles);
        self.cell_cache_keys.insert(grid, keys);
    }

    /// The object half of a registration: the static colliders it made and the shape-cache keys
    /// it took a count on (one per placement). `ever_active` is what its new bodies start with.
    fn insert_object_groups(
        &mut self,
        grid: CellGrid,
        batch: &CellColliderBatch,
        baked: Option<&BakedCellColliders>,
        skip: &HashSet<EntityId>,
        ever_active: bool,
    ) -> (Vec<ColliderHandle>, Vec<ShapeKey>) {
        let mut handles = Vec::new();
        let mut keys = Vec::new();
        // (path, scale) -> pre-baked shapes, consulted on shape-cache misses.
        let baked_lookup: HashMap<(&str, u32), &Arc<Vec<CachedShape>>> =
            baked.map_or_default(|b| {
                b.objects
                    .iter()
                    .map(|g| ((g.path.as_str(), g.scale_bits), &g.shapes))
                    .collect()
            });
        let ragdoll_lookup: HashMap<(&str, u32), &RagdollBake> = baked.map_or_default(|b| {
            b.ragdolls
                .iter()
                .map(|g| ((g.path.as_str(), g.scale_bits), &g.outcome))
                .collect()
        });

        let compound_dynamic = compound_dynamic_entities(batch);
        let dynamic_groups_first = batch
            .objects
            .iter()
            .filter(|group| group.dynamic)
            .chain(batch.objects.iter().filter(|group| !group.dynamic));
        for group in dynamic_groups_first {
            let mut slots = GroupSlots::new(&group.path);
            let ragdoll_capable = group.ragdoll_sidecar.is_some();
            for placement in &group.placements {
                if !placement.is_finite() {
                    warn_once(
                        &format!("collision: non-finite placement {}", group.path),
                        || {
                            format!(
                                "collision: {} has a placement with a non-finite pose or scale (degenerate REFR transform); skipped",
                                group.path
                            )
                        },
                    );
                    continue;
                }
                if placement
                    .ref_key
                    .as_deref()
                    .is_some_and(|ref_key| skip.contains(&refr_entity_id(ref_key)))
                {
                    continue;
                }
                let ref_bits = self.pack_ref_key(placement.ref_key.as_deref());
                let key: ShapeKey = (group.path.clone(), placement.scale.to_bits());
                let entry = self.shape_cache.entry(key.clone()).or_insert_with(|| {
                    let shapes = baked_lookup
                        .get(&(group.path.as_str(), placement.scale.to_bits())).map_or_else(|| {
                            // bake_cell bakes every (path, scale) in the batch, so a
                            // miss here means the baked payload is incomplete. The raw
                            // shapes are no longer carried on the main thread (they load
                            // lazily at bake time), so surface it and spawn no collider
                            // rather than stalling the main thread with a BVH build —
                            // exactly what the worker-side bake exists to avoid.
                            tracing::warn!(
                                "collision: no baked shape for {} @ scale {} (incomplete bake payload)",
                                group.path,
                                placement.scale
                            );
                            Arc::new(Vec::new())
                        }, |arc| (*arc).clone());
                    CacheEntry { shapes: without_unsound_shapes(&group.path, shapes), refcount: 0 }
                });
                entry.refcount += 1;
                keys.push(key);

                let refr_pose = Pose::from_parts(placement.translation, placement.rotation);
                let part_pose = placement.part_local.map(|local| {
                    Pose::from_parts(local.translation * placement.scale, local.rotation)
                });
                let entity = placement.ref_key.as_deref().map(refr_entity_id);

                // Havok-dynamic clutter becomes one rigid body per REFR (keyed by
                // its stable entity id); everything else is a parentless static
                // collider, exactly as before. A dynamic placement falls back to
                // the static path (a collider, never a walk-through) when it: has
                // no form key (can't be addressed across the sim/render split);
                // or duplicates an already-spawned entity (FNV collision / a
                // doubly-placed ref).
                // A dynamic body with no colliders (every sub-shape degenerate,
                // or an empty sidecar) would never contact or sleep, pinning the
                // sim awake forever; fall back to the (colliderless) static path.
                // Surface it — an intended-dynamic mesh that bakes no shape is a
                // data problem the fallback would otherwise hide.
                let has_shapes = !entry.shapes.is_empty();
                if group.dynamic && !ragdoll_capable && !has_shapes {
                    tracing::warn!(
                        "collision: dynamic mesh {} baked no shapes; spawning intangible",
                        group.path
                    );
                }
                // A ragdoll-capable mesh is `dynamic` too (its sidecar has Havok motion),
                // but it is never a single rigid body: the ragdoll manager owns it, and
                // when that rejects the placement it stays static.
                let joins_compound = part_pose.is_some()
                    && entity.is_some_and(|entity| compound_dynamic.contains_key(&entity));
                let body_entity = ((group.dynamic || group.pinned || joins_compound)
                    && !ragdoll_capable)
                    .then_some(entity)
                    .flatten()
                    .filter(|_| has_shapes);
                let compound_body = part_pose
                    .and(body_entity)
                    .and_then(|entity| self.dyn_bodies.get(&entity))
                    .filter(|body| body.compound && body.grid == grid)
                    .map(|body| body.handle);
                let collider_pose = |cached: &CachedShape| {
                    part_pose.map_or(cached.local_pose, |part| part * cached.local_pose)
                };

                if let Some(body_handle) = compound_body {
                    let density = density_for_mass(&entry.shapes, group.mass);
                    for cached in entry.shapes.iter() {
                        let path_slot = slots.slot(&mut self.paths, cached.material);
                        let cb = solid_collider(&cached.shape, density)
                            .position(collider_pose(cached))
                            .user_data(pack_grid(grid) | pack_path(path_slot) | ref_bits);
                        self.world.insert_collider(cb, Some(body_handle));
                    }
                    self.dirty = true;
                } else if let Some(entity) =
                    body_entity.filter(|entity| !self.dyn_bodies.contains_key(entity))
                {
                    let water_props = compound_dynamic
                        .get(&entity)
                        .filter(|_| part_pose.is_some())
                        .map_or_else(|| group.water.clone(), Clone::clone);
                    // Spawn Fixed; the same-frame SetPhysicsCenter reconcile
                    // flips it Dynamic when it's inside the radius.
                    let body = body_builder(
                        RigidBodyType::Fixed,
                        DYN_LINEAR_DAMPING,
                        DYN_ANGULAR_DAMPING,
                    )
                    .pose(refr_pose);
                    let body_handle = self.world.insert_body(body);
                    let density = density_for_mass(&entry.shapes, group.mass);
                    for cached in entry.shapes.iter() {
                        let path_slot = slots.slot(&mut self.paths, cached.material);
                        let cb = solid_collider(&cached.shape, density)
                            .position(collider_pose(cached))
                            .user_data(pack_grid(grid) | pack_path(path_slot) | ref_bits);
                        self.world.insert_collider(cb, Some(body_handle));
                    }
                    self.dyn_bodies.insert(
                        entity,
                        DynBody {
                            handle: body_handle,
                            grid,
                            prev_pose: refr_pose,
                            cur_pose: refr_pose,
                            active: false,
                            ever_active,
                            water_props,
                            water: WaterBodyState::default(),
                            compound: part_pose.is_some(),
                            pinned: group.pinned,
                        },
                    );
                    self.cell_dyn.entry(grid).or_default().push(entity);
                    self.dirty = true;
                } else {
                    let base_user_data = pack_grid(grid) | ref_bits;
                    if ragdoll_capable {
                        let bake = ragdoll_lookup
                            .get(&(group.path.as_str(), placement.scale.to_bits()))
                            .copied();
                        let bone_materials = bake
                            .and_then(|bake| bake.as_ref().ok())
                            .into_iter()
                            .flat_map(|baked| baked.body_shapes.iter().flatten())
                            .map(|cached| cached.material);
                        let site = PlacementSite {
                            grid,
                            refr_pose,
                            tag: slots.tag(
                                &mut self.paths,
                                base_user_data,
                                entry
                                    .shapes
                                    .iter()
                                    .map(|cached| cached.material)
                                    .chain(bone_materials),
                            ),
                        };
                        match ragdoll_placement(
                            group,
                            placement,
                            site,
                            &entry.shapes,
                            bake,
                            &self.ragdolls,
                        ) {
                            Ok(ragdoll) => {
                                self.ragdolls.add_slot(&mut self.world, ragdoll);
                                self.dirty = true;
                                continue;
                            }
                            Err(rejection) => self.ragdolls.report_rejection(
                                &rejection,
                                &group.path,
                                placement.ref_key.as_deref(),
                            ),
                        }
                    }
                    // Shapes following an animated joint ride kinematic bodies
                    // keyed by the REFR entity; a placement without a usable
                    // entity keeps them static.
                    let kinematic_entity = placement.ref_key.as_deref().map(refr_entity_id);
                    let (moving, fixed): (Vec<&CachedShape>, Vec<&CachedShape>) = entry
                        .shapes
                        .iter()
                        .partition(|cached| cached.joint.is_some() && kinematic_entity.is_some());
                    for cached in fixed {
                        let path_slot = slots.slot(&mut self.paths, cached.material);
                        let collider = ColliderBuilder::new(cached.shape.clone())
                            .position(refr_pose * collider_pose(cached))
                            .user_data(pack_grid(grid) | pack_path(path_slot) | ref_bits);
                        handles.push(self.world.insert_collider(collider, None));
                    }
                    if let Some(entity) = kinematic_entity.filter(|_| !moving.is_empty()) {
                        let tag = slots.tag(
                            &mut self.paths,
                            base_user_data,
                            moving.iter().map(|cached| cached.material),
                        );
                        let bodies = self.kinematic.attach(
                            &mut self.world,
                            grid,
                            entity,
                            part_pose.map_or(refr_pose, |part| refr_pose * part),
                            &moving,
                            &tag,
                        );
                        tracing::debug!(
                            "kinematic: {} bodies={bodies}",
                            placement.ref_key.as_deref().unwrap_or("?")
                        );
                        self.dirty = true;
                    }
                }
            }
        }
        handles.extend(self.insert_primitive_colliders(grid, batch, skip));
        (handles, keys)
    }

    /// The static boxes of the batch's placed primitives. They carry the reference bits of their
    /// `user_data` like every static collider of a reference, so disabling the reference removes
    /// them with the rest.
    fn insert_primitive_colliders(
        &mut self,
        grid: CellGrid,
        batch: &CellColliderBatch,
        skip: &HashSet<EntityId>,
    ) -> Vec<ColliderHandle> {
        let mut handles = Vec::new();
        for primitive in &batch.primitives {
            if !primitive.is_valid() {
                warn_once(
                    &format!("collision: invalid primitive {}", primitive.ref_key),
                    || {
                        format!(
                            "collision: the primitive of {} has a non-finite or empty box; skipped",
                            primitive.ref_key
                        )
                    },
                );
                continue;
            }
            if skip.contains(&refr_entity_id(&primitive.ref_key)) {
                continue;
            }
            let half = primitive.half_extents;
            let collider = ColliderBuilder::new(SharedShape::cuboid(half.x, half.y, half.z))
                .position(Pose::from_parts(primitive.translation, primitive.rotation))
                .user_data(pack_grid(grid) | self.pack_ref_key(Some(&primitive.ref_key)));
            handles.push(self.world.insert_collider(collider, None));
        }
        handles
    }

    /// Registers more objects in the already registered cell `grid` (a runtime-added item):
    /// placements whose reference is in `skip` are not built, terrain in `batch` is ignored.
    /// The new bodies have been simulated before and the dynamic radius is reconciled at once, so
    /// a body inside it is `Dynamic` and awake when this returns.
    pub fn add_objects(
        &mut self,
        grid: CellGrid,
        batch: &CellColliderBatch,
        baked: Option<&BakedCellColliders>,
        skip: &HashSet<EntityId>,
    ) -> Result<(), AddObjectsError> {
        if !self.cell_colliders.contains_key(&grid) {
            return Err(AddObjectsError::CellNotRegistered(grid));
        }
        let (handles, keys) = self.insert_object_groups(grid, batch, baked, skip, true);
        if !handles.is_empty() {
            self.dirty = true;
        }
        self.cell_colliders.entry(grid).or_default().extend(handles);
        self.cell_cache_keys.entry(grid).or_default().extend(keys);
        self.reconcile_dynamic_radius();
        Ok(())
    }

    /// Parentless (static) colliders have no body for rapier to wake on
    /// removal, so bodies that rested on them would sleep on over a hole.
    /// Wake the active bodies in the cell and its neighbours.
    fn wake_bodies_near_cell(&mut self, grid: CellGrid) {
        for dx in -1..=1 {
            for dy in -1..=1 {
                let Some(entities) = self.cell_dyn.get(&(grid.0 + dx, grid.1 + dy)) else {
                    continue;
                };
                let active_bodies = entities
                    .iter()
                    .filter_map(|entity| self.dyn_bodies.get(entity))
                    .filter(|db| db.active);
                for db in active_bodies {
                    if let Some(rb) = self.world.bodies.get_mut(db.handle)
                        && rb.is_sleeping()
                    {
                        rb.wake_up(true);
                    }
                }
            }
        }
    }

    pub fn remove_cell(&mut self, grid: CellGrid) {
        let terrain_bounds = self.terrain.remove_cell(grid);
        if terrain_bounds.is_some() {
            self.dirty = true;
        }
        let mut removed_bounds = terrain_bounds;
        if let Some(handles) = self.cell_colliders.remove(&grid) {
            if !handles.is_empty() {
                self.dirty = true;
            }
            tracing::debug!("sim: remove_cell {grid:?} colliders={}", handles.len());
            let object_bounds = handles
                .iter()
                .filter_map(|handle| self.world.colliders.get(*handle))
                .map(rapier3d::geometry::Collider::compute_aabb)
                .reduce(|merged, bounds| merged.merged(&bounds));
            removed_bounds = removed_bounds
                .into_iter()
                .chain(object_bounds)
                .reduce(|merged, bounds| merged.merged(&bounds));
            for h in handles {
                self.terrain_colliders.remove(&h);
                self.world.remove_collider(h);
            }
            self.wake_bodies_near_cell(grid);
        }
        // Despawn this cell's dynamic bodies (removing a body drops its
        // colliders too). This is the single despawn site: unload, LOD
        // demotion, worldspace switch and interior entry all reach it through
        // RemoveCellColliders.
        if let Some(entities) = self.cell_dyn.remove(&grid) {
            self.release_if_carried(&entities, ReleaseReason::CellUnloaded);
            for entity in entities {
                if let Some(db) = self.dyn_bodies.remove(&entity) {
                    self.world.remove_body(db.handle);
                    self.dirty = true;
                }
            }
        }
        if self.kinematic.remove_cell(&mut self.world, grid) {
            self.dirty = true;
        }
        if self.ragdolls.remove_cell(&mut self.world, grid) {
            self.dirty = true;
        }
        if let Some(bounds) = removed_bounds {
            self.ragdolls.wake_near_bounds(&mut self.world, &bounds);
        }
        self.ground_ready.remove(&grid);
        if let Some(keys) = self.cell_cache_keys.remove(&grid) {
            for key in keys {
                if let Some(entry) = self.shape_cache.get_mut(&key) {
                    entry.refcount -= 1;
                    if entry.refcount == 0 {
                        self.shape_cache.remove(&key);
                    }
                }
            }
        }
    }

    /// Removes the body of `entity` with its colliders and its `cell_dyn` entry, letting go of it
    /// first when it is carried; bodies resting on it wake on the next step, when the narrow phase
    /// sees the contacts of the removed colliders end. Shape-cache counts stay with the cell.
    /// The owning cell, or `None` when the entity has no body (a static fallback collider, a
    /// duplicate, a quarantined or never spawned reference): that is not an error.
    pub fn remove_ref(&mut self, entity: EntityId) -> Option<CellGrid> {
        let body = self.dyn_bodies.get(&entity)?;
        let (grid, handle) = (body.grid, body.handle);
        self.release_if_carried(&[entity], ReleaseReason::PickedUp);
        self.dyn_bodies.remove(&entity);
        if let Some(entities) = self.cell_dyn.get_mut(&grid) {
            entities.retain(|owned| *owned != entity);
            if entities.is_empty() {
                self.cell_dyn.remove(&grid);
            }
        }
        if self.world.remove_body(handle).is_none() {
            tracing::warn!("physics: the body of {entity:?} was already gone from the world");
        }
        self.dirty = true;
        Some(grid)
    }

    /// Takes every body and collider of the reference `ref_key` out of the registered cell
    /// `grid` (a reference a script disabled): its moving or pinned body, the kinematic bodies of
    /// its animated parts and its static colliders, found by the reference bits of their
    /// `user_data`. Bodies that rested on it wake: removing a collider wakes the bodies touching
    /// it. True when anything was removed.
    pub fn remove_ref_colliders(&mut self, grid: CellGrid, ref_key: &str) -> bool {
        let entity = refr_entity_id(ref_key);
        let mut removed = self.remove_ref(entity).is_some();
        removed |= self.kinematic.remove_entity(&mut self.world, grid, entity);
        removed |= self.ragdolls.remove_entity(&mut self.world, grid, entity);
        if let Some(ref_bits) = self.packed_ref_key(ref_key)
            && let Some(handles) = self.cell_colliders.get_mut(&grid)
        {
            let world = &mut self.world;
            let before = handles.len();
            handles.retain(|&handle| {
                let owned = world
                    .colliders
                    .get(handle)
                    .is_some_and(|collider| collider.user_data & REF_BITS == ref_bits);
                if owned {
                    world.remove_collider(handle);
                }
                !owned
            });
            removed |= handles.len() < before;
        }
        if removed {
            self.dirty = true;
        }
        removed
    }

    /// Apply a player shove to `handle` (at `point`, or through its centre of
    /// mass) and bound the speed it leaves, so the push can't drive a light
    /// prop faster than soft-CCD can catch in one step.
    pub fn shove_body(&mut self, handle: RigidBodyHandle, impulse: Vec3, point: Option<Vec3>) {
        let Some(rb) = self
            .world
            .bodies
            .get_mut(handle)
            .filter(|rb| rb.is_dynamic())
        else {
            return;
        };
        match point {
            Some(point) => rb.apply_impulse_at_point(impulse, point, true),
            None => rb.apply_impulse(impulse, true),
        }
        clamp_linvel(rb, PLAYER_DRIVEN_MAX_LINVEL, true);
    }

    /// Mirror the player capsule into the rapier world so contact-start wakes
    /// sleeping clutter it touches (see `mirror`). `teleport` repositions
    /// instantly (spawn/teleport/cell change); otherwise the mirror follows the
    /// player's move. Steps are only owed while the mirror changed AND a dynamic
    /// body is within reach, so an idle or clutter-free player adds no stepping.
    pub fn sync_player_mirror(&mut self, center: Vec3, capsule: &Capsule, teleport: bool) {
        if !(vec_is_sound(center)
            && capsule.radius.is_finite()
            && capsule.half_height().is_finite())
        {
            warn_once("physics: non-finite player mirror", || {
                format!(
                    "physics: player mirror update with a non-finite centre or capsule                      (centre {center:?}, radius {}, half height {}); ignored",
                    capsule.radius,
                    capsule.half_height()
                )
            });
            return;
        }
        let Some(mirror) = self.player_mirror.as_mut() else {
            self.player_mirror = Some(KinematicMirror::new(&mut self.world, center, capsule));
            self.dirty = true;
            return;
        };
        let changed = if teleport {
            mirror.teleport(&mut self.world, center);
            true
        } else {
            mirror.follow(&mut self.world, center)
        };
        if !changed {
            return;
        }
        let reach = capsule
            .compute_aabb(&Pose::from_translation(center))
            .loosened(MIRROR_NEAR_RANGE);
        if self.any_dynamic_body_within(reach) {
            self.mirror_settle_steps = MIRROR_SETTLE_STEPS;
        }
    }

    /// Contact-start wake is weak (it leaves the sleep timer running), and the
    /// mirror applies no impulse, so strong-wake what it touches or a body put
    /// to sleep by hand could doze off again mid-air.
    fn wake_bodies_touching_mirror(&mut self) {
        if self.mirror_settle_steps == 0 {
            return;
        }
        let Some(mirror) = &self.player_mirror else {
            return;
        };
        for handle in mirror.touched_bodies(&self.world) {
            self.world.wake_up(handle, true);
        }
    }

    fn any_dynamic_body_within(&self, aabb: Aabb) -> bool {
        let queries = self.world.query_pipeline_with_filter(scene_query_filter());
        queries
            .intersect_aabb_conservative(aabb)
            .filter_map(|(_, collider)| collider.parent())
            .any(|handle| {
                self.world
                    .bodies
                    .get(handle)
                    .is_some_and(rapier3d::dynamics::RigidBody::is_dynamic)
            })
    }

    /// Move the dynamic-simulation region. Bodies inside it are `Dynamic`
    /// (simulated), the rest `Fixed` (frozen at their last pose, still
    /// collidable). Pushed every frame by the streamer.
    pub fn set_physics_center(&mut self, grid: CellGrid, radius: i32) {
        self.dyn_center = grid;
        self.dyn_radius = radius.max(0);
        self.reconcile_dynamic_radius();
    }

    /// Flip each body `Dynamic`↔`Fixed` to match the current region. Only bodies
    /// whose membership actually changed are touched; steady state is a cheap
    /// scan over the (radius-bounded) dynamic set. The carried body stays
    /// `Dynamic` wherever its spawn cell lies.
    fn reconcile_dynamic_radius(&mut self) {
        let r = self.dyn_radius;
        let wake = self.activation == ActivationMode::Wake;
        if self.ragdolls.reconcile(&mut self.world, self.dyn_center, r) {
            self.dirty = true;
        }
        let carried = self.carried_entity();
        for (entity, db) in &mut self.dyn_bodies {
            let in_radius = within_radius(db.grid, self.dyn_center, r);
            if db.pinned || in_radius == db.active || carried == Some(*entity) {
                continue;
            }
            let Some(rb) = self.world.bodies.get_mut(db.handle) else {
                continue;
            };
            if in_radius {
                // Awake in every case: only the first activation may go back to
                // sleep (settled authored pose), and only after its contact pass;
                // a body that has been simulated before must stay awake so it
                // cannot resume asleep mid-air.
                rb.set_body_type(RigidBodyType::Dynamic, true);
                if !wake && !db.ever_active {
                    self.awaiting_contact_pass.push(db.handle);
                }
                db.ever_active = true;
                // Reset interpolation to the resting pose so the body doesn't
                // appear to lerp from a stale previous frame on activation.
                let pose = *rb.position();
                db.prev_pose = pose;
                db.cur_pose = pose;
                db.active = true;
            } else {
                db.cur_pose = *rb.position();
                rb.set_body_type(RigidBodyType::Fixed, false);
                db.active = false;
            }
        }
    }

    /// Interpolated world poses of bodies that MOVED this frame, for the render
    /// side to rewrite into the instance buffer. Only glam types cross out — the
    /// rapier `Pose` stays inside `sim`.
    ///
    /// Sleeping bodies are skipped: their instance already holds the pose from
    /// their last awake frame, so re-uploading it every frame is pure waste —
    /// doing so for all resident bodies cost a large idle frame-rate regression.
    /// A push or a fresh activation wakes a body and it reappears here.
    pub fn dynamic_poses(&self, alpha: f32, out: &mut Vec<DynamicPose>) {
        for (&entity, db) in &self.dyn_bodies {
            if !db.active {
                continue;
            }
            let awake = self
                .world
                .bodies
                .get(db.handle)
                .is_some_and(|rb| !rb.is_sleeping());
            if !awake {
                continue;
            }
            out.push(DynamicPose {
                entity,
                translation: db
                    .prev_pose
                    .translation
                    .lerp(db.cur_pose.translation, alpha),
                rotation: db.prev_pose.rotation.slerp(db.cur_pose.rotation, alpha),
            });
        }
    }

    pub fn ragdoll_settings(&self) -> RagdollSettings {
        self.ragdolls.settings()
    }

    pub fn set_ragdoll_settings(&mut self, settings: RagdollSettings) {
        self.ragdolls.set_settings(settings);
    }

    pub fn ragdoll_poses(&mut self, out: &mut RagdollPoses) {
        self.ragdolls.collect_poses(&self.world, out);
    }

    pub fn republish_ragdoll(&mut self, entity: EntityId) {
        self.ragdolls.republish(entity);
    }

    pub fn ragdoll_has_pose(&self, entity: EntityId) -> bool {
        self.ragdolls.has_pose(entity)
    }

    pub fn disable_ragdoll_model(&mut self, mesh_path: &str) {
        if self.ragdolls.disable_model(&mut self.world, mesh_path) {
            self.dirty = true;
        }
    }

    pub fn set_kinematic_poses(&mut self, poses: &[KinematicPose]) {
        self.kinematic.set_poses(&mut self.world, poses);
    }

    /// Whether `body` is still in the world and kinematic.
    pub(in crate::sim) fn is_kinematic_body(&self, body: RigidBodyHandle) -> bool {
        self.world
            .bodies
            .get(body)
            .is_some_and(RigidBody::is_kinematic)
    }

    /// The kinematic body the collider `collider` belongs to; `None` for static and dynamic
    /// colliders and for the colliders of NPC bodies, which have no body.
    pub(in crate::sim) fn kinematic_body_of(
        &self,
        collider: ColliderHandle,
    ) -> Option<RigidBodyHandle> {
        let body = self.world.colliders.get(collider)?.parent()?;
        self.is_kinematic_body(body).then_some(body)
    }

    /// Records the motion of `body` across every physics step from now on, `None` stops it.
    pub(in crate::sim) fn watch_kinematic_body(&mut self, body: Option<RigidBodyHandle>) {
        self.kinematic.watch(body);
    }

    /// The motion the last physics step gave the watched `body`, once.
    pub(in crate::sim) fn take_kinematic_motion(
        &mut self,
        body: RigidBodyHandle,
    ) -> Option<BodyMotion> {
        self.kinematic.take_motion(body)
    }

    pub fn release_kinematic_poses(&mut self, entities: &[EntityId]) {
        self.kinematic.release_entities(entities);
    }

    pub fn release_all_kinematic_poses(&mut self) {
        self.kinematic.release_all();
    }

    /// Bodies currently simulating (within the radius). Computed on demand from
    /// the radius-bounded dynamic set, so it can't drift out of sync.
    pub fn active_dynamic_count(&self) -> usize {
        self.dyn_bodies.values().filter(|db| db.active).count()
    }

    /// Resident bodies that can simulate; pinned items do not count.
    pub fn dynamic_body_count(&self) -> usize {
        self.dyn_bodies.values().filter(|db| !db.pinned).count()
    }

    /// The collider count and position of the tracked body of `entity`, `None` without one.
    pub fn body_summary(&self, entity: EntityId) -> Option<(usize, Vec3)> {
        let body = self
            .world
            .bodies
            .get(self.dyn_bodies.get(&entity)?.handle)?;
        Some((body.colliders().len(), body.translation()))
    }

    /// Every body tracked by entity, pinned items included.
    #[cfg(test)]
    pub fn tracked_body_count(&self) -> usize {
        self.dyn_bodies.len()
    }
}

/// The shapes whose own pose is usable, so a corrupt baked shape costs that one collider rather
/// than the broad phase.
fn without_unsound_shapes(path: &str, shapes: Arc<Vec<CachedShape>>) -> Arc<Vec<CachedShape>> {
    if shapes
        .iter()
        .all(|cached| pose_is_sound(&cached.local_pose))
    {
        return shapes;
    }
    warn_once(&format!("collision: non-finite shape {path}"), || {
        format!("collision: {path} has a shape with a non-finite local pose; that shape is skipped")
    });
    Arc::new(
        shapes
            .iter()
            .filter(|cached| pose_is_sound(&cached.local_pose))
            .cloned()
            .collect(),
    )
}

/// REFRs with a dynamic weapon part, with the water properties of the first
/// such part: every part of such a REFR joins its body, also parts whose own
/// mesh is not dynamic, and the body takes its water properties from the
/// dynamic part whichever part ends up creating it.
fn compound_dynamic_entities(
    batch: &CellColliderBatch,
) -> HashMap<EntityId, Option<Arc<WaterBodyProps>>> {
    let mut entities = HashMap::new();
    for group in batch
        .objects
        .iter()
        .filter(|group| group.dynamic && group.ragdoll_sidecar.is_none())
    {
        let compound_entities = group
            .placements
            .iter()
            .filter(|placement| placement.part_local.is_some())
            .filter_map(|placement| placement.ref_key.as_deref().map(refr_entity_id));
        for entity in compound_entities {
            entities
                .entry(entity)
                .or_insert_with(|| group.water.clone());
        }
    }
    entities
}

/// Where a placement sits in the world and how its colliders are attributed.
struct PlacementSite {
    grid: CellGrid,
    refr_pose: Pose,
    tag: ColliderTag,
}

/// The ragdoll registration of a placement of a ragdoll-capable mesh, or why it
/// stays static: it must be addressable (form key), finite, unique, not disabled
/// by the renderer, and carry a successfully baked sidecar.
fn ragdoll_placement(
    group: &ObjectColliderGroup,
    placement: &Placement,
    site: PlacementSite,
    legacy_shapes: &Arc<Vec<CachedShape>>,
    bake: Option<&RagdollBake>,
    ragdolls: &RagdollManager,
) -> Result<RagdollPlacement, RagdollRejection> {
    let ref_key = placement
        .ref_key
        .clone()
        .ok_or(RagdollRejection::NoFormKey)?;
    if !(placement.is_finite() && placement.scale > 0.0) {
        return Err(RagdollRejection::BadTransform);
    }
    if ragdolls.is_model_disabled(&group.path) {
        return Err(RagdollRejection::ModelDisabled);
    }
    let entity = refr_entity_id(&ref_key);
    if ragdolls.contains(entity) {
        return Err(RagdollRejection::Duplicate);
    }
    let baked = match bake.ok_or(RagdollRejection::NotBaked)? {
        Ok(baked) => Arc::clone(baked),
        Err(reason) => return Err(RagdollRejection::BakeFailed(Arc::clone(reason))),
    };
    let authored = placement.ragdoll_pose.as_deref().and_then(|xrgd| {
        match authored_body_poses(&group.path, &baked.spec, xrgd, site.refr_pose, placement.scale) {
            Ok(poses) => Some(Arc::new(poses)),
            Err(error) => {
                warn_once(&format!("ragdoll-pose:{ref_key}"), || {
                    format!("ragdoll: {ref_key} ({}): authored pose unusable ({error}); using the rest pose", group.path)
                });
                None
            }
        }
    });
    Ok(RagdollPlacement {
        grid: site.grid,
        entity,
        mesh_path: group.path.clone(),
        ref_key,
        scale: placement.scale,
        refr_pose: site.refr_pose,
        tag: site.tag,
        legacy_shapes: Arc::clone(legacy_shapes),
        baked,
        authored,
    })
}

mod audit;
mod carried;
mod npc_colliders;
mod pass_sleep_state;
pub(super) mod pick;
mod sight;

#[cfg(test)]
mod authored_pose_tests;
#[cfg(test)]
mod rapier_sleep_contract_tests;
#[cfg(test)]
mod rifle_settle_tests;
#[cfg(test)]
pub(super) mod test_support;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod water_tests;

/// A form key ("001ED5:Fallout4.esm") as its 24-bit form id and its plugin; `None` outside that
/// scheme.
fn split_ref_key(ref_key: &str) -> Option<(u32, &str)> {
    let (hex, plugin) = ref_key.split_once(':')?;
    let form_id = u32::from_str_radix(hex, 16).ok()?;
    (form_id <= 0xFF_FFFF).then_some((form_id, plugin))
}
