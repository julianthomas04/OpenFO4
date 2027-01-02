use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use glam::{Mat3, Mat4, Vec3};
use tracing::{debug, error, info, info_span, warn};

use crate::anim::object_graph::model_index::GraphModels;
use crate::anim::{AnimationRig, JointIndex};
use crate::assets::AssetServer;
use crate::assets::db::DbClient;
use crate::assets::db::addon_nodes::AddonNodes;
use crate::assets::db::collision_layers::PlayerCollisionLayers;
use crate::assets::db::landscapes::Landscape;
use crate::assets::db::lights::Light;
use crate::assets::db::material_swaps::SwapEntry;
use crate::assets::db::placed_objects::PlacedObject;
use crate::assets::db::placed_primitives::PlacedPrimitive;
use crate::assets::layout::{TEXTURES_DIR, below_meshes, collision_manifest_path, texture_key};
use crate::assets::script_files::{InstalledScripts, ScriptPrefetch};
use crate::assets::types::animated_mesh::{AnimatedModel, LoadedModel, ModelAsset, ModelLoadError};
use crate::assets::types::effect_params::{EffectBlend, EffectParams, EnvParams};
use crate::assets::types::glb_key::glb_key;
use crate::assets::types::grass::CellGrass;
use crate::assets::types::grass_placement::GrassSettings;
use crate::assets::types::material_name::MaterialName;
use crate::assets::types::mesh::CpuMesh;
use crate::assets::types::model_extras::ModelExtras;
use crate::assets::types::model_repose::{
    NodeRepose, adjustments_by_name, file_of, parse_variant_path,
};
use crate::assets::types::terrain;
use crate::assets::types::texture::{self, TexturePayload};
use crate::assets::types::water_shader::WaterShaderToken;
use crate::assets::types::weapon_assembly::ModRow;
use crate::assets::world_settings::LoadedGrid;
use crate::audio::place::PlaceSnapshot;
use crate::audio::world_music_loader::seed_from_clock;
use crate::bethesda_space;
use crate::leveled_items::LeveledLists;
use crate::navmesh::{CellNavmeshes, NavMesh, NavResidency, NavWorld, build_meshes};
use crate::rendering::animated_objects::{ActivatorKind, AnimatedObjectEvent, AnimatedRefr};
use crate::rendering::broken_asset::{BrokenAsset, BrokenAssetSink, BrokenAssets};
use crate::rendering::cube_array::CubeArray;
use crate::rendering::drop_log::drop_in_world_line;
use crate::rendering::effects::geometry::{EffectInstance, EffectMeshData, RefractionInstance};
use crate::rendering::frustum::Aabb;
use crate::rendering::game_text::non_blank;
use crate::rendering::gpu_driven::{
    DRAW_BUCKET_COUNT, FALLBACK_MATERIAL_ID, FALLBACK_SLOT, GpuInstance, GpuTerrainInstance,
    INSTANCE_FLAGS_BLEND, INSTANCE_FLAGS_DECAL, INSTANCE_FLAGS_EFFECT, INSTANCE_FLAGS_HIDDEN_FX,
    INSTANCE_FLAGS_MARKER, INSTANCE_FLAGS_MULTIPLY, INSTANCE_FLAGS_TWO_SIDED, INSTANCE_FLAGS_WATER,
    InstanceBuffer, LEGACY_SURFACE, MaterialKey, MaterialRegistry, MaterialSlots, NO_SPLAT_LAYER,
    SPLAT_FALLBACK_LAYER, SlotChanges, SplatmapArray, SurfaceParams, TERRAIN_FLAGS_BAKED,
    TerrainInstanceBuffer, TextureArray, TextureHandle, potential_buckets,
};
use crate::rendering::gpu_slab::{GpuSlab, SlabElement};
use crate::rendering::grass::{GrassModelCache, GrassModels, GrassStage};
use crate::rendering::grass_streaming::GrassWorkerData;
use crate::rendering::mega_buffer::MegaBuffer;
use crate::rendering::placed_light::{
    GpuPlacedLight, LightBase, LightBaseError, LightPlacement, PlacedLight, PlacedLightError,
};
use crate::rendering::ragdoll_objects::{RagdollEvent, RagdollRefr, SkinPlan};
use crate::rendering::reveal_texture_check::Draw;
use crate::rendering::shadows::lamps::{
    ShadowInvalidations,
    source::{LampCandidate, LampKey, ShadowLampSource},
};
use crate::rendering::skinning::materials::CharacterGpuContext;
use crate::rendering::skinning::{MaterialOverride, PropLook};
use crate::rendering::texture_streaming::demand::{
    self, CameraMotion, DemandView, NO_DEMAND, ScreenView,
};
use crate::rendering::texture_streaming::material::{MaterialSource, build_gpu_material};
use crate::rendering::texture_streaming::read_failure::ReadFailure;
use crate::rendering::texture_streaming::readiness::{TextureReadiness, unready_textures, verdict};
use crate::rendering::texture_streaming::role::{Admission, admit_texture};
use crate::rendering::texture_streaming::{
    ResidencyPolicy, TextureResidency, residency, uv_density,
};
use crate::rendering::vertex::Vertex;
use crate::rendering::water::PlacedWater;

mod one_shot;
mod staging;
use crate::assets::pipboy_catalog::item_kind_of;
use crate::shared_cache::SharedCache;
use crate::sim::collision::{
    CellColliderBatch, CollisionMeta, PartLocal, PartShape, SidecarData, TerrainColliderSpec,
    TerrainCollision, load_manifest, load_sidecar_file, manifest_key,
};
use crate::sim::collision_box::CollisionBox;
use crate::sim::collision_repose::repose_shapes;
use crate::sim::inventory::ItemKind;
use crate::sim::{EntityId, PlayerPlace, SimCommand, refr_entity_id};
use crate::utils::{drop_off_thread, warn_once};
use crate::water_world::{LoadedCell, VolumeShapes};
use one_shot::OneShot;
use staging::{DeferredSpawn, Ring, StagedCell, Staging};

mod cell_collision;
mod cell_scripts;
use cell_collision::{CollisionGroups, CollisionPlacements, RefCollision, mesh_ref_collision};
pub(crate) use cell_scripts::ScriptData;
pub(crate) use cell_scripts::{
    BaseForm, CellScripts, EnableIndex, EnableOverlay, PersistentScripts, QuestScriptsRead,
    ScriptCellEvent, ScriptPlacement, native_type_of,
};
pub(crate) use script_visibility::VisibilityError;
mod effect_shapes;
pub(crate) use effect_shapes::{AddonAttachment, AttachmentKey};
use effect_shapes::{
    ObjectVisibility, ShapeClass, ShapeFacts, ShapeRoute, StoredAttachment, attachments_of,
    classify,
};
mod fire_hooks;
mod item_boxes;
use fire_hooks::{
    AddonLightSources, LightModelRef, LightSink, StoredParticleHost, particle_hosts_of,
    place_addon_lights,
};
pub(crate) use fire_hooks::{LightKey, ModelLight, ParticleHost};
use item_boxes::ItemBoxes;
#[cfg(test)]
mod catwalk_carry_real_install_tests;
mod load_pacing;
#[cfg(test)]
mod moving_cell_harness;
#[cfg(test)]
mod moving_collision_real_install_tests;
#[cfg(test)]
mod persistent_marker_boxes_real_install_tests;
mod physics_prebake;
#[cfg(test)]
mod pod_seat_collision_real_install_tests;
mod primitive_colliders;
#[cfg(test)]
mod respec_move_real_install_tests;
#[cfg(test)]
pub(crate) use physics_prebake::test_install;
pub(crate) use physics_prebake::{PrebakeProgress, prebake_install};
use primitive_colliders::{MarkerColliders, read_marker_primitives};
mod placeholders;
mod ref_model;
mod reference_lights;
#[cfg(test)]
mod reference_lights_tests;
mod row_poses;
mod script_placement_pose;
pub(crate) use script_placement_pose::PlacementPoseError;
mod script_visibility;
mod weapons;
mod world_edits;
use load_pacing::{IntegrationProgress, LoadFrameMeter, integration_must_stop};
use placeholders::{Placeholders, ROLL_SEED_VAR, RollState, read_leveled_lists, session_roll_seed};
use ref_model::{MeshRef, RefModel, Rolls, spawns, walk_refs};
use reference_lights::{LightWrite, RefLights};
use weapons::{
    BodyKind, WeaponAssemblies, WeaponBase, WeaponRecords, WeaponRefr, WeaponSinks,
    add_weapon_parts, trace_enabled,
};
pub(crate) use world_edits::{
    AbandonedDrop, DroppedItemSpec, ItemBoxError, LockData, PlacedContainer, PlacedItem,
    SpawnItemError, WorldItemError, dropped_item_rotation,
};
use world_edits::{
    CellEdits, ContainerCells, ItemBaseRole, PendingHide, PendingHides, RuntimeRefKeys,
    checked_drop, drop_admission, drop_owner, item_base_role, join_drop, placed_item,
    register_command, rotation_z_from_yaw, take_item,
};

/// The registration of a full cell's colliders with the cell's edits; `None` for a cell that
/// has no colliders.
fn cell_registration(grid: (i32, i32), res: &mut CellResources) -> Option<SimCommand> {
    let CellResources {
        collider_payload,
        edits,
        ..
    } = res;
    collider_payload
        .as_ref()
        .map(|authored| register_command(grid, authored, edits))
}

const CELL_SIZE_BETH: f32 = 4096.0;
pub(crate) const SCALE: f32 = bethesda_space::UNITS_TO_ENGINE;
/// Path substring (case-insensitive) of the textures whose demand is traced.
const TEX_TRACE_ENV: &str = "OPENFO4_TEX_TRACE";
const TEX_TRACE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);
const TEX_TRACE_MAX_LINES: usize = 20;
pub const CELL_SIZE_WORLD: f32 = CELL_SIZE_BETH * SCALE;
// The sim derives cell grids from positions with its own copy of this value.
const _: () = assert!(CELL_SIZE_WORLD == crate::sim::CELL_SIZE_WORLD);
pub(crate) const STREAM_RADIUS: i32 = 8;
/// The largest `uGridsToLoad` side the resident cells cover; a larger INI value is clamped.
pub(crate) const MAX_GRIDS_TO_LOAD: u32 = 2 * STREAM_RADIUS.unsigned_abs() + 1;
// Splat layers are only consumed by the full ring plus LOD cells without a
// baked level-4 tile; keep that count within the 2048-layer splatmap array.
// Overflow degrades gracefully (fallback layer + warning) but renders wrong
// splats.
const LOD_RADIUS: i32 = 35;

/// How aggressively cells are prepared and integrated.
///
/// `Streaming` is the gameplay mode: one active worker, one integrated cell
/// per frame, the 8 MB upload budget — tuned for hitch-free frame pacing.
/// `Loading` is for behind loading screens: the whole worker pool pulls
/// requests and the integrate/upload budgets open up — tuned to fill the
/// world as fast as the machine allows. The engine boots in Loading for the
/// initial spawn and drops to Streaming when `SPAWN_COMPLETE` fires, unless
/// pinned by `OPENFO4_LOAD_MODE=streaming|loading` or the debug-menu toggle.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum LoadMode {
    Streaming,
    Loading,
}

impl LoadMode {
    fn label(self) -> &'static str {
        match self {
            LoadMode::Streaming => "streaming",
            LoadMode::Loading => "loading",
        }
    }
}

/// Loading-mode integrate budget. Early spawn frames are byte-budget bound
/// (every texture fresh), late frames are cell-count bound (warm cells cost
/// ~nothing) — 32 keeps the warm tail from capping below worker throughput
/// (~1000 cells/s at ~60 fps needs >16/frame).
const LOADING_CELLS_PER_FRAME: usize = 32;

/// Loading-mode upload budget. Behind a loading screen frame pacing doesn't
/// matter, and what does matter is amortization: early integrate frames pay
/// fixed per-frame costs (material bind-group rebuild over every resident
/// view while the slot high-water grows) regardless of how many cells land,
/// so fewer, denser frames integrate strictly faster. At 64 MB the first
/// seconds managed only ~2-3 fresh-texture cells per frame against the
/// 16-cell budget (measured 2026-06-12, `logs/bench_cpf`).
const LOADING_UPLOAD_BUDGET_BYTES: u64 = 256 * 1024 * 1024;

/// REFR-level classification of placed effect models for the debug "Show FX"
/// toggle: base records whose model lives under `Effects\` (mist and fog cards,
/// god-ray and light-beam cones, steam, drips), except `Effects\DecalsPlaced\`,
/// which is ordinary scorch and stain decal geometry. The only placed FX outside
/// `Effects\` are the `Water\FXWaterfall*` movable statics, caught by the fx
/// filename prefix, which applies to movable statics only (`fx_filename_rule`):
/// STAT fx-named lookalikes like `Interiors\...\IBeam01` are real geometry.
/// Per-shape effect classification is `MaterialName::is_hidden_effect_shape`.
fn is_fx_model(model_path: &str, fx_filename_rule: bool) -> bool {
    let lowered = model_path.to_ascii_lowercase().replace('/', "\\");
    let below = below_meshes(&lowered);
    if let Some(rest) = below.strip_prefix("effects\\") {
        !rest.starts_with("decalsplaced\\")
    } else {
        fx_filename_rule
            && below
                .rsplit('\\')
                .next()
                .is_some_and(|file| file.starts_with("fx"))
    }
}

struct BaseObjectInfo {
    model_path: String,
    is_marker: bool,
    /// Placed effect model (see `is_fx_model`): hidden unless the debug "Show FX"
    /// toggle shows it.
    is_fx: bool,
    lod_model_path: Option<String>,
    has_distant_lod: bool,
    /// Door, container, activator or furniture base: activatable once its model animates.
    interactable: bool,
    kind: ActivatorKind,
    /// WATR form key of a water activator (`ACTI.WNAM`): its water shapes draw with it.
    water_type: Option<Arc<str>>,
    /// Set for a weapon: the REFR draws and collides as the assembly of its
    /// default mods instead of the single model at `model_path`.
    weapon: Option<Arc<WeaponBase>>,
    /// An item base the player can take: its placed references become `PlacedItem`s.
    pickable: bool,
    /// A container base: its placed references become `PlacedContainer`s.
    container: bool,
}

/// The texture cache key of a terrain layer diffuse, which is also its path below the
/// asset root.
fn terrain_layer_texture_key(path: &str) -> String {
    format!("{TEXTURES_DIR}/{path}")
}

enum CellRequest {
    Full {
        gx: i32,
        gy: i32,
        worldspace: String,
        epoch: u64,
    },
    Lod {
        gx: i32,
        gy: i32,
        worldspace: String,
        epoch: u64,
    },
    /// A single interior cell, resolved by `form_key` (interiors have no grid or
    /// worldspace). `grid` is the synthetic bookkeeping key the result
    /// integrates under (the interior's anchor grid); the streamer holds
    /// `current_cell` there so the one cell stays in the collision ring.
    Interior {
        cell_form_key: String,
        grid: (i32, i32),
        epoch: u64,
    },
    /// One object that exists only at runtime (a dropped item), built as a one-object payload
    /// for the resident cell that owns it.
    RuntimeObject(RuntimeObjectRequest),
}

struct RuntimeObjectRequest {
    spec: DroppedItemSpec,
    ref_key: String,
    /// The owning cell, and its residency when the request was made.
    grid: (i32, i32),
    residency: u64,
    epoch: u64,
}

/// A dropped stack the cell workers are still building.
struct PendingDrop {
    ref_key: String,
    spec: DroppedItemSpec,
}

/// The one-object payload of a `RuntimeObjectRequest`, to be appended to its owning cell.
struct RuntimeObjectResult {
    entity: EntityId,
    residency: u64,
    payload: CellLoadResult,
}

/// The interior cell request could not reach the cell workers: their request channel is closed.
#[derive(Debug, thiserror::Error)]
#[error("interior cell {cell_form_key} request not sent: the cell worker channel is closed")]
pub struct InteriorRequestError {
    pub cell_form_key: String,
}

/// Marks `grid` pending and sends its interior request; a failed send leaves `grid` not
/// pending so the streamer never waits for a cell that was never requested.
fn request_interior(
    tx: &crossbeam_channel::Sender<CellRequest>,
    pending: &mut HashSet<(i32, i32)>,
    cell_form_key: &str,
    grid: (i32, i32),
    epoch: u64,
) -> Result<(), InteriorRequestError> {
    pending.insert(grid);
    tx.send(CellRequest::Interior {
        cell_form_key: cell_form_key.to_string(),
        grid,
        epoch,
    })
    .map_err(|_| {
        pending.remove(&grid);
        InteriorRequestError {
            cell_form_key: cell_form_key.to_string(),
        }
    })
}

impl CellRequest {
    /// Worldspace generation this request belongs to (see
    /// [`WorldStreamer::epoch`]). A worker drops a pulled request whose epoch
    /// no longer matches the shared epoch instead of doing its work.
    fn epoch(&self) -> u64 {
        match self {
            CellRequest::Full { epoch, .. }
            | CellRequest::Lod { epoch, .. }
            | CellRequest::Interior { epoch, .. } => *epoch,
            CellRequest::RuntimeObject(request) => request.epoch,
        }
    }
}

enum WorkerResponse {
    Full(CellLoadResult),
    Lod(CellLoadResult),
    RuntimeObject(RuntimeObjectResult),
}

/// A GLB submesh parsed and ready for upload, with its local-space AABB and
/// material computed once at parse time (not per placed instance, not per
/// cell integration).
struct PreparedSubMesh {
    /// Mega-buffer key `{path}#{submesh index}`, built once on the worker.
    mega_key: Arc<str>,
    mesh: CpuMesh,
    local_aabb: Option<Aabb>,
    /// World units one UV unit spans on this submesh in local space (infinite
    /// without usable UVs, which asks for full detail). Computed once at parse
    /// time; texture demand scales it by each placement's scale.
    world_per_uv: f32,
    material: SubMeshMaterial,
    /// Present for parts of an animated model: the vertices are in the owning
    /// node's space and the node's joint places them.
    anim: Option<PartAnim>,
    /// The renderer that draws the submesh: effect and refraction shapes are
    /// not uploaded to the object buffers.
    route: ShapeRoute,
}

/// A model file parsed for placement: its submeshes plus the node-level extras.
struct PreparedModel {
    submeshes: Vec<PreparedSubMesh>,
    extras: ModelExtras,
}

impl PreparedModel {
    fn of_submeshes(submeshes: Vec<PreparedSubMesh>) -> Self {
        Self {
            submeshes,
            extras: ModelExtras::default(),
        }
    }

    /// Whether placing the model does anything: it has geometry or node extras.
    fn has_content(&self) -> bool {
        !self.submeshes.is_empty() || !self.extras.is_empty()
    }
}

impl std::ops::Deref for PreparedModel {
    type Target = [PreparedSubMesh];

    fn deref(&self) -> &[PreparedSubMesh] {
        &self.submeshes
    }
}

/// Where a part of an animated model sits in its skeleton.
struct PartAnim {
    rig: Arc<AnimationRig>,
    joint: JointIndex,
    /// The node's rest transform in model space; placing the part at rest.
    rest_in_model: Mat4,
}

impl PartAnim {
    /// Whether any clip can move the part.
    fn is_moving(&self) -> bool {
        self.rig.is_moving(self.joint)
    }
}

/// Parsed form of a GLB submesh's material name (the converter's
/// "diffuse|normal[|alpha tokens][|ts][|src:...]" contract). Parsed once on
/// the worker at GLB parse time: integration never re-parses strings, and the
/// worker knows exactly which DDS files to pre-read. The path strings are the
/// texture cache/refcount keys the main thread uses — single construction
/// site (material-swap overrides clone this struct with replaced paths, built
/// from installer-resolved entries — see `compute_swap_overrides`).
struct SubMeshMaterial {
    diffuse_path: Option<String>,
    normal_path: Option<String>,
    specular_path: Option<String>,
    glow_path: Option<String>,
    surface: SurfaceParams,
    alpha_cutoff: f32,
    alpha_mult: f32,
    is_blend: bool,
    two_sided: bool,
    /// Coplanar overlay decal ("decal" material token, from BGSM/BGEM
    /// bDecal/bDepthBias). Routed into a depth-biased draw bucket so it wins the
    /// depth test against the surface it sits on instead of z-fighting it.
    is_decal: bool,
    /// Untextured blend shape without effect parameters: CK helper meshes
    /// (`AttachRef` platform/rotate helpers, teleport and spline markers, the
    /// "`VisibilityEditorMarker`" boxes baked into 46 plant NIFs). Treated as
    /// marker geometry: hidden by default, revealed by the "Show markers"
    /// toggle, like the CK's M key. Effect shapes are never helpers.
    is_helper_shape: bool,
    /// Effect-shader parameters (BGEM glass, inline effect shapes); effect
    /// shapes always draw.
    effect: Option<EffectParams>,
    /// Environment reflection (BGEM or BGSM with environment mapping).
    env: Option<EnvParams>,
    /// `BSWaterShaderProperty` shape ("water" material token): drawn by the
    /// water stage, never by the object buckets, and not toggleable FX.
    water: Option<WaterShaderToken>,
    /// `fx` token: an effect-shader shape (water shapes included).
    is_effect_shader: bool,
    /// `eff` token: the converter wrote effect extras for this shape.
    has_effect_key: bool,
    /// `refr` token: a heat-haze shape.
    is_refraction: bool,
    /// Set from the shape's route at parse time; overrides the hidden-effect rule.
    object_visibility: ObjectVisibility,
    /// Normalized census key of the BGSM/BGEM this material came from
    /// ("materials/.../foo.bgsm", the "src:" name token). Material-swap
    /// entries match against this; None for inline-texture shapes, which no
    /// swap can target.
    source_material: Option<String>,
    /// Cached `gpu_key`: built on the worker at parse time so integration
    /// only hashes it.
    gpu_key: std::sync::OnceLock<Option<MaterialKey>>,
}

/// Manual `Clone`: the cached `gpu_key` is derived from the other fields, so a
/// clone (which callers may then mutate, e.g. swapped paths) starts with an
/// empty cache instead of inheriting a key that could be stale.
impl Clone for SubMeshMaterial {
    fn clone(&self) -> Self {
        Self {
            diffuse_path: self.diffuse_path.clone(),
            normal_path: self.normal_path.clone(),
            specular_path: self.specular_path.clone(),
            glow_path: self.glow_path.clone(),
            surface: self.surface,
            alpha_cutoff: self.alpha_cutoff,
            alpha_mult: self.alpha_mult,
            is_blend: self.is_blend,
            two_sided: self.two_sided,
            is_decal: self.is_decal,
            is_helper_shape: self.is_helper_shape,
            effect: self.effect.clone(),
            env: self.env.clone(),
            water: self.water,
            is_effect_shader: self.is_effect_shader,
            has_effect_key: self.has_effect_key,
            is_refraction: self.is_refraction,
            object_visibility: self.object_visibility,
            source_material: self.source_material.clone(),
            gpu_key: std::sync::OnceLock::new(),
        }
    }
}

impl SubMeshMaterial {
    fn source(&self) -> MaterialSource<'_> {
        MaterialSource {
            diffuse: self.diffuse_path.as_deref(),
            normal: self.normal_path.as_deref(),
            specular: self.specular_path.as_deref(),
            glow: self.glow_path.as_deref(),
            surface: &self.surface,
            effect: self.effect.as_ref(),
            env: self.env.as_ref(),
        }
    }

    /// `None` for shapes without a diffuse map that are not effect shapes: they
    /// draw the magenta fallback material.
    fn gpu_key(&self) -> Option<&MaterialKey> {
        self.gpu_key.get_or_init(|| self.source().key()).as_ref()
    }
}

/// Blend routing flags of a material: `BLEND`, plus `MULTIPLY` for a
/// multiplicative effect. Additive and alpha blends share the plain blend route.
fn blend_flags(mat: &SubMeshMaterial) -> u32 {
    if !mat.is_blend {
        return 0;
    }
    let multiplies = mat
        .effect
        .as_ref()
        .is_some_and(|effect| effect.blend == EffectBlend::Multiply);
    INSTANCE_FLAGS_BLEND
        | if multiplies {
            INSTANCE_FLAGS_MULTIPLY
        } else {
            0
        }
}

impl SubMeshMaterial {
    /// See `MaterialName::is_hidden_effect_shape`; the shape's route can override the rule.
    fn is_hidden_effect_shape(&self) -> bool {
        match self.object_visibility {
            ObjectVisibility::Hidden => true,
            ObjectVisibility::Drawn => false,
            ObjectVisibility::ByMaterialRule => MaterialName::hides_effect_shape_by_default(
                self.effect.is_some(),
                self.water.is_some(),
                self.source_material.as_deref(),
            ),
        }
    }
}

/// The visibility class of one instance: a marker (hidden unless "Show
/// markers"), hidden FX (hidden unless "Show FX"; an FX model or a non-BGEM
/// effect shape), or plain geometry. Marker semantics win over FX.
fn visibility_flag(placement_is_marker: bool, placement_is_fx: bool, mat: &SubMeshMaterial) -> u32 {
    if placement_is_marker || mat.is_helper_shape {
        INSTANCE_FLAGS_MARKER
    } else if placement_is_fx || mat.is_hidden_effect_shape() {
        INSTANCE_FLAGS_HIDDEN_FX
    } else {
        0
    }
}

/// Every instance flag a material determines on its own; the visibility class
/// also depends on the placement and is added by the caller.
fn material_instance_flags(mat: &SubMeshMaterial) -> u32 {
    let mut flags = blend_flags(mat);
    if mat.two_sided {
        flags |= INSTANCE_FLAGS_TWO_SIDED;
    }
    if mat.is_decal {
        flags |= INSTANCE_FLAGS_DECAL;
    }
    if mat.effect.is_some() {
        flags |= INSTANCE_FLAGS_EFFECT;
    }
    flags
}

impl SubMeshMaterial {
    /// An untextured blend shape without effect parameters is a CK helper,
    /// whose marker semantics win; every effect shape draws.
    fn from_name(name: MaterialName) -> Self {
        let is_helper_shape = name.is_helper_shape();
        Self {
            diffuse_path: name.diffuse_path,
            normal_path: name.normal_path,
            specular_path: name.specular_path,
            glow_path: name.glow_path,
            surface: name.surface,
            alpha_cutoff: name.alpha_cutoff,
            alpha_mult: name.alpha_mult,
            is_blend: name.is_blend,
            two_sided: name.two_sided,
            is_decal: name.is_decal,
            is_helper_shape,
            effect: name.effect,
            env: name.env,
            water: name.water,
            is_effect_shader: name.is_effect,
            has_effect_key: name.effect_key.is_some(),
            is_refraction: name.is_refraction,
            object_visibility: ObjectVisibility::ByMaterialRule,
            source_material: name.source_material,
            gpu_key: std::sync::OnceLock::default(),
        }
    }

    /// Decode a GLB material name. `None` (and the empty segments of a present
    /// name) mean "no texture", not a name to synthesize from — the magenta
    /// `material_id` 0 fallback is deliberate for marker gizmos. A name that
    /// fails to decode is logged once and also renders the magenta fallback.
    fn parse(name: Option<&str>) -> Self {
        let Some(name) = name else {
            return Self::from_name(MaterialName::untextured());
        };
        match MaterialName::parse(name) {
            Ok(decoded) => Self::from_name(decoded),
            Err(e) => {
                crate::utils::warn_once(name, || {
                    format!("material name '{name}' is invalid: {e}; using the fallback material")
                });
                Self::from_name(MaterialName::untextured())
            }
        }
    }
}

/// The worker's reads of a cell's textures (see `CellLoadResult::textures`).
type Prereads = HashMap<String, Result<Arc<TexturePayload>, ReadFailure>>;

/// All placements of one (mesh path, material swap) combination within a
/// cell, sharing the parsed data. Variants of one mesh split into separate
/// groups but share geometry: mega-buffer slots, AABBs, and colliders are
/// keyed by path alone — only the per-instance material differs.
struct PreparedMeshGroup {
    /// Model path relative to the asset root.
    model_path: Arc<str>,
    submeshes: Arc<PreparedModel>,
    transforms: Vec<Mat4>,
    /// Part-to-weapon matrix per transform for the parts of assembled weapons;
    /// empty when every transform is a plain placement.
    locals: Vec<Mat4>,
    /// Editor-only marker placements (hidden unless the debug toggle is on).
    is_marker: bool,
    /// Placed effect models (hidden unless the debug "Show FX" toggle is on).
    is_fx: bool,
    /// WATR of the water shapes of this mesh (the placed activator's `WNAM`).
    water_type: Option<Arc<str>>,
    /// The collision of a water mesh: the volume its water fills.
    water_volume: Option<Arc<VolumeShapes>>,
    /// Material-swap overrides, one slot per submesh (empty when the group
    /// has no swap). None = the submesh keeps its GLB material.
    overrides: Vec<Option<SubMeshMaterial>>,
    /// Havok-dynamic clutter: each transform becomes a rapier rigid body, and
    /// its render instances are rewritten every frame from the body pose.
    dynamic: bool,
    /// The mesh's sidecar describes a ragdoll: its rows are tracked per entity
    /// so the skinned replacement can hide and restore them.
    ragdoll: bool,
    /// Per-transform REFR entity id (parallel to `transforms`) of a full-detail cell, empty for
    /// LOD cells. Keys the rows of every reference (`CellResources::ref_rows`) and, for
    /// dynamic, ragdoll and animated meshes, the dynamic-instance row map so a pose maps back to
    /// its instance slots.
    entities: Vec<Option<EntityId>>,
}

/// Worker output: everything CPU-heavy (`SQLite`, GLB parse, terrain mesh
/// build, DDS read+parse) already done; the main thread only uploads and does
/// bookkeeping.
struct CellLoadResult {
    grid: (i32, i32),
    /// Worldspace generation this result was produced for, copied from its
    /// request. The main thread drops results whose epoch no longer matches
    /// (a worker was mid-cell when the worldspace switched): grid coords are
    /// per-worldspace, so a stale (gx,gy) must never integrate as the new
    /// worldspace's cell at the same grid.
    epoch: u64,
    terrain: Option<terrain::TerrainCellCpu>,
    meshes: Vec<PreparedMeshGroup>,
    /// Procedural grass per grass type, empty for LOD and interior cells.
    grass: Vec<CellGrass>,
    /// The parsed models `grass` places, prepared on the worker.
    grass_models: GrassModels,
    /// Placed lights of the cell, empty for LOD cells.
    lights: Vec<GpuPlacedLight>,
    /// The indices into lights of the lights each reference placed.
    ref_lights: RefLights,
    /// The shadow-type lights among `lights`.
    shadow_lamps: Vec<ShadowLampSource>,
    /// The lights among `lights` whose record names a light model.
    light_models: Vec<LightModelRef>,
    /// How many of `lights` are the lights of addon nodes.
    addon_lights: u32,
    /// Static collision specs for the sim, built alongside the meshes.
    /// Always `None` for LOD cells (distant shells never collide).
    colliders: Option<Arc<CellColliderBatch>>,
    /// Pre-baked rapier shapes for `colliders` (sim-opaque; see `sim::bake`).
    baked_colliders: Option<crate::sim::bake::BakedCellColliders>,
    /// Activatable animated REFRs of the cell, handed to the animation runtime
    /// when the cell integrates. Always empty for LOD cells.
    animated_refs: Vec<AnimatedRefr>,
    /// Ragdoll-capable REFRs of the cell, handed to the ragdoll runtime when
    /// the cell integrates. Always empty for LOD cells.
    ragdoll_refs: Vec<RagdollRefr>,
    /// Pre-read mips for every texture this cell needs, keyed by the exact
    /// cache/refcount path strings the main thread uses. The worker reads only
    /// the mips the cell's distance calls for. `Ok` = read and ready to
    /// upload; `Err` = the worker tried and failed (the main thread must NOT
    /// probe the disk again): a missing file was warned about, a broken one is
    /// for the main thread to report; key absent = the worker believed it
    /// GPU-resident (main thread: `try_add_ref`, placeholder plus async load on
    /// the rare release race).
    textures: Prereads,
    /// Navigation meshes of the cell, decoded and indexed on the worker. Empty for LOD cells.
    navmeshes: Vec<NavMesh>,
    /// Why a LOD cell's data could not be read; the main thread reports it as broken. Always
    /// `None` for full and interior cells, and for a grid the worldspace has no cell at.
    load_failure: Option<String>,
    /// Pick-upable placed references that got a body. Always empty for LOD cells.
    items: Vec<PlacedItem>,
    /// The script data of the cell's references; `None` for LOD cells and without script tables.
    scripts: Option<Arc<CellScripts>>,
    /// Placed containers the player can look into. Always empty for LOD cells.
    containers: Vec<PlacedContainer>,
    /// The primitives of the cell's collision markers, read before assembly; assembly builds
    /// their colliders. Empty for LOD cells and dropped objects.
    marker_primitives: HashMap<String, PlacedPrimitive>,
}

impl CellLoadResult {
    fn empty(grid: (i32, i32), epoch: u64) -> Self {
        Self {
            grid,
            epoch,
            terrain: None,
            meshes: Vec::new(),
            grass: Vec::new(),
            grass_models: GrassModels::new(),
            lights: Vec::new(),
            ref_lights: RefLights::default(),
            shadow_lamps: Vec::new(),
            light_models: Vec::new(),
            addon_lights: 0,
            colliders: None,
            baked_colliders: None,
            animated_refs: Vec::new(),
            ragdoll_refs: Vec::new(),
            textures: HashMap::new(),
            navmeshes: Vec::new(),
            load_failure: None,
            items: Vec::new(),
            scripts: None,
            containers: Vec::new(),
            marker_primitives: HashMap::new(),
        }
    }
}

/// Where the placements of a requested cell come from.
enum CellSource<'a> {
    Exterior { worldspace: &'a str },
    Interior { cell_form_key: &'a str },
}

/// All placed instances of one mega-buffer slot within a cell. Keeping the
/// key alongside the instances lets the streamer re-patch the baked
/// offsets after a mega-buffer compaction.
struct CellObjectGroup {
    mega_key: Arc<str>,
    instances: Vec<GpuInstance>,
}

/// One water instance of a cell: where it sits in `CellResources::object_groups`
/// (so a mega-buffer remap that patches the instances patches the water draw
/// too) and what shades it.
struct WaterRef {
    group: usize,
    instance: usize,
    water_type: Option<Arc<str>>,
    volume: Option<Arc<VolumeShapes>>,
    shader: WaterShaderToken,
}

/// Where one dynamic REFR's instances live within a cell, so the per-frame
/// pose readback can rewrite them. One row per (submesh × this REFR) instance.
struct DynRow {
    /// Index into `CellResources.object_groups`.
    group_idx: usize,
    /// Index within that group's `instances` (== the placement's index).
    instance_idx: usize,
    /// The submesh's local-space AABB, re-transformed each frame so the GPU
    /// cull bounds track the moving body (None = the 1-unit fallback box).
    local_aabb: Option<Aabb>,
    /// The placement's uniform scale, recomposed with the body's
    /// translation/rotation (rapier poses carry no scale).
    scale: f32,
    /// Where the row sits within its REFR (a weapon part), composed after the
    /// body pose; identity for every other row.
    local: Mat4,
    /// Joint placing the row under a skeletal (animated) pose; `None` for
    /// rigid-body rows.
    joint: Option<JointIndex>,
    /// World matrix last written to the instance buffer; NaN until the first
    /// write so the first pose always lands. A transform within `POSE_EPS_*` of
    /// this one is skipped (no GPU write, no shadow invalidation).
    last_transform: Mat4,
}

/// Translation delta (engine units) below which a dynamic pose is unchanged.
const POSE_EPS_TRANSLATION: f32 = 0.01;
/// Per-element delta of the scale-rotation basis below which it is unchanged.
const POSE_EPS_BASIS: f32 = 1e-3;

/// Flattened slab base offset of each object group within a cell. The instance
/// slab is `object_groups` concatenated in group order — the same order
/// `upload_cell_instances` flattens and `repack_instances` rebuilds — so the
/// slot of group `g`'s instance `i` is `instance_range.offset + base[g] + i`.
/// Single source for that layout so the per-frame dynamic-pose rewrite can't
/// drift from how the slab is actually packed.
/// Fixes a staged cell's group offsets, through which the pose readback resolves its rows
/// before promotion uploads them.
fn index_staged_rows(res: &mut CellResources) {
    res.group_base = group_base_offsets(&res.object_groups);
}

fn group_base_offsets(groups: &[CellObjectGroup]) -> Vec<u32> {
    let mut base = Vec::with_capacity(groups.len());
    let mut acc = 0u32;
    for g in groups {
        base.push(acc);
        acc += g.instances.len() as u32;
    }
    base
}

type PersistentBuckets = HashMap<(i32, i32), Vec<PlacedObject>>;
/// (mesh path, `is_marker`, `is_fx`, material swap, water type, is weapon part).
/// Weapon parts group apart from plain placements of the same mesh: their rows
/// follow the weapon's body even when the part's own mesh has no collision.
type GroupKey = (String, bool, bool, Option<String>, Option<Arc<str>>, bool);

/// The placements of one mesh group: world transforms, the parallel REFR
/// entity ids, and for weapon parts the parallel part-to-weapon matrices.
#[derive(Default)]
struct GroupInstances {
    transforms: Vec<Mat4>,
    entities: Vec<Option<EntityId>>,
    /// Empty while no placement is a weapon part (identity for every one then).
    locals: Vec<Mat4>,
}

impl GroupInstances {
    fn push(&mut self, transform: Mat4, entity: Option<EntityId>, local: Option<Mat4>) {
        if let Some(local) = local {
            self.locals.resize(self.transforms.len(), Mat4::IDENTITY);
            self.locals.push(local);
        } else if !self.locals.is_empty() {
            self.locals.push(Mat4::IDENTITY);
        }
        self.transforms.push(transform);
        self.entities.push(entity);
    }
}

/// World-space AABB of a mesh's local AABB under `transform` (its 8 transformed
/// corners), or a 1-unit box at the transform origin when the mesh has none.
/// Shared by the initial instance build and the per-frame dynamic-pose rewrite
/// so the GPU cull bounds match in both paths.
fn world_aabb(local: Option<&Aabb>, transform: &Mat4) -> ([f32; 3], [f32; 3]) {
    if let Some(aabb) = local {
        let mut wmin = Vec3::splat(f32::INFINITY);
        let mut wmax = Vec3::splat(f32::NEG_INFINITY);
        for c in &aabb.corners() {
            let w = transform.transform_point3(*c);
            wmin = wmin.min(w);
            wmax = wmax.max(w);
        }
        (wmin.to_array(), wmax.to_array())
    } else {
        let p = transform.w_axis;
        (
            [p.x - 1.0, p.y - 1.0, p.z - 1.0],
            [p.x + 1.0, p.y + 1.0, p.z + 1.0],
        )
    }
}

/// The placements of one object group a demand source covers.
struct SourcePlacements {
    /// Index into `CellResources::object_groups`; its instances carry the
    /// world AABBs.
    group: usize,
    /// Start of the group's per-instance scales in `CellResources::placement_scales`.
    scales_start: usize,
}

/// One submesh (or terrain cell) and the textures it samples: everything a
/// demand pass needs, so a pass allocates nothing.
struct DemandSource {
    /// Range of `CellResources::texture_refs` this source acquired.
    textures: std::ops::Range<usize>,
    /// World units one UV unit spans on it, before placement scale.
    world_per_uv: f32,
    /// Union of the world AABBs of everything that uses the textures, and the
    /// largest placement scale: together an upper bound of the demand, cheap
    /// enough to test before walking the placements.
    bounds_min: Vec3,
    bounds_max: Vec3,
    max_scale: f32,
    /// `None`: one box (a terrain cell), `bounds_*` is its footprint.
    placements: Option<SourcePlacements>,
}

/// Largest scale a placement transform applies along any axis.
fn max_axis_scale(transform: &[[f32; 4]; 4]) -> f32 {
    let axis_length_squared = |c: usize| {
        transform[c][0] * transform[c][0]
            + transform[c][1] * transform[c][1]
            + transform[c][2] * transform[c][2]
    };
    axis_length_squared(0)
        .max(axis_length_squared(1))
        .max(axis_length_squared(2))
        .sqrt()
}

/// Demand a submesh places on its textures: the strongest over all its
/// placements (world AABB min, max and scale), each judged at the nearest point
/// of its AABB.
fn placements_demand(
    view: &DemandView,
    world_per_uv: f32,
    placements: impl Iterator<Item = ([f32; 3], [f32; 3], f32)>,
) -> f32 {
    placements
        .map(|(min, max, scale)| {
            view.pixels_per_uv(Vec3::from(min), Vec3::from(max), world_per_uv * scale)
        })
        .fold(NO_DEMAND, f32::max)
}

/// Everything a resident cell owns on the GPU side. Releasing these (and only
/// these) on unload is what keeps instance/mega/texture memory bounded.
#[derive(Default)]
struct CellResources {
    /// Unique per integration, so a lamp key never outlives its cell.
    residency: u64,
    /// Union of the cell's object and terrain AABBs: where its shadow casters
    /// are.
    caster_bounds: Option<Aabb>,
    /// One group per successful `mega.allocate()` call; releases balance the
    /// per-allocate refcount bumps.
    object_groups: Vec<CellObjectGroup>,
    /// Flattened slab offset of each `object_groups` entry (see
    /// `group_base_offsets`); fixed once the cell's groups are built.
    group_base: Vec<u32>,
    /// This cell's (offset, count) slab range in the object instance buffer:
    /// the `object_groups` instances flattened in group order. None for cells
    /// with no instances or whose slab allocation failed (the scheduled
    /// repack assigns those a range).
    instance_range: Option<(u32, u32)>,
    /// CPU mirror of the cell's placed lights, kept so a light-slab repack can
    /// rebuild the slab. Empty for LOD cells.
    lights: Vec<GpuPlacedLight>,
    /// The indices into lights of the lights each reference placed.
    ref_lights: RefLights,
    /// The grid this cell registered its references under in `WorldStreamer::entity_cell`, so
    /// retiring it never forgets a reference another grid owns.
    reference_grid: Option<(i32, i32)>,
    /// This cell's (offset, count) slab range in the placed-light buffer. None
    /// for cells without lights or whose allocation failed (the scheduled
    /// light repack assigns those a range).
    light_range: Option<(u32, u32)>,
    /// The shadow-type lights among `lights`.
    shadow_lamps: Vec<ShadowLampSource>,
    /// The lights among `lights` whose record names a light model.
    light_models: Vec<LightModelRef>,
    terrain: Option<GpuTerrainInstance>,
    /// Lowest terrain vertex of a full-detail cell (engine units): the land
    /// height the cell water rule compares the water height against.
    land_lowest_y: Option<f32>,
    terrain_mega_key: Option<String>,
    /// The cell's splatmaps, by their keys in the splatmap array.
    splat_keys: Vec<String>,
    /// One entry per successful texture acquire (diffuse, normal, layers).
    texture_refs: Vec<TextureHandle>,
    /// Which of `texture_refs` each submesh or terrain cell uses and where;
    /// what every texture demand pass iterates.
    demand_sources: Vec<DemandSource>,
    /// Largest axis scale of every placement, in the order of
    /// `object_groups[..].instances`, so a demand pass does not recompute it.
    placement_scales: Vec<f32>,
    /// Marker-flagged instances this cell contributes; tallied at build time
    /// so the resident total updates incrementally instead of an
    /// O(all instances) recount per membership change.
    marker_count: u32,
    /// Hidden-FX-flagged instances this cell contributes; same incremental
    /// scheme as `marker_count`.
    fx_count: u32,
    /// The water-flagged instances among `object_groups`, for the water stage.
    water_surfaces: Vec<WaterRef>,
    /// Effect-shader placements, drawn by the effect stage; not in the object buffers.
    effect_instances: Vec<EffectInstance>,
    /// Heat-haze placements, drawn by the refraction stage; not in the object buffers.
    refraction_instances: Vec<RefractionInstance>,
    /// Addon nodes of the placed models, for the addon attachments.
    addon_attachments: Vec<StoredAttachment>,
    /// Placed models with particle systems of their own.
    particle_hosts: Vec<StoredParticleHost>,
    /// Per-draw-bucket potential this cell contributes: for each instance, the
    /// buckets it could be culled into across all toggle states (see
    /// [`potential_buckets`]). Tallied at build time and rolled into the
    /// streamer's resident total like `marker_count`, so the per-bucket indirect
    /// buffers can be sized to a hard upper bound instead of the whole pool.
    bucket_potential: [u32; DRAW_BUCKET_COUNT],
    /// Collision payload (batch + worker bake), held for the cell's whole
    /// full-detail residency so the collision ring can register/deregister
    /// it any number of times without rebuilding shapes. `None` for LOD
    /// cells and cells whose load produced no colliders.
    collider_payload: Option<world_edits::AuthoredColliders>,
    /// Dynamic-clutter instance rows keyed by REFR entity id. Empty for cells
    /// with no Havok-dynamic placements. The per-frame pose readback writes
    /// through these into both the CPU mirror (`object_groups`) and the GPU
    /// slab, so a repack (which rebuilds the slab from the mirror) preserves the
    /// moved pose.
    dynamic_instances: HashMap<EntityId, Vec<DynRow>>,
    /// Entities handed to the animation runtime at integration, withdrawn when
    /// the cell retires.
    animated_entities: Vec<EntityId>,
    /// Entities handed to the ragdoll runtime at integration, withdrawn when
    /// the cell retires.
    ragdoll_entities: Vec<EntityId>,
    /// Whether the grass stage holds this cell's grass, under `residency`.
    has_grass: bool,
    /// The navigation meshes this cell added to the nav world, withdrawn when it
    /// retires.
    nav_meshes: CellNavmeshes,
    /// The placed items still in the world. Empty for LOD cells.
    items: HashMap<EntityId, PlacedItem>,
    /// The placed containers. Empty for LOD cells.
    containers: HashMap<EntityId, PlacedContainer>,
    /// What the player changed in this cell; forgotten with the cell.
    edits: CellEdits,
    /// The script data of a full-detail cell, handed to the scripts when the cell is drawn and
    /// taken back when it leaves.
    scripts: Option<Arc<CellScripts>>,
    /// The instance rows of every placed reference of a full-detail cell, by entity, so scripts
    /// can hide and show any of them.
    ref_rows: HashMap<EntityId, Vec<script_visibility::RowSlot>>,
    /// The references scripts hid while the cell is drawn, with what showing them puts back.
    hidden: HashMap<EntityId, script_visibility::HiddenRef>,
}

impl CellResources {
    fn retains_reference_after_take(&self, entity: EntityId) -> bool {
        self.ref_lights.by_ref.contains_key(&entity)
            || self
                .collider_payload
                .iter()
                .flat_map(|(batch, _)| &batch.primitives)
                .any(|primitive| refr_entity_id(&primitive.ref_key) == entity)
    }

    /// The placed references the cell holds: those with instance rows and those that are only a
    /// primitive collider, which scripts hide and show all the same.
    fn reference_entities(&self) -> impl Iterator<Item = EntityId> + '_ {
        let primitives = self
            .collider_payload
            .iter()
            .flat_map(|(batch, _)| &batch.primitives)
            .map(|primitive| refr_entity_id(&primitive.ref_key));
        self.ref_rows
            .keys()
            .copied()
            .chain(primitives)
            .chain(self.ref_lights.by_ref.keys().copied())
    }

    /// Records grid as the cell of every placed reference the cell holds.
    fn index_references(
        &mut self,
        grid: (i32, i32),
        entity_cell: &mut HashMap<EntityId, (i32, i32)>,
    ) {
        self.reference_grid = Some(grid);
        let mut conflicts = Vec::new();
        for entity in self.reference_entities() {
            match entity_cell.entry(entity) {
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(grid);
                }
                std::collections::hash_map::Entry::Occupied(entry) if *entry.get() != grid => {
                    conflicts.push((entity, *entry.get()));
                }
                std::collections::hash_map::Entry::Occupied(_) => {}
            }
        }
        if let Some(&(first, owner)) = conflicts.first() {
            let key = self
                .scripts
                .iter()
                .flat_map(|scripts| &scripts.placements)
                .map(|placement| placement.key.as_str())
                .find(|key| refr_entity_id(key) == first);
            tracing::warn!(
                ?grid,
                ?owner,
                count = conflicts.len(),
                first = key.unwrap_or("a reference without script data"),
                first_entity = ?first,
                "references belong to more than one full cell; the first owner keeps them"
            );
        }
    }

    /// Forgets the cell of every placed reference the cell holds.
    fn forget_references(&self, entity_cell: &mut HashMap<EntityId, (i32, i32)>) {
        for entity in self.reference_entities() {
            if entity_cell.get(&entity).copied() == self.reference_grid {
                entity_cell.remove(&entity);
            }
        }
    }
}

/// Per-frame time budget for releasing cells that left the rings.
const RETIRE_BUDGET: std::time::Duration = std::time::Duration::from_millis(1);

/// Main-thread time a frame may spend on the texture demand sweep. The
/// resident cells' demand (about 8 ms of work in dense areas) is gathered over
/// the frames this allows, so the demand lags the camera by the sweep's length,
/// which the lookahead covers.
const DEMAND_SWEEP_BUDGET: Duration = Duration::from_micros(300);

/// A pass over the resident and staged cells gathering texture demand: grids,
/// and which cells each names.
struct DemandSweep {
    cells: Vec<((i32, i32), SweepSet)>,
    next: usize,
}

/// Which of the cell maps a demand sweep entry is in.
#[derive(Clone, Copy)]
enum SweepSet {
    Full,
    Lod,
    StagedFull,
    StagedLod,
}

/// The least demand, in pixels per UV unit, the textures of a staged cell carry. A texture
/// without demand is never loaded, and a staged cell waits for every texture it uses, also one
/// the view gives no demand, such as on a mesh outside it. One pixel per UV unit asks for the
/// coarsest mips; real demand refines them once the cell is drawn.
const STAGED_DEMAND_FLOOR: f32 = 1.0;

/// Minimum spacing of demand recomputes forced only by cell releases.
const DEMAND_STALE_INTERVAL: Duration = Duration::from_millis(500);
/// Integrated-cell bounds remembered between bind group rebuilds before the
/// shadow invalidation degrades to "everything".
const MAX_TRACKED_INTEGRATIONS: usize = 1024;
/// DDS headers kept for texture preloads; missing files cache as weightless
/// negatives and are never evicted.
const LAYOUT_CACHE_CAP: u64 = 65_536;

/// Per-frame cap on bytes pushed through queue.write_* during cell
/// integration (texture uploads + fresh mega-buffer geometry). ~8 MB of
/// staging memcpy is ~1-2 ms of main-thread time, while still guaranteeing
/// ≥480 MB/s of integration throughput at 60 fps. Splat layers (64 KB/cell)
/// are immaterial and deliberately uncounted, as is the rare sync-fallback
/// texture load (size unknown before the read).
pub const UPLOAD_BUDGET_BYTES: u64 = 8 * 1024 * 1024;

const DEFER_ADMIT_ENV: &str = "OPENFO4_ADMIT_DEFER";

/// `OPENFO4_ADMIT_DEFER=0` restores the old behaviour of uploading every
/// payload of a cell during its integration, however large.
fn defer_admit_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| crate::utils::env_flag(DEFER_ADMIT_ENV, true))
}

/// Tracks integration upload bytes for one frame. Cells are integration-
/// atomic: the budget is checked between results, never inside one, and at
/// least one buffered result lands per frame so progress is guaranteed (a
/// single oversized cell overshoots its frame and defers the rest).
pub struct UploadBudget {
    used: u64,
    limit: u64,
}

impl UploadBudget {
    pub fn new(limit: u64) -> Self {
        Self { used: 0, limit }
    }

    fn add(&mut self, bytes: u64) {
        self.used += bytes;
    }

    fn remaining(&self) -> u64 {
        self.limit.saturating_sub(self.used)
    }

    fn exhausted(&self) -> bool {
        self.used >= self.limit
    }
}

/// Mutable references to every GPU-side resource the streamer feeds. Bundled
/// so integration/release helpers don't need ten parameters each.
pub struct StreamTargets<'a> {
    pub object_instances: &'a mut InstanceBuffer,
    pub placed_lights: &'a mut GpuSlab<GpuPlacedLight>,
    pub terrain_instances: &'a mut TerrainInstanceBuffer,
    pub object_mega: &'a mut MegaBuffer,
    pub terrain_mega: &'a mut MegaBuffer,
    pub texture_array: &'a mut TextureArray,
    pub residency: &'a mut TextureResidency,
    pub splatmaps: &'a mut SplatmapArray,
    pub material_registry: &'a mut MaterialRegistry,
    pub cube_array: &'a mut CubeArray,
    pub grass: &'a mut GrassStage,
    pub asset_server: &'a mut AssetServer,
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    /// Fresh each frame (see `UPLOAD_BUDGET_BYTES`).
    pub upload_budget: UploadBudget,
}

pub struct StreamUpdate {
    /// Bindless texture slot table changes since the previous update; the
    /// material bind group is stale when any list is non-empty.
    pub slot_changes: SlotChanges,
    /// Collider add/remove commands for the sim, emitted at the same
    /// lifecycle points where the cell's GPU residency changed.
    pub sim_commands: Vec<SimCommand>,
    /// Set exactly once, on the frame the initial spawn finishes integrating.
    pub spawn_complete: Option<SpawnCompleteReport>,
    /// Every cell of the full-detail ring (the ring that carries the colliders) is integrated,
    /// drawn or staged. The LOD ring usually still loads after it.
    pub full_ring_complete: bool,
    /// Every cell of both rings is drawn, each with its textures ready.
    pub world_complete: bool,
}

/// Timing summary for the initial spawn. The rings load concurrently with
/// full-detail prioritized, so `full`/`lod` are each ring's time-to-finish
/// measured from `initial_load`, not disjoint shares of `total`.
pub struct SpawnCompleteReport {
    pub total: Duration,
    /// Time by which the full-detail ring was drawn, and its cell count.
    pub full: Duration,
    pub full_cells: usize,
    /// Time by which the LOD ring was drawn, and its cell count.
    pub lod: Duration,
    pub lod_cells: usize,
}

/// When a ring of the initial spawn was first integrated (every cell staged or drawn) and
/// when it was first drawn (every cell's textures ready), relative to the spawn timer.
#[derive(Debug, Clone, Copy, Default)]
struct RingTimes {
    integrated: Option<Duration>,
    drawn: Option<Duration>,
}

impl RingTimes {
    fn note(&mut self, elapsed: Duration, integrated: bool, drawn: bool) {
        if integrated && self.integrated.is_none() {
            self.integrated = Some(elapsed);
        }
        if drawn && self.drawn.is_none() {
            self.drawn = Some(elapsed);
        }
    }
}

fn millis(time: Option<Duration>) -> String {
    time.map_or_else(|| "never".to_owned(), |time| time.as_millis().to_string())
}

/// Rolling integration-rate tracker for the debug UI: cells/s averaged over
/// the last half second of integrations. Reads 0 within WINDOW of the last
/// integration.
struct SpawnRate {
    times: VecDeque<std::time::Instant>,
}

impl SpawnRate {
    /// Averaging window.
    const WINDOW: Duration = Duration::from_millis(500);

    fn new() -> Self {
        Self {
            times: VecDeque::new(),
        }
    }

    fn prune(&mut self, now: std::time::Instant) {
        while self.times.front().is_some_and(|t| now - *t > Self::WINDOW) {
            self.times.pop_front();
        }
    }

    fn record(&mut self) {
        let now = std::time::Instant::now();
        // Pruning here too keeps the deque bounded even while the debug
        // menu (the only reader) is closed.
        self.prune(now);
        self.times.push_back(now);
    }

    fn cells_per_sec(&mut self) -> f32 {
        self.prune(std::time::Instant::now());
        self.times.len() as f32 / Self::WINDOW.as_secs_f32()
    }
}

pub struct WorldStreamer {
    db_worker_tx: crossbeam_channel::Sender<CellRequest>,
    /// A consumer handle on the request channel, kept so `switch_worldspace`
    /// can purge the superseded backlog in one shot (the workers hold their own
    /// clones — crossbeam's channel is multi-consumer).
    req_rx: crossbeam_channel::Receiver<CellRequest>,
    db_worker_rx: mpsc::Receiver<WorkerResponse>,
    current_cell: (i32, i32),
    starting_cell: (i32, i32),
    pending_cells: HashSet<(i32, i32)>,
    /// Full-ring cells whose request could not be sent. The ring-delta fast
    /// path only requests cells that newly entered the ring, so these are
    /// retried on the next crossing while they remain in the ring.
    missing_full: HashSet<(i32, i32)>,
    loaded: HashMap<(i32, i32), CellResources>,
    loaded_generation: u64,
    pub worldspace: String,
    /// Set while a single interior cell is loaded in place of a worldspace
    /// (debug interior view): holds that cell's `form_key`. Freezes the
    /// camera-driven ring in `update_gpu_driven`; cleared by `switch_worldspace`.
    interior_cell: Option<String>,
    lod_pending_cells: HashSet<(i32, i32)>,
    /// LOD counterpart of `missing_full`.
    missing_lod: HashSet<(i32, i32)>,
    lod_loaded: HashMap<(i32, i32), CellResources>,
    stream_radius: i32,
    lod_radius: i32,
    max_cells_per_frame: usize,
    // Deques, not Vecs: in loading mode the pool outruns integration by
    // thousands of buffered cells, and CellLoadResult is ~64 KB by value
    // (inline splatmap) — Vec::remove(0) made every integrate memmove the
    // whole backlog (measured 300 ms/frame at peak).
    buffered_full: VecDeque<CellLoadResult>,
    buffered_lod: VecDeque<CellLoadResult>,
    /// Cells that left the rings but still hold their slab ranges and refs;
    /// released within a per-frame time budget so a boundary crossing doesn't
    /// free ~100 cells in one frame. They keep drawing until freed (the cells
    /// are beyond the ring edge, so a few frames are invisible).
    retire_queue: VecDeque<CellResources>,
    /// Resident marker-flagged instances; recounted on membership changes.
    marker_instance_count: u32,
    /// Resident hidden-FX-flagged instances; same scheme as `marker_instance_count`.
    fx_instance_count: u32,
    /// Resident per-draw-bucket potential: the sum of every resident cell's
    /// `bucket_potential`, maintained incrementally as cells load and retire.
    /// A hard upper bound on how many draws the GPU cull can emit into each
    /// bucket this frame — the per-bucket indirect buffers are sized from it.
    bucket_potential_total: [u32; DRAW_BUCKET_COUNT],
    /// Collider commands accumulated during integrates/unloads, drained into
    /// the `StreamUpdate` each frame.
    sim_commands: Vec<SimCommand>,
    /// Navigation meshes of the resident full-detail and interior cells. Owned here because the
    /// streamer decides residency; consumers read it through `nav_world`.
    nav: NavResidency,
    /// Grids whose colliders are currently registered with the sim — the
    /// collision ring (`max(collision_radius, physics_radius)`), a subset of
    /// `loaded`.
    collision_registered: HashSet<(i32, i32)>,
    /// Cells around the player that register static colliders: vanilla's loaded
    /// block (`uGridsToLoad`), where Havok is active. Render residency stays at
    /// `STREAM_RADIUS`; each full cell keeps its collider payload in
    /// `CellResources` and registers/deregisters as the ring moves over it
    /// (`sync_collision_ring`). Cost tracks resident collider count (every
    /// broad-phase fold re-optimizes the BVH and scans all stored pairs): radius 8
    /// was ~150k colliders at 40-80 ms of main-thread time per streaming frame,
    /// radius 2 is ~13k.
    collision_radius: i32,
    /// Debug-tunable dynamic-physics simulation radius (Chebyshev cells). Drives
    /// dynamic-body activation and floors the collision ring (so bodies always
    /// have static ground). Defaults to `collision_radius`; bigger costs more
    /// (more colliders folded + stepped while dynamics are awake).
    physics_radius: i32,
    /// Dynamic REFR entity id -> its owning full-detail cell, drawn or staged, so the per-frame
    /// pose readback finds the cell's `dynamic_instances` in O(1). Staging adds, retiring or
    /// dropping a staged cell removes.
    entity_cell: HashMap<EntityId, (i32, i32)>,
    container_cells: ContainerCells,
    /// Animated objects entering or leaving residency, drained each frame by
    /// the animation runtime.
    animated_events: Vec<AnimatedObjectEvent>,
    /// Script cell events since the last `take_script_events`.
    script_events: Vec<ScriptCellEvent>,
    ragdoll_events: Vec<RagdollEvent>,
    /// `(center, radius)` of the last `SetPhysicsCenter` pushed. The command is
    /// re-pushed only when the center/radius changes or the collision ring gains
    /// or loses a cell — so a stationary player's idle frames push nothing,
    /// keeping `sim_commands` empty and skipping the sim's per-frame reconcile
    /// scan. Sentinel forces a push on the first sync.
    last_physics_center: ((i32, i32), i32),
    /// `(current cell, ring)` the collision ring was last reconciled for.
    collision_sync_key: Option<((i32, i32), i32)>,
    /// `loaded` membership (or a cell's light slab range) changed since the
    /// collision ring was last reconciled.
    collision_ring_dirty: bool,
    /// Same trigger for the cached lamp-shadow candidate list.
    lamp_candidates_dirty: bool,
    /// Reused scratch for `apply_dynamic_poses`: per-cell slab writes.
    pose_writes: Vec<(u32, GpuInstance)>,
    /// Scratch for grouping this frame's poses by cell (cell, index into poses).
    pose_order: Vec<((i32, i32), usize)>,
    pose_run: Vec<GpuInstance>,
    /// Items taken out of the world whose rows `apply_pending_hides` has not hidden yet.
    pending_hides: PendingHides,
    /// References scripts hid or showed whose slab rows `apply_pending_hides` has not written yet.
    slot_writes: Vec<script_visibility::SlotWrite>,
    /// Lights scripts switched whose slab copy [`WorldStreamer::apply_light_writes`] has not written yet.
    light_writes: Vec<LightWrite>,
    /// Allocates the reference keys of dropped items.
    runtime_ref_keys: RuntimeRefKeys,
    /// Dropped items whose payload the workers are building, by entity.
    pending_drops: HashMap<EntityId, PendingDrop>,
    /// Built payloads of dropped items, waiting to join their cell.
    buffered_runtime: VecDeque<RuntimeObjectResult>,
    /// Drops that will never appear, until `take_abandoned_drops`.
    abandoned_drops: Vec<AbandonedDrop>,
    /// A cell's slab allocation failed (instance buffer at the device cap):
    /// repack at the end of the update to recover it.
    needs_repack: bool,
    /// Caster changes for the lamp-shadow cache, drained once per frame.
    shadow_invalidations: ShadowInvalidations,
    /// Caster bounds of cells integrated since the material bind group was
    /// last rebuilt: their shadows may have sampled a recycled texture slot's
    /// previous texture (see `on_materials_rebound`).
    integrated_since_rebind: Vec<Aabb>,
    /// `integrated_since_rebind` hit its cap; invalidate everything instead.
    rebind_overflow: bool,
    /// Texture demand is measured from here; no camera inside an interior,
    /// where every texture is treated as needed at full resolution.
    demand_view: DemandView,
    /// Size and field of view of the screen the textures are shown on.
    screen: ScreenView,
    /// `OPENFO4_TEX_TRACE`: lowercase path substring of the textures to trace.
    tex_trace: Option<String>,
    last_tex_trace: std::time::Instant,
    motion: CameraMotion,
    /// View the last demand sweep started from (`None`: no sweep yet).
    last_demand_view: Option<DemandView>,
    /// The demand sweep in progress.
    sweep: Option<DemandSweep>,
    last_demand_pass: std::time::Instant,
    /// A cell was released since the last full demand pass, so some textures'
    /// recorded demand may be higher than their remaining users need.
    demand_stale: bool,
    /// Source of `CellResources::residency`.
    next_residency: u64,
    /// Same as `needs_repack` for the placed-light slab.
    needs_light_repack: bool,
    /// Set by `initial_load`; once the initial full+LOD rings finish
    /// integrating, a `SPAWN_COMPLETE` line is logged and this clears.
    spawn_timer: Option<std::time::Instant>,
    /// Per-ring finish times of the initial spawn. Feed the `SpawnCompleteReport` breakdown.
    spawn_full: RingTimes,
    spawn_lod: RingTimes,
    /// Armed with the spawn timer; fires once when the full ring drains.
    full_ring_signal: OneShot,
    /// Broken assets met during the running update; ending the game is the caller's.
    broken: BrokenAssetSink,
    /// Integrated cells hidden until their textures are ready. A staged cell keeps its request
    /// marker in `pending_cells`/`lod_pending_cells` until it is promoted into
    /// `loaded`/`lod_loaded`, so it counts as still loading.
    staging: Staging,
    /// At the last promotion pass some staged cell waited for nothing but the next material
    /// bind group rebuild.
    waiting_only_for_binding: bool,
    /// Last ~500 ms bucket a `SPAWN_PROGRESS` line was logged for.
    spawn_progress_tick: u64,
    /// Worst frame gap in `LoadMode::Loading`, reported at `SPAWN_COMPLETE`.
    load_frames: LoadFrameMeter,
    /// See [`LoadMode`]. Drives the integrate/upload budgets here and, via
    /// `active_workers`, how many pool threads pull requests.
    mode: LoadMode,
    /// Env var / debug-menu choices stick; only the unpinned boot default
    /// auto-drops to Streaming at `SPAWN_COMPLETE`.
    mode_pinned: bool,
    /// Threads spawned in the worker pool (all of them, always; `mode` only
    /// gates how many actively pull).
    pool_size: usize,
    /// Mode gate shared with the workers: worker `i` pulls requests only
    /// while `i < active_workers`.
    active_workers: Arc<AtomicUsize>,
    /// Debug-UI integration rates, one per ring.
    full_spawn_rate: SpawnRate,
    lod_spawn_rate: SpawnRate,
    /// Worldspace generation, bumped by [`switch_worldspace`]. Stamped onto
    /// every request and echoed back on every result; the main thread drops
    /// results whose epoch differs and `epoch_arc` lets workers skip queued
    /// requests of a superseded worldspace at pull time.
    epoch: u64,
    /// Shared mirror of `epoch` the worker pool reads (the workers only ever
    /// compare, never write).
    epoch_arc: Arc<AtomicU64>,
    /// Read-only DB path for worldspace switches and persistent prefetch.
    db_path: String,
    /// The connection script `MoveTo` calls read authored poses through; a `Mutex` because a
    /// `Connection` is not `Sync`.
    script_pose_db: Mutex<DbClient>,
    /// The pool's shared lookups/caches, retained so a switch can launch the
    /// new worldspace's persistent-prefetch thread exactly as `new` does.
    worker_shared: Arc<WorkerShared>,
}

impl WorldStreamer {
    /// `resident_textures` is `TextureArray`'s path mirror (see
    /// `TextureArray::resident_paths`): the worker skips pre-reading DDS
    /// files that are already GPU-resident.
    pub fn new(
        db_path: &str,
        asset_root: &str,
        worldspace: &str,
        resident_textures: Arc<Mutex<HashSet<String>>>,
        texture_policy: ResidencyPolicy,
        loaded_grid: LoadedGrid,
        grass_settings: GrassSettings,
    ) -> anyhow::Result<Self> {
        let db = DbClient::new(db_path)?;

        let starting_cell = Self::resolve_start_cell(&db, worldspace);

        // Loading mode wants everything the machine has; the -1 reserves the
        // main thread, which must keep draining the response channel and
        // doing GPU-upload integration — if it starves, the whole pipeline
        // stalls behind it. Workers' heavy inner steps (GLB parse, DDS read,
        // shape bake) fan out across the global rayon pool while the worker
        // blocks, so worker-vs-rayon oversubscription is harmless.
        let default_pool_size = thread::available_parallelism()
            .map_or(4, std::num::NonZero::get)
            .saturating_sub(1)
            .max(2);
        let pool_size =
            crate::utils::env_or_valid("OPENFO4_LOAD_WORKERS", default_pool_size, |&n| n >= 1);

        let (mode, mode_pinned) = match std::env::var("OPENFO4_LOAD_MODE") {
            Ok(v) => match v.to_ascii_lowercase().as_str() {
                "streaming" => (LoadMode::Streaming, true),
                "loading" => (LoadMode::Loading, true),
                other => {
                    warn!(
                        "OPENFO4_LOAD_MODE='{other}' not recognized \
                         (streaming|loading); using the loading default"
                    );
                    (LoadMode::Loading, false)
                }
            },
            Err(_) => (LoadMode::Loading, false),
        };
        let active_workers = Arc::new(AtomicUsize::new(match mode {
            LoadMode::Streaming => 1,
            LoadMode::Loading => pool_size,
        }));
        let epoch_arc = Arc::new(AtomicU64::new(0));
        info!(
            "Cell worker pool: {} threads, mode {} ({} active)",
            pool_size,
            mode.label(),
            active_workers.load(Ordering::Relaxed)
        );

        // Requests: one shared multi-consumer queue the active workers pull
        // from. Responses: bounded — cell payloads carry parsed meshes
        // (multi-MB); workers block instead of piling them up faster than
        // the per-frame budget.
        let (tx_req, rx_req) = crossbeam_channel::unbounded::<CellRequest>();
        let (tx_res, rx_res) = mpsc::sync_channel::<WorkerResponse>(pool_size * 2);

        // The game plays on with the fallbacks; each was logged where it was taken.
        let (shared, _fallbacks) = WorkerShared::load(
            &db,
            asset_root,
            resident_textures,
            texture_policy,
            grass_settings,
            active_workers.clone(),
            epoch_arc.clone(),
            GraphModels::of_install(asset_root),
        )?;
        let shared = Arc::new(shared);

        for index in 0..pool_size {
            let rx = rx_req.clone();
            let tx = tx_res.clone();
            let shared = shared.clone();
            // Each worker gets its own read-only connection (`Connection` is
            // Send, not Sync); the path stays encapsulated in DbClient.
            let worker_db = db.try_clone()?;
            thread::Builder::new()
                .name(format!("db_worker_{index}"))
                .spawn(move || db_worker(index, rx, tx, worker_db, shared))?;
        }
        drop(tx_res);

        // Prefetch the worldspace persistent REFRs now, before the workers
        // see their first requests: otherwise the whole pool stacks up at
        // t=0 behind whichever worker runs the one-shot ~33k-row query (see
        // worldspace_persistents).
        Self::spawn_persistent_prefetch(db_path, &shared, worldspace);
        if shared.scripts.available {
            Self::spawn_script_data_read(db_path, &shared);
        }

        Ok(Self {
            db_worker_tx: tx_req,
            req_rx: rx_req,
            db_worker_rx: rx_res,
            current_cell: starting_cell,
            starting_cell,
            pending_cells: HashSet::new(),
            missing_full: HashSet::new(),
            loaded: HashMap::new(),
            loaded_generation: 0,
            worldspace: worldspace.to_string(),
            interior_cell: None,
            lod_pending_cells: HashSet::new(),
            missing_lod: HashSet::new(),
            lod_loaded: HashMap::new(),
            stream_radius: STREAM_RADIUS,
            lod_radius: LOD_RADIUS,
            max_cells_per_frame: crate::utils::env_or("OPENFO4_CELLS_PER_FRAME", 1),
            buffered_full: VecDeque::new(),
            buffered_lod: VecDeque::new(),
            retire_queue: VecDeque::new(),
            marker_instance_count: 0,
            fx_instance_count: 0,
            bucket_potential_total: [0; DRAW_BUCKET_COUNT],
            sim_commands: Vec::new(),
            nav: NavResidency::new(),
            collision_registered: HashSet::new(),
            collision_radius: loaded_grid.radius(),
            physics_radius: loaded_grid.radius(),
            entity_cell: HashMap::new(),
            container_cells: ContainerCells::default(),
            animated_events: Vec::new(),
            script_events: Vec::new(),
            ragdoll_events: Vec::new(),
            last_physics_center: ((i32::MIN, i32::MIN), i32::MIN),
            collision_sync_key: None,
            collision_ring_dirty: true,
            lamp_candidates_dirty: true,
            pose_writes: Vec::new(),
            pose_order: Vec::new(),
            pose_run: Vec::new(),
            pending_hides: PendingHides::default(),
            slot_writes: Vec::new(),
            light_writes: Vec::new(),
            runtime_ref_keys: RuntimeRefKeys::new(),
            pending_drops: HashMap::new(),
            buffered_runtime: VecDeque::new(),
            abandoned_drops: Vec::new(),
            needs_repack: false,
            shadow_invalidations: ShadowInvalidations::default(),
            integrated_since_rebind: Vec::new(),
            rebind_overflow: false,
            demand_view: DemandView::default(),
            screen: ScreenView::default(),
            tex_trace: std::env::var(TEX_TRACE_ENV)
                .ok()
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty()),
            last_tex_trace: std::time::Instant::now(),
            motion: CameraMotion::default(),
            last_demand_view: None,
            sweep: None,
            last_demand_pass: std::time::Instant::now(),
            demand_stale: false,
            next_residency: 0,
            needs_light_repack: false,
            spawn_timer: None,
            spawn_full: RingTimes::default(),
            full_ring_signal: OneShot::default(),
            broken: BrokenAssetSink::default(),
            staging: Staging::default(),
            waiting_only_for_binding: false,
            spawn_lod: RingTimes::default(),
            spawn_progress_tick: 0,
            load_frames: LoadFrameMeter::new(),
            mode,
            mode_pinned,
            pool_size,
            active_workers,
            full_spawn_rate: SpawnRate::new(),
            lod_spawn_rate: SpawnRate::new(),
            epoch: 0,
            epoch_arc,
            db_path: db_path.to_string(),
            script_pose_db: Mutex::new(db),
            worker_shared: shared,
        })
    }

    fn desired_cells(&self) -> Vec<(i32, i32)> {
        self.rings().full_cells()
    }

    fn desired_lod_cells(&self) -> Vec<(i32, i32)> {
        self.rings().lod_cells()
    }

    /// Full-ring cells the move from `previous` brought into the full ring.
    /// Cells inside both rings were already requested (or are resident), so
    /// the per-crossing work is the ring delta, not the whole ring.
    fn full_cells_entering(&self, previous: &Rings) -> Vec<(i32, i32)> {
        self.rings().full_cells_entering(previous)
    }

    /// LOD-ring cells the move from `previous` brought into the LOD ring,
    /// including cells that were full-detail before and now sit in the LOD
    /// annulus. Walks the square with arithmetic only; no allocation of the
    /// whole ring.
    fn lod_cells_entering(&self, previous: &Rings) -> Vec<(i32, i32)> {
        self.rings().lod_cells_entering(previous)
    }

    fn rings(&self) -> Rings {
        Rings {
            center: self.current_cell,
            full_radius: self.stream_radius,
            outer_radius: self.stream_radius + self.lod_radius,
        }
    }

    fn in_full_ring(&self, grid: (i32, i32)) -> bool {
        self.rings().in_full(grid)
    }

    fn in_lod_ring(&self, grid: (i32, i32)) -> bool {
        self.rings().in_lod(grid)
    }

    /// Nearest-first (Chebyshev ring, then Euclidean) order around the current
    /// cell, so the cells under and next to the player are decoded first.
    fn nearest_first(&self, grids: &[(i32, i32)]) -> Vec<(i32, i32)> {
        self.rings().nearest_first(grids)
    }

    fn request_cells(&mut self, grids: &[(i32, i32)]) {
        let _span = info_span!("request_cells", count = grids.len()).entered();
        for (gx, gy) in self.nearest_first(grids) {
            if self.pending_cells.contains(&(gx, gy)) {
                continue;
            }
            self.pending_cells.insert((gx, gy));
            let sent = self.db_worker_tx.send(CellRequest::Full {
                gx,
                gy,
                worldspace: self.worldspace.clone(),
                epoch: self.epoch,
            });
            if let Err(e) = sent {
                warn!(
                    "full cell ({gx}, {gy}) request not sent, will retry on the next crossing: {e}"
                );
                self.pending_cells.remove(&(gx, gy));
                self.missing_full.insert((gx, gy));
            }
        }
    }

    fn request_lod_cells(&mut self, grids: &[(i32, i32)]) {
        for (gx, gy) in self.nearest_first(grids) {
            if self.lod_pending_cells.contains(&(gx, gy)) {
                continue;
            }
            self.lod_pending_cells.insert((gx, gy));
            let sent = self.db_worker_tx.send(CellRequest::Lod {
                gx,
                gy,
                worldspace: self.worldspace.clone(),
                epoch: self.epoch,
            });
            if let Err(e) = sent {
                warn!(
                    "LOD cell ({gx}, {gy}) request not sent, will retry on the next crossing: {e}"
                );
                self.lod_pending_cells.remove(&(gx, gy));
                self.missing_lod.insert((gx, gy));
            }
        }
    }

    /// Integrates and retires cells, moves the rings and pumps the texture residency. A broken
    /// asset met on the way ends the game: it is returned once the update has run.
    #[tracing::instrument(skip_all)]
    pub(crate) fn update_gpu_driven(
        &mut self,
        camera_eye: Vec3,
        targets: &mut StreamTargets,
    ) -> Result<StreamUpdate, BrokenAssets> {
        let mut membership_changed = false;
        let frame_started = Instant::now();
        self.load_frames.observe(frame_started, self.mode);
        self.motion.observe(frame_started, camera_eye);
        self.set_demand_camera(self.interior_cell.is_none().then_some(camera_eye));
        // Streaming: default 1 cell per frame (debug-UI tunable): an
        // integrate frame's true cost is ~3x its update_gpu_driven span —
        // the staged bytes flush and the rebuilt material bind group
        // re-tracks inside the SAME frame's queue.submit (measured
        // 2026-06-11: integrate frames cost 5 ms p50 / 16 ms p90 end-to-end
        // at 4 cells/frame, ~10% of frames in dense areas). Worker
        // throughput (~60 cells/s) is far below 1 cell x framerate, so fill
        // latency doesn't suffer. The upload-budget check below only binds
        // when the budget is above 1 — which Loading mode forces (see
        // LOADING_CELLS_PER_FRAME).
        let max_cells_per_frame = self.effective_cells_per_frame();

        self.drain_worker_responses();
        self.staging.advance(frame_started);

        // Integrate: first promote the staged cells whose textures became
        // ready, then stage buffered results one at a time, promotions and
        // stagings sharing the frame's cell cap — full cells
        // (player-facing) before LOD — stopping once the cell count OR the
        // upload byte budget is spent. The first successful staging is exempt
        // so a single oversized cell can't stall streaming forever; gated/
        // stale drops (stage returns false) cost nothing and don't consume
        // that guaranteed slot. The channel re-drains between stagings: a fat
        // loading-mode frame that only drained at frame start left the
        // bounded response channel full for its whole duration and stalled
        // every worker mid-spawn.
        let integrate_span = info_span!(
            "integrate_cells",
            mode = self.mode.label(),
            integrated = tracing::field::Empty
        )
        .entered();
        let integrate_started = Instant::now();
        let promoted = self.promote_ready_cells(targets, max_cells_per_frame, integrate_started);
        membership_changed |= promoted > 0;
        let mut integrated = promoted;
        loop {
            if integration_must_stop(
                self.mode,
                &IntegrationProgress {
                    integrated,
                    cell_cap: max_cells_per_frame,
                    bytes_exhausted: targets.upload_budget.exhausted(),
                    elapsed: integrate_started.elapsed(),
                },
            ) {
                break;
            }
            let Some(mut result) = self.buffered_full.pop_front() else {
                break;
            };
            let staged = self.stage_full(&mut result, targets);
            drop_off_thread(result);
            if staged {
                integrated += 1;
            }
            self.drain_worker_responses();
        }
        loop {
            if integration_must_stop(
                self.mode,
                &IntegrationProgress {
                    integrated,
                    cell_cap: max_cells_per_frame,
                    bytes_exhausted: targets.upload_budget.exhausted(),
                    elapsed: integrate_started.elapsed(),
                },
            ) {
                break;
            }
            let Some(mut result) = self.buffered_lod.pop_front() else {
                break;
            };
            let staged = self.stage_lod(&mut result, targets);
            drop_off_thread(result);
            if staged {
                integrated += 1;
            }
            self.drain_worker_responses();
        }

        self.integrate_runtime_objects(targets);
        integrate_span.record("integrated", integrated);
        drop(integrate_span);

        // Initial-spawn benchmark hook: both rings fully integrated.
        let mut spawn_complete = None;
        let full_ring_complete = self.full_ring_integrated();
        let world_complete = self.rings_drawn();
        if let Some(start) = self.spawn_timer {
            let full_integrated = self.full_ring_integrated();
            let lod_integrated = self.lod_ring_integrated();
            self.spawn_full.note(
                start.elapsed(),
                full_integrated,
                full_integrated && self.staging.len(Ring::Full) == 0,
            );
            self.spawn_lod.note(
                start.elapsed(),
                lod_integrated,
                lod_integrated && self.staging.len(Ring::Lod) == 0,
            );
            if self.full_ring_signal.fire(full_integrated) {
                info!(
                    "FULL_RING_COMPLETE elapsed_ms={} full_cells={} lod_loaded={}/{}",
                    start.elapsed().as_millis(),
                    self.loaded.len(),
                    self.lod_loaded.len(),
                    self.lod_loaded.len() + self.lod_pending_cells.len(),
                );
            }
            // Ramp-up visibility: one INTEGRATED-side progress line per
            // ~500 ms while the initial spawn runs (worker-side progress is
            // already visible as db_query_cell span closes).
            let tick = start.elapsed().as_millis() as u64 / 500;
            if tick != self.spawn_progress_tick {
                self.spawn_progress_tick = tick;
                info!(
                    "SPAWN_PROGRESS t_ms={} full={}/{} lod={}/{} buffered={}",
                    start.elapsed().as_millis(),
                    self.loaded.len(),
                    self.loaded.len() + self.pending_cells.len(),
                    self.lod_loaded.len(),
                    self.lod_loaded.len() + self.lod_pending_cells.len(),
                    self.buffered_full.len() + self.buffered_lod.len(),
                );
            }
            if world_complete {
                info!(
                    "SPAWN_COMPLETE elapsed_ms={} full_integrated_ms={} full_drawn_ms={} lod_integrated_ms={} lod_drawn_ms={} full_cells={} lod_cells={} cells_per_frame={} mode={} workers={} worst_frame_ms={:.1}",
                    start.elapsed().as_millis(),
                    millis(self.spawn_full.integrated),
                    millis(self.spawn_full.drawn),
                    millis(self.spawn_lod.integrated),
                    millis(self.spawn_lod.drawn),
                    self.loaded.len(),
                    self.lod_loaded.len(),
                    max_cells_per_frame,
                    self.mode.label(),
                    self.active_workers.load(Ordering::Relaxed),
                    self.load_frames.worst_ms(),
                );
                let total = start.elapsed();
                spawn_complete = Some(SpawnCompleteReport {
                    total,
                    full: self.spawn_full.drawn.unwrap_or(total),
                    full_cells: self.loaded.len(),
                    lod: self.spawn_lod.drawn.unwrap_or(total),
                    lod_cells: self.lod_loaded.len(),
                });
                self.spawn_timer = None;
                self.flush_sidecar_hash_index_in_background();
                // Initial spawn done: hand the frame budget back to
                // gameplay. Env-var/debug-menu choices are pinned and stick.
                if !self.mode_pinned && self.mode == LoadMode::Loading {
                    self.apply_mode(LoadMode::Streaming);
                    info!("initial spawn integrated: load mode -> streaming");
                }
            }
        }

        // Handle cell movement — frozen in interior mode: the single interior
        // cell stays resident and the free camera must never drive streaming.
        let new_cell = WorldStreamer::camera_to_grid(camera_eye);
        if self.interior_cell.is_none() && new_cell != self.current_cell {
            let _span = info_span!("cell_change").entered();
            let old_cell = self.current_cell;
            self.current_cell = new_cell;
            info!(
                "Cell changed: ({}, {}) -> ({}, {})",
                old_cell.0, old_cell.1, new_cell.0, new_cell.1
            );

            // The rings are squares around the current cell: membership is
            // arithmetic, no per-change set building.
            let rings = self.rings();
            let previous_rings = Rings {
                center: old_cell,
                ..rings
            };

            // Unload full-detail cells that left both rings. A full cell that
            // merely dropped into the LOD ring stays resident until its LOD
            // replacement is drawn (pop-free demotion in promote_lod).
            let to_unload_full: Vec<(i32, i32)> = self
                .loaded
                .keys()
                .filter(|c| !rings.in_any(**c))
                .copied()
                .collect();
            // Collider deregistration is sync_collision_ring's job (it sees
            // the grid leave `loaded`), so unloads don't push commands here.
            {
                let _span = info_span!(
                    "cell_change_queue_retire_full",
                    cells = to_unload_full.len()
                )
                .entered();
                for grid in to_unload_full {
                    if let Some(res) = self.loaded.remove(&grid) {
                        self.mark_loaded_changed();
                        self.defer_retire(res);
                        membership_changed = true;
                    }
                }
            }

            // Unload LOD cells that left both rings.
            let to_unload_lod: Vec<(i32, i32)> = self
                .lod_loaded
                .keys()
                .filter(|c| !rings.in_any(**c))
                .copied()
                .collect();
            {
                let _span = info_span!("cell_change_queue_retire_lod", cells = to_unload_lod.len())
                    .entered();
                for grid in to_unload_lod {
                    if let Some(res) = self.lod_loaded.remove(&grid) {
                        self.defer_retire(res);
                        membership_changed = true;
                    }
                }
            }

            // Prune stale pending markers and buffered payloads. In-flight
            // responses whose markers were pruned are dropped by the gates in
            // stage_full/stage_lod.
            let prune_span = info_span!("cell_change_prune").entered();
            self.pending_cells.retain(|cell| rings.in_full(*cell));
            self.lod_pending_cells.retain(|cell| rings.in_lod(*cell));
            retain_deferred_drop(&mut self.buffered_full, |r| rings.in_full(r.grid));
            retain_deferred_drop(&mut self.buffered_lod, |r| rings.in_lod(r.grid));
            let unwanted_staged: Vec<CellResources> = self
                .staging
                .drain_unwanted(Ring::Full, |grid| rings.in_full(grid))
                .into_iter()
                .chain(
                    self.staging
                        .drain_unwanted(Ring::Lod, |grid| rings.in_lod(grid)),
                )
                .collect();
            if !unwanted_staged.is_empty() {
                self.collision_ring_dirty = true;
            }
            for res in unwanted_staged {
                self.drop_staged(&res, targets);
            }
            drop(prune_span);

            // Cells whose earlier request never went out are still wanted when
            // they remain in the ring; fold them into the delta.
            self.missing_full.retain(|cell| rings.in_full(*cell));
            self.missing_lod.retain(|cell| rings.in_lod(*cell));
            let retry_full: Vec<(i32, i32)> = self.missing_full.drain().collect();
            let retry_lod: Vec<(i32, i32)> = self.missing_lod.drain().collect();

            let enter_span = info_span!("cell_change_enumerate_and_request").entered();
            let to_load_full: Vec<(i32, i32)> = self
                .full_cells_entering(&previous_rings)
                .into_iter()
                .chain(retry_full)
                .filter(|c| !self.loaded.contains_key(c) && !self.pending_cells.contains(c))
                .collect();
            if !to_load_full.is_empty() {
                info!("Requesting {} full cells", to_load_full.len());
                self.request_cells(&to_load_full);
            }

            let to_load_lod: Vec<(i32, i32)> = self
                .lod_cells_entering(&previous_rings)
                .into_iter()
                .chain(retry_lod)
                .filter(|c| !self.lod_loaded.contains_key(c) && !self.lod_pending_cells.contains(c))
                .collect();
            if !to_load_lod.is_empty() {
                info!("Requesting {} LOD cells", to_load_lod.len());
                self.request_lod_cells(&to_load_lod);
            }
            drop(enter_span);
        }

        {
            let _span =
                info_span!("drain_retire_queue", queued = self.retire_queue.len()).entered();
            self.drain_retire_queue(targets, RETIRE_BUDGET);
        }

        // Reconcile the collision ring every frame: integrates may have
        // produced payloads inside it, and cell movement/unloads may have
        // pulled cells out. O(ring area) hashmap probes on clean frames.
        self.sync_collision_ring();

        // A mega-buffer compaction during the integrates above moved slots:
        // re-patch the offsets baked into the per-cell CPU instance copies.
        // The object side then needs every cell's slab range re-uploaded —
        // exactly what a repack does, so it doubles as a free defrag. The
        // terrain side is picked up by the terrain rebuild below.
        let object_remap = targets.object_mega.take_remapped();
        if object_remap {
            let _span = info_span!("patch_object_mega_offsets").entered();
            self.patch_object_mega_offsets(targets.object_mega);
        }
        if targets.terrain_mega.take_remapped() {
            self.patch_terrain_mega_offsets(targets.terrain_mega);
            membership_changed = true;
        }

        let repack_instances =
            self.needs_repack || object_remap || targets.object_instances.needs_compaction();
        let repack_lights = self.needs_light_repack || targets.placed_lights.needs_compaction();
        if repack_instances || repack_lights {
            // A repack resets the slabs from resident cells only: queued
            // cells' ranges would dangle, so release them first.
            self.drain_retire_queue(targets, std::time::Duration::MAX);
        }
        if repack_instances {
            self.repack_instances(targets);
        }
        if repack_lights {
            self.repack_lights(targets);
        }

        // The terrain instance vec stays on the rebuild-everything path: at
        // ~1700 entries x 80 B it costs microseconds, not worth slab ranges.
        if membership_changed {
            let _span = info_span!("rebuild_terrain_instances").entered();
            self.rebuild_terrain_instances(targets.terrain_instances);
        }

        debug_assert!(
            self.loaded.keys().all(|g| !self.lod_loaded.contains_key(g)),
            "a cell grid must never be resident in both the full and LOD maps"
        );

        let uploaded = {
            let _span = info_span!("texture_residency").entered();
            self.update_texture_demand(targets.residency);
            let _pump = info_span!("texture_pump").entered();
            // Staged cells wait for these uploads: behind the loading screen
            // the pump is held only by its own caps, not by what the
            // integration left of the frame's budget.
            let pump_budget = match self.mode {
                LoadMode::Streaming => targets.upload_budget.remaining(),
                LoadMode::Loading => u64::MAX,
            };
            targets.residency.pump(
                targets.device,
                targets.queue,
                targets.texture_array,
                pump_budget,
            )
        };
        targets.upload_budget.add(uploaded);
        self.broken.extend(targets.residency.take_broken());
        self.trace_textures(targets.residency);
        for texture in targets.residency.take_undemanded() {
            warn!(
                "texture undemanded {:.1}s: slot {} '{}' resident first_mip {} (of {} mips); owners: {}",
                texture.seconds,
                texture.slot,
                texture.path,
                texture.first_mip,
                texture.mip_count,
                self.describe_texture_owners(texture.slot),
            );
        }

        self.broken.take()?;
        Ok(StreamUpdate {
            slot_changes: targets.texture_array.take_slot_changes(),
            sim_commands: std::mem::take(&mut self.sim_commands),
            spawn_complete,
            full_ring_complete,
            world_complete,
        })
    }

    /// Size and field of view of the screen; takes effect at the next demand
    /// camera update.
    pub(crate) fn set_screen(&mut self, screen: ScreenView) {
        self.screen = screen;
    }

    /// Measure texture demand from `camera` (none: interior) and tell the
    /// workers.
    fn set_demand_camera(&mut self, camera: Option<Vec3>) {
        self.demand_view = DemandView::new(camera, self.screen, self.motion.lookahead());
        *self.worker_shared.demand_view.lock().unwrap() = self.demand_view;
    }

    /// A staged cell's demand, with every texture held at least at `STAGED_DEMAND_FLOOR`.
    fn note_staged_cell_demand(
        res: &CellResources,
        view: &DemandView,
        residency: &mut TextureResidency,
    ) {
        Self::note_cell_demand(res, view, residency);
        for handle in &res.texture_refs {
            residency.note_demand(handle.slot, STAGED_DEMAND_FLOOR);
        }
    }

    /// Record every texture of `res` as a user at the strongest demand its
    /// sources place on it. A source whose bounding box cannot beat what its
    /// textures already have in the running sweep is skipped without walking
    /// its placements.
    fn note_cell_demand(res: &CellResources, view: &DemandView, residency: &mut TextureResidency) {
        for source in &res.demand_sources {
            let textures = &res.texture_refs[source.textures.clone()];
            let bound = view.pixels_per_uv(
                source.bounds_min,
                source.bounds_max,
                source.world_per_uv * source.max_scale,
            );
            if textures
                .iter()
                .all(|handle| residency.sweep_demand(handle.slot) >= bound)
            {
                continue;
            }
            let demand = match &source.placements {
                None => bound,
                Some(SourcePlacements {
                    group,
                    scales_start,
                }) => {
                    let instances = &res.object_groups[*group].instances;
                    let scales =
                        &res.placement_scales[*scales_start..*scales_start + instances.len()];
                    placements_demand(
                        view,
                        source.world_per_uv,
                        instances
                            .iter()
                            .zip(scales)
                            .map(|(i, &scale)| (i.aabb_min, i.aabb_max, scale)),
                    )
                }
            };
            for handle in textures {
                residency.note_demand(handle.slot, demand);
            }
        }
    }

    /// `OPENFO4_TEX_TRACE`: one line per traced resident texture with the
    /// source that sets its demand.
    fn trace_textures(&mut self, residency: &TextureResidency) {
        let Some(needle) = self.tex_trace.as_deref() else {
            return;
        };
        if self.last_tex_trace.elapsed() < TEX_TRACE_INTERVAL {
            return;
        }
        self.last_tex_trace = std::time::Instant::now();
        let view = self.demand_view;
        for t in residency.trace_textures(needle, TEX_TRACE_MAX_LINES) {
            info!(
                "tex trace slot {} '{}' {}x{} mips {} resident first_mip {} skip_limit {} wanted {} (cpu {}, feedback {:?}) \
                 demand {} px/uv; view: screen {}x{} fovy {:.1}deg pixel_scale {:.1} lookahead {:.1}; driver: {}",
                t.slot,
                t.path,
                t.width,
                t.height,
                t.mip_count,
                t.first_mip,
                t.skip_limit,
                t.wanted,
                t.cpu_wanted,
                t.feedback_wanted,
                t.demand,
                self.screen.width,
                self.screen.height,
                self.screen.vertical_fov.to_degrees(),
                view.pixel_scale(),
                view.lookahead(),
                self.demand_driver(&view, t.slot),
            );
        }
    }

    /// Every cell holding texture references, drawn or staged, with what it is.
    fn cells_with_kind(&self) -> impl Iterator<Item = (&(i32, i32), &'static str, &CellResources)> {
        let staged = |ring, kind| {
            self.staging
                .cells(ring)
                .iter()
                .map(move |(grid, cell)| (grid, kind, &cell.res))
        };
        self.loaded
            .iter()
            .map(|(grid, res)| (grid, "full", res))
            .chain(self.lod_loaded.iter().map(|(grid, res)| (grid, "lod", res)))
            .chain(staged(Ring::Full, "staged full"))
            .chain(staged(Ring::Lod, "staged lod"))
    }

    /// The source placing the strongest demand on `slot`, described for the trace.
    fn demand_driver(&self, view: &DemandView, slot: u32) -> String {
        let mut best: Option<(f32, String)> = None;
        for (grid, kind, res) in self.cells_with_kind() {
            for source in &res.demand_sources {
                if !res.texture_refs[source.textures.clone()]
                    .iter()
                    .any(|h| h.slot == slot)
                {
                    continue;
                }
                let (pixels, text) = match &source.placements {
                    None => {
                        let pixels = view.pixels_per_uv(
                            source.bounds_min,
                            source.bounds_max,
                            source.world_per_uv,
                        );
                        let distance =
                            view.effective_distance(source.bounds_min, source.bounds_max);
                        (
                            pixels,
                            format!(
                                "terrain world_per_uv {:.2} distance {distance:?}",
                                source.world_per_uv
                            ),
                        )
                    }
                    Some(SourcePlacements {
                        group,
                        scales_start,
                    }) => {
                        let group = &res.object_groups[*group];
                        let scales = &res.placement_scales
                            [*scales_start..*scales_start + group.instances.len()];
                        let Some((pixels, instance, scale)) = group
                            .instances
                            .iter()
                            .zip(scales)
                            .map(|(i, &scale)| {
                                let pixels = view.pixels_per_uv(
                                    Vec3::from(i.aabb_min),
                                    Vec3::from(i.aabb_max),
                                    source.world_per_uv * scale,
                                );
                                (pixels, i, scale)
                            })
                            .max_by(|a, b| a.0.total_cmp(&b.0))
                        else {
                            continue;
                        };
                        let distance = view.effective_distance(
                            Vec3::from(instance.aabb_min),
                            Vec3::from(instance.aabb_max),
                        );
                        let bucket = if instance.flags & INSTANCE_FLAGS_BLEND != 0 {
                            "blend"
                        } else if instance.flags & INSTANCE_FLAGS_DECAL != 0 {
                            "decal"
                        } else if instance.alpha_cutoff > 0.0 {
                            "alphatest"
                        } else {
                            "opaque"
                        };
                        (
                            pixels,
                            format!(
                                "{} x{} bucket {bucket} world_per_uv {:.2} max_scale {:.2} (placement scale {scale:.2}) distance {distance:?}",
                                group.mega_key,
                                group.instances.len(),
                                source.world_per_uv,
                                source.max_scale,
                            ),
                        )
                    }
                };
                if best.as_ref().is_none_or(|(b, _)| pixels > *b) {
                    best = Some((
                        pixels,
                        format!("{kind} cell {grid:?} {text} -> {pixels} px/uv"),
                    ));
                }
            }
        }
        best.map_or_else(|| "none loaded".to_owned(), |(_, text)| text)
    }

    /// The loaded sources that bind `slot`, for the undemanded-texture log: a
    /// full or LOD cell, then its terrain or mesh group with the instance
    /// count and the first instance's flags and alpha cutoff.
    fn describe_texture_owners(&self, slot: u32) -> String {
        const MAX_OWNERS: usize = 3;
        let mut owners = Vec::new();
        'cells: for (grid, kind, res) in self.cells_with_kind() {
            for source in &res.demand_sources {
                if !res.texture_refs[source.textures.clone()]
                    .iter()
                    .any(|handle| handle.slot == slot)
                {
                    continue;
                }
                let what = match &source.placements {
                    None => "terrain".to_owned(),
                    Some(SourcePlacements { group, .. }) => {
                        let group = &res.object_groups[*group];
                        let first = group.instances.first();
                        format!(
                            "{} x{} flags {} alpha_cutoff {}",
                            group.mega_key,
                            group.instances.len(),
                            first.map_or(0, |i| i.flags),
                            first.map_or(0.0, |i| i.alpha_cutoff),
                        )
                    }
                };
                owners.push(format!("{kind} cell {grid:?} {what}"));
                if owners.len() >= MAX_OWNERS {
                    break 'cells;
                }
            }
        }
        if owners.is_empty() {
            "none loaded".to_owned()
        } else {
            owners.join("; ")
        }
    }

    /// Cells for a new demand sweep: the staged cells, whose textures hold
    /// them back, then full-detail cells nearest the camera, then the LOD
    /// cells.
    fn begin_demand_sweep(&self) -> DemandSweep {
        let mut near: Vec<(i32, i32)> = self.loaded.keys().copied().collect();
        if let Some(camera) = self.demand_view.camera() {
            let (cx, cy) = Self::camera_to_grid(camera);
            near.sort_unstable_by_key(|&(gx, gy)| (gx - cx).abs().max((gy - cy).abs()));
        }
        let staged = |ring, set| {
            self.staging
                .cells(ring)
                .keys()
                .map(move |&grid| (grid, set))
        };
        let cells = staged(Ring::Full, SweepSet::StagedFull)
            .chain(staged(Ring::Lod, SweepSet::StagedLod))
            .chain(near.into_iter().map(|grid| (grid, SweepSet::Full)))
            .chain(self.lod_loaded.keys().map(|&grid| (grid, SweepSet::Lod)))
            .collect();
        DemandSweep { cells, next: 0 }
    }

    /// The cell a demand sweep entry names, if it is still there.
    fn sweep_cell(&self, grid: (i32, i32), set: SweepSet) -> Option<&CellResources> {
        match set {
            SweepSet::Full => self.loaded.get(&grid),
            SweepSet::Lod => self.lod_loaded.get(&grid),
            SweepSet::StagedFull => self.staging.get(Ring::Full, grid).map(|cell| &cell.res),
            SweepSet::StagedLod => self.staging.get(Ring::Lod, grid).map(|cell| &cell.res),
        }
    }

    /// Advance the texture demand sweep by at most `DEMAND_SWEEP_BUDGET`. A
    /// sweep (one pass over every resident cell) starts when the camera moved,
    /// the screen changed or cells were released, and replaces the demand when
    /// it completes. Cells integrated meanwhile note their demand directly.
    fn update_texture_demand(&mut self, residency: &mut TextureResidency) {
        let view = self.demand_view;
        if self.sweep.is_none() {
            let view_moved = self
                .last_demand_view
                .is_none_or(|previous| view.differs_from(&previous));
            let release_due =
                self.demand_stale && self.last_demand_pass.elapsed() >= DEMAND_STALE_INTERVAL;
            if !view_moved && !release_due {
                return;
            }
            self.sweep = Some(self.begin_demand_sweep());
            self.last_demand_view = Some(view);
            self.demand_stale = false;
        }

        let _span = info_span!("texture_demand_sweep").entered();
        let started = Instant::now();
        let Some(mut sweep) = self.sweep.take() else {
            return;
        };
        while let Some(&(grid, set)) = sweep.cells.get(sweep.next) {
            sweep.next += 1;
            match (self.sweep_cell(grid, set), set) {
                (Some(res), SweepSet::StagedFull | SweepSet::StagedLod) => {
                    Self::note_staged_cell_demand(res, &view, residency);
                }
                (Some(res), SweepSet::Full | SweepSet::Lod) => {
                    Self::note_cell_demand(res, &view, residency);
                }
                (None, _) => {}
            }
            if started.elapsed() >= DEMAND_SWEEP_BUDGET {
                break;
            }
        }
        if sweep.next >= sweep.cells.len() {
            residency.finish_demand_sweep();
            self.last_demand_pass = Instant::now();
        } else {
            self.sweep = Some(sweep);
        }
    }

    /// The material bind group was just rebuilt. When texture slots were
    /// recycled before that, shadows cast by cells integrated since the last
    /// rebuild may have sampled the previous occupant's texture: re-render
    /// only those regions. Likewise for each resolved placeholder slot: every
    /// resident cell referencing it may have cast alpha-tested shadows with a
    /// white stand-in, so exactly those cells' regions re-render.
    pub(crate) fn on_materials_rebound(&mut self, slots_recycled: bool, placeholder_slots: &[u32]) {
        if !placeholder_slots.is_empty() {
            for res in self.loaded.values().chain(self.lod_loaded.values()) {
                let references_resolved = res
                    .texture_refs
                    .iter()
                    .any(|r| placeholder_slots.contains(&r.slot));
                if let (true, Some(bounds)) = (references_resolved, res.caster_bounds) {
                    self.shadow_invalidations.region(bounds);
                }
            }
        }
        if slots_recycled {
            if self.rebind_overflow {
                self.shadow_invalidations.everything();
            } else {
                for bounds in &self.integrated_since_rebind {
                    self.shadow_invalidations.region(*bounds);
                }
            }
        }
        self.integrated_since_rebind.clear();
        self.rebind_overflow = false;
    }

    /// `loaded` membership or a cell's light slab range changed: invalidates
    /// the per-frame collision-ring reconcile and the lamp candidate cache.
    fn mark_loaded_changed(&mut self) {
        self.collision_ring_dirty = true;
        self.lamp_candidates_dirty = true;
        self.loaded_generation = self.loaded_generation.wrapping_add(1);
    }

    /// Changes whenever the resident cells, or what they carry, change.
    pub(crate) fn loaded_generation(&self) -> u64 {
        self.loaded_generation
    }

    /// Move worker responses off the bounded channel into the (unbounded)
    /// local buffers. Called per frame AND between cell integrations so a
    /// long integrate frame never leaves workers blocked on a full channel.
    fn drain_worker_responses(&mut self) {
        let _span = info_span!("drain_worker_responses").entered();
        while let Ok(response) = self.db_worker_rx.try_recv() {
            // A worker mid-cell when the worldspace switched finishes and
            // ships its result with the old epoch; discard it (its grid key
            // could otherwise alias a freshly requested cell of the new
            // worldspace).
            match response {
                WorkerResponse::Full(r) if r.epoch == self.epoch => self.buffered_full.push_back(r),
                WorkerResponse::Lod(r) if r.epoch == self.epoch => self.buffered_lod.push_back(r),
                // A stale one is abandoned when it is merged: its units go back.
                WorkerResponse::RuntimeObject(r) => self.buffered_runtime.push_back(r),
                stale => drop_off_thread(stale),
            }
        }
    }

    /// The resources of a full-detail cell that come from the worker's result as they are,
    /// taken out of it; the GPU parts are built on top.
    fn cell_resources_from(&mut self, result: &mut CellLoadResult) -> CellResources {
        CellResources {
            residency: self.new_residency(),
            ref_lights: std::mem::take(&mut result.ref_lights),
            collider_payload: result
                .colliders
                .take()
                .map(|batch| (batch, result.baked_colliders.take())),
            items: result
                .items
                .drain(..)
                .map(|item| (item.entity, item))
                .collect(),
            scripts: result.scripts.take(),
            containers: result
                .containers
                .drain(..)
                .map(|container| (container.entity, container))
                .collect(),
            ..CellResources::default()
        }
    }

    /// Stage a full-detail cell result: build its geometry, take its textures and keep it hidden
    /// until `promote_ready_cells` finds them ready. Gated: drops responses whose request marker
    /// was pruned, that left the ring, or that are already resident or staged (double-response
    /// after a re-request). The request marker stays until the cell is promoted. Returns true
    /// when the cell was staged.
    fn stage_full(&mut self, result: &mut CellLoadResult, targets: &mut StreamTargets) -> bool {
        let _span = info_span!("stage_full").entered();
        let grid = result.grid;
        if !self.pending_cells.contains(&grid) || self.staging.holds(Ring::Full, grid) {
            return false;
        }
        if !self.in_full_ring(grid) || self.loaded.contains_key(&grid) {
            self.pending_cells.remove(&grid);
            return false;
        }

        // Held, not registered: sync_collision_ring registers it once the
        // collision ring covers this grid (often this same frame).
        let mut res = self.cell_resources_from(result);

        if let Some(cpu) = result.terrain.take() {
            self.build_terrain_instance(&cpu, false, &result.textures, &mut res, targets);
        }
        {
            let _span = info_span!("build_mesh_groups", groups = result.meshes.len()).entered();
            for group in &result.meshes {
                self.build_mesh_group(group, &result.textures, &mut res, targets);
            }
        }
        Self::add_cell_grass(&mut res, &result.grass, &result.grass_models, targets);
        // Index the REFRs now: dynamic bodies simulate while the cell is staged, and the pose
        // readback keeps their rows where the bodies are by the time it is drawn.
        res.index_references(grid, &mut self.entity_cell);
        self.container_cells.register(grid, res.containers.keys());
        let spawn = DeferredSpawn {
            mesh_groups: result.meshes.len(),
            lights: std::mem::take(&mut result.lights),
            shadow_lamps: std::mem::take(&mut result.shadow_lamps),
            light_models: std::mem::take(&mut result.light_models),
            addon_lights: result.addon_lights,
            navmeshes: std::mem::take(&mut result.navmeshes),
            animated_refs: std::mem::take(&mut result.animated_refs),
            ragdoll_refs: std::mem::take(&mut result.ragdoll_refs),
        };
        index_staged_rows(&mut res);
        self.stage(Ring::Full, grid, res, spawn, targets);
        // The staged cell's static collision registers at once.
        self.collision_ring_dirty = true;
        true
    }

    /// Stage a LOD cell result, same gating as `stage_full`. Returns true when the cell was
    /// staged.
    fn stage_lod(&mut self, result: &mut CellLoadResult, targets: &mut StreamTargets) -> bool {
        let _span = info_span!("stage_lod").entered();
        let grid = result.grid;
        if let Some(reason) = result.load_failure.take() {
            self.lod_pending_cells.remove(&grid);
            self.broken.push(BrokenAsset::LodCell { grid, reason });
            return false;
        }
        if !self.lod_pending_cells.contains(&grid) || self.staging.holds(Ring::Lod, grid) {
            return false;
        }
        if !self.in_lod_ring(grid) || self.lod_loaded.contains_key(&grid) {
            self.lod_pending_cells.remove(&grid);
            return false;
        }

        let mut res = CellResources {
            residency: self.new_residency(),
            ..CellResources::default()
        };
        if let Some(cpu) = result.terrain.take() {
            self.build_terrain_instance(&cpu, true, &result.textures, &mut res, targets);
        }
        for group in &result.meshes {
            self.build_mesh_group(group, &result.textures, &mut res, targets);
        }
        let spawn = DeferredSpawn {
            mesh_groups: result.meshes.len(),
            ..DeferredSpawn::default()
        };
        self.stage(Ring::Lod, grid, res, spawn, targets);
        true
    }

    /// A residency id no cell had before: lamp keys and the grass stage tell integrations apart
    /// by it.
    fn new_residency(&mut self) -> u64 {
        self.next_residency += 1;
        self.next_residency
    }

    /// Every texture a cell is drawn with: its own and its grass's.
    fn cell_textures<'a>(
        res: &'a CellResources,
        grass: &'a GrassStage,
    ) -> impl Iterator<Item = TextureHandle> + 'a {
        let grass_textures = res
            .has_grass
            .then(|| grass.cell_textures(res.residency))
            .into_iter()
            .flatten();
        res.texture_refs.iter().copied().chain(grass_textures)
    }

    /// Hand a built cell to the staging. Its textures get their demand now, so the residency
    /// loads the ones still missing.
    fn stage(
        &mut self,
        ring: Ring,
        grid: (i32, i32),
        res: CellResources,
        spawn: DeferredSpawn,
        targets: &mut StreamTargets,
    ) {
        Self::note_staged_cell_demand(&res, &self.demand_view, targets.residency);
        targets.residency.end_demand_round();
        self.staging.stage(ring, grid, res, spawn);
    }

    /// Promote the staged cells whose textures are all loaded and bound, oldest first, within
    /// the frame's integration budget. A cell still waiting after `TEXTURE_READY_DEADLINE` is
    /// reported as broken. Returns how many cells it promoted.
    fn promote_ready_cells(
        &mut self,
        targets: &mut StreamTargets,
        cell_cap: usize,
        started: Instant,
    ) -> usize {
        let _span = info_span!("promote_ready_cells").entered();
        let judgement = {
            let residency = &*targets.residency;
            let array = &*targets.texture_array;
            let grass = &*targets.grass;
            self.staging.judge(|res, waited| {
                verdict(
                    Self::cell_textures(res, grass)
                        .map(|handle| TextureReadiness::of_handle(residency, array, handle)),
                    waited,
                )
            })
        };
        self.waiting_only_for_binding = judgement.waiting_only_for_binding;
        for (ring, grid) in judgement.overdue {
            let overdue = self.describe_overdue(ring, grid, targets);
            self.broken.push(overdue);
        }

        let mut promoted = 0usize;
        for (ring, grid) in judgement.ready {
            if integration_must_stop(
                self.mode,
                &IntegrationProgress {
                    integrated: promoted,
                    cell_cap,
                    bytes_exhausted: targets.upload_budget.exhausted(),
                    elapsed: started.elapsed(),
                },
            ) {
                break;
            }
            let Some(cell) = self.staging.take(ring, grid) else {
                continue;
            };
            match ring {
                Ring::Full => {
                    self.promote_full(grid, cell, targets);
                    self.full_spawn_rate.record();
                }
                Ring::Lod => {
                    self.promote_lod(grid, cell, targets);
                    self.lod_spawn_rate.record();
                }
            }
            promoted += 1;
        }
        promoted
    }

    /// The broken-asset report of a staged cell whose textures did not get ready in time.
    fn describe_overdue(
        &self,
        ring: Ring,
        grid: (i32, i32),
        targets: &StreamTargets,
    ) -> BrokenAsset {
        let cell = self
            .staging
            .get(ring, grid)
            .expect("an overdue cell is staged");
        let waiting = unready_textures(
            targets.residency,
            targets.texture_array.view_binding(),
            Self::cell_textures(&cell.res, targets.grass),
        );
        BrokenAsset::TexturesOverdue {
            grid,
            lod: ring == Ring::Lod,
            waited: cell.waited(),
            waiting,
        }
    }

    /// Make a staged full-detail cell visible: upload its instances and lights, hand over its
    /// grass, navigation meshes and dynamic objects, and retire the LOD twin it replaces.
    fn promote_full(&mut self, grid: (i32, i32), cell: StagedCell, targets: &mut StreamTargets) {
        let _span = info_span!("promote_full").entered();
        let removed = self.pending_cells.remove(&grid);
        debug_assert!(removed, "a staged cell keeps its request marker");
        let StagedCell { mut res, spawn, .. } = cell;
        self.upload_cell_instances(&mut res, targets);
        if res.has_grass {
            targets.grass.reveal_cell(res.residency);
        }
        res.lights = spawn.lights;
        res.shadow_lamps = spawn.shadow_lamps;
        res.light_models = spawn.light_models;
        self.upload_cell_lights(&mut res, targets);
        self.log_addon_attachments(&res, spawn.addon_lights);
        res.nav_meshes = self.nav.integrate(spawn.navmeshes);

        // Promotion: this grid was resident as LOD — swap the LOD twin out.
        if let Some(old) = self.lod_loaded.remove(&grid) {
            self.retire_cell(&old, targets);
        }

        info!(
            "Cell ({}, {}) ready: {} mesh groups, {} placed lights ({} shadow-type)",
            grid.0,
            grid.1,
            spawn.mesh_groups,
            res.lights.len(),
            res.shadow_lamps.len()
        );
        self.add_cell_tallies(&res);
        res.animated_entities = spawn.animated_refs.iter().map(|refr| refr.entity).collect();
        self.animated_events.extend(
            spawn
                .animated_refs
                .into_iter()
                .map(AnimatedObjectEvent::Added),
        );
        res.ragdoll_entities = spawn.ragdoll_refs.iter().map(|refr| refr.entity).collect();
        self.ragdoll_events
            .extend(spawn.ragdoll_refs.into_iter().map(RagdollEvent::Added));
        if let Some(scripts) = &res.scripts {
            self.script_events
                .push(ScriptCellEvent::Loaded(Arc::clone(scripts)));
        }
        self.loaded.insert(grid, res);
        self.mark_loaded_changed();
    }

    /// Make a staged LOD cell visible. Handles demotion: a previously full-detail cell is
    /// released only now that its LOD replacement is drawn.
    fn promote_lod(&mut self, grid: (i32, i32), cell: StagedCell, targets: &mut StreamTargets) {
        let _span = info_span!("promote_lod").entered();
        let removed = self.lod_pending_cells.remove(&grid);
        debug_assert!(removed, "a staged cell keeps its request marker");
        let mut res = cell.res;
        self.upload_cell_instances(&mut res, targets);

        // Demotion: full-detail twin leaves only now that its replacement is
        // drawn. Its colliders, if it still had any registered, are
        // deregistered by sync_collision_ring when it leaves `loaded`.
        if let Some(old) = self.loaded.remove(&grid) {
            self.mark_loaded_changed();
            self.retire_cell(&old, targets);
        }

        self.add_cell_tallies(&res);
        self.lod_loaded.insert(grid, res);
    }

    /// Roll a cell that became visible into the resident tallies; `finish_retire` rolls it out.
    fn add_cell_tallies(&mut self, res: &CellResources) {
        self.marker_instance_count += res.marker_count;
        self.fx_instance_count += res.fx_count;
        for bucket in 0..DRAW_BUCKET_COUNT {
            self.bucket_potential_total[bucket] += res.bucket_potential[bucket];
        }
    }

    /// Release a staged cell that is no longer wanted, with its hidden grass. It was never drawn,
    /// so it holds no slab ranges or navigation meshes and is not in the tallies.
    fn drop_staged(&mut self, res: &CellResources, targets: &mut StreamTargets) {
        self.demand_stale = true;
        res.forget_references(&mut self.entity_cell);
        self.container_cells.forget(res.containers.keys());
        if res.has_grass {
            with_grass_gpu(targets, |grass, gpu| grass.remove_cell(res.residency, gpu));
        }
        Self::release_cell_buffers(res, targets);
    }

    /// Whether every full-detail cell of the ring has arrived from the workers and is at least
    /// staged, so its static collision is registered; its textures may still load.
    fn full_ring_integrated(&self) -> bool {
        let staged = self.staging.len(Ring::Full);
        self.buffered_full.is_empty()
            && self.pending_cells.len() == staged
            && (staged > 0 || !self.loaded.is_empty())
    }

    /// Every cell of both rings is drawn: none is still requested, buffered or staged (a staged
    /// cell keeps its request marker).
    fn rings_drawn(&self) -> bool {
        self.pending_cells.is_empty()
            && self.lod_pending_cells.is_empty()
            && self.buffered_full.is_empty()
            && self.buffered_lod.is_empty()
            && !self.loaded.is_empty()
    }

    /// Every requested LOD cell has arrived; some may still wait in staging.
    fn lod_ring_integrated(&self) -> bool {
        self.buffered_lod.is_empty() && self.lod_pending_cells.len() == self.staging.len(Ring::Lod)
    }

    /// Whether `grid` holds a full-detail cell, drawn or staged.
    fn holds_full_cell(&self, grid: (i32, i32)) -> bool {
        self.loaded.contains_key(&grid) || self.staging.holds(Ring::Full, grid)
    }

    /// The full-detail cell at `grid`, drawn or staged.
    fn full_cell(&self, grid: (i32, i32)) -> Option<&CellResources> {
        self.loaded
            .get(&grid)
            .or_else(|| self.staging.get(Ring::Full, grid).map(|cell| &cell.res))
    }

    fn full_cell_mut(&mut self, grid: (i32, i32)) -> Option<&mut CellResources> {
        match self.loaded.get_mut(&grid) {
            Some(res) => Some(res),
            None => self
                .staging
                .get_mut(Ring::Full, grid)
                .map(|cell| &mut cell.res),
        }
    }

    /// Whether a drawn or staged full-detail cell holds the placed reference `entity`.
    pub(crate) fn holds_reference(&self, entity: EntityId) -> bool {
        self.entity_cell
            .get(&entity)
            .is_some_and(|&grid| self.full_cell(grid).is_some())
    }

    /// The placed item behind `entity`, in the drawn or staged full-detail cell that holds it.
    pub(crate) fn world_item(&self, entity: EntityId) -> Option<&PlacedItem> {
        let grid = self.entity_cell.get(&entity)?;
        self.full_cell(*grid)?.items.get(&entity)
    }

    /// The placed container behind `entity`, in the drawn or staged full-detail cell that holds it.
    pub(crate) fn world_container(&self, entity: EntityId) -> Option<&PlacedContainer> {
        let grid = self.container_cells.cell_of(entity)?;
        self.full_cell(grid)?.containers.get(&entity)
    }

    /// Takes the item out of the world: out of its cell's items, into the cell's removed set
    /// (so a later registration of the cell never builds its body), and queues the hide of its
    /// rows. The entity keeps its rows until `apply_pending_hides` has written them.
    pub(crate) fn remove_world_item(
        &mut self,
        entity: EntityId,
    ) -> Result<PlacedItem, WorldItemError> {
        let not_an_item = || WorldItemError::NotAnItem(entity);
        let grid = *self.entity_cell.get(&entity).ok_or_else(not_an_item)?;
        let res = self.full_cell_mut(grid).ok_or_else(not_an_item)?;
        let item = take_item(&mut res.items, &mut res.edits, entity).ok_or_else(not_an_item)?;
        let residency = res.residency;
        self.pending_hides.push(PendingHide {
            entity,
            grid,
            residency,
            at: item.position,
        });
        Ok(item)
    }

    /// The leveled item lists the linked references roll from; `None` when the database holds
    /// none.
    pub(crate) fn leveled_lists(&self) -> Option<Arc<LeveledLists>> {
        self.worker_shared.placeholders.lists()
    }

    /// The seed every leveled roll of this session derives from.
    pub(crate) fn session_seed(&self) -> u64 {
        self.worker_shared.rolls.session_seed()
    }

    /// The player level linked references roll at; cells loaded afterwards use it.
    pub(crate) fn set_player_level(&self, level: u32) {
        self.worker_shared.rolls.set_player_level(level);
    }

    /// Puts a dropped stack into the world: allocates its reference key, picks the resident cell
    /// that owns it and asks a worker for its one-object payload, which joins the cell when it
    /// arrives (`integrate_runtime_objects`). `Err` means nothing was recorded; the caller returns
    /// the units. A drop that later cannot join its cell comes back from `take_abandoned_drops`.
    pub(crate) fn spawn_world_item(
        &mut self,
        spec: DroppedItemSpec,
    ) -> Result<EntityId, SpawnItemError> {
        let pickable = self
            .worker_shared
            .base_object_lookup
            .get(&spec.base)
            .is_some_and(|info| info.pickable);
        let spec = checked_drop(spec, pickable)?;
        let (grid, residency) = drop_owner(
            Self::camera_to_grid(spec.position),
            self.current_cell,
            self.interior_cell.is_some(),
            |grid| self.collision_registered.contains(&grid),
            |grid| self.full_cell(grid).map(|res| res.residency),
        )
        .ok_or(SpawnItemError::NoOwnerCell(spec.position))?;
        let ref_key = self.runtime_ref_keys.next_key()?;
        let entity = refr_entity_id(&ref_key);
        self.db_worker_tx
            .send(CellRequest::RuntimeObject(RuntimeObjectRequest {
                spec: spec.clone(),
                ref_key: ref_key.clone(),
                grid,
                residency,
                epoch: self.epoch,
            }))
            .map_err(|_| SpawnItemError::WorkerChannelClosed)?;
        self.pending_drops
            .insert(entity, PendingDrop { ref_key, spec });
        Ok(entity)
    }

    /// Works out the collision box of `form_key` on the thread pool, so its drop finds it ready.
    pub(crate) fn prepare_item_collision_box(&self, form_key: &str) {
        if !self.worker_shared.item_boxes.claim_preparation(form_key) {
            return;
        }
        let shared = Arc::clone(&self.worker_shared);
        let form_key = form_key.to_owned();
        rayon::spawn(move || {
            if let Err(error) = item_collision_box(&shared, &form_key) {
                tracing::debug!("item drop: {error}; a drop of it will be refused");
            }
        });
    }

    /// The box around the collision a dropped `form_key` gets, in its model space. Worked out here
    /// when [`Self::prepare_item_collision_box`] has not finished it, which may read a sidecar.
    pub(crate) fn item_collision_box(&self, form_key: &str) -> Result<CollisionBox, ItemBoxError> {
        if !self.worker_shared.item_boxes.is_known(form_key) {
            tracing::debug!("item drop: collision box of {form_key} worked out on the main thread");
        }
        item_collision_box(&self.worker_shared, form_key)
    }

    /// Drops that will never appear since the last call: the world changed or the owning cell
    /// left before the payload arrived, or the payload holds no body.
    pub(crate) fn take_abandoned_drops(&mut self) -> Vec<AbandonedDrop> {
        std::mem::take(&mut self.abandoned_drops)
    }

    fn abandon_drop(&mut self, spec: DroppedItemSpec, reason: impl std::fmt::Display) {
        let drop = AbandonedDrop::new(spec, reason);
        self.abandoned_drops.push(drop);
    }

    /// Joins every built drop payload to its cell.
    fn integrate_runtime_objects(&mut self, targets: &mut StreamTargets) {
        while let Some(object) = self.buffered_runtime.pop_front() {
            self.integrate_runtime_object(object, targets);
        }
    }

    fn integrate_runtime_object(
        &mut self,
        object: RuntimeObjectResult,
        targets: &mut StreamTargets,
    ) {
        let RuntimeObjectResult {
            entity,
            residency,
            mut payload,
        } = object;
        let Some(PendingDrop { ref_key, spec }) = self.pending_drops.remove(&entity) else {
            debug!("dropped item {entity:?} arrived after its drop was abandoned");
            drop_off_thread(payload);
            return;
        };
        let grid = payload.grid;
        let cell_residency = self.full_cell(grid).map(|res| res.residency);
        let item = payload.items.pop().filter(|item| item.entity == entity);
        let item = match drop_admission(
            payload.epoch == self.epoch,
            cell_residency == Some(residency),
            item,
        ) {
            Ok(item) => item,
            Err(rejection) => {
                self.abandon_drop(spec, rejection);
                drop_off_thread(payload);
                return;
            }
        };
        let Some(slot) = self.full_cell_mut(grid) else {
            error!("dropped item {entity:?}: its admitted cell {grid:?} is gone");
            self.abandon_drop(spec, "its cell is gone");
            return;
        };
        let mut res = std::mem::take(slot);
        self.append_runtime_object(grid, &mut res, &payload, targets);
        let colliders = payload
            .colliders
            .take()
            .map(|batch| (batch, payload.baked_colliders.take()));
        match join_drop(
            item,
            colliders,
            res.dynamic_instances.contains_key(&entity),
            self.collision_registered.contains(&grid).then_some(grid),
            &mut res.items,
            &mut res.edits,
        ) {
            Ok(command) => {
                debug!("{}", drop_in_world_line(&ref_key, &spec));
                self.entity_cell.insert(entity, grid);
                self.sim_commands.extend(command);
            }
            Err(rejection) => self.abandon_drop(spec, rejection),
        }
        if let Some(slot) = self.full_cell_mut(grid) {
            *slot = res;
        } else {
            error!("dropped item {entity:?}: cell {grid:?} vanished while it joined");
        }
        self.demand_stale = true;
        self.mark_loaded_changed();
        drop_off_thread(payload);
    }

    /// Builds the payload's meshes into the cell. A drawn cell gets a new slab range holding all
    /// its instances (the old one is freed only once the new one is written; on failure the old
    /// one stays and the repack places the cell) and its tallies follow; a staged cell uploads
    /// at promotion. Lights, effects, animation and ragdolls of a dropped model are not placed.
    fn append_runtime_object(
        &mut self,
        grid: (i32, i32),
        res: &mut CellResources,
        payload: &CellLoadResult,
        targets: &mut StreamTargets,
    ) {
        let drawn = self.loaded.contains_key(&grid);
        if drawn {
            self.subtract_cell_tallies(res);
        }
        let (attachments, particle_hosts, effects, refractions) = (
            res.addon_attachments.len(),
            res.particle_hosts.len(),
            res.effect_instances.len(),
            res.refraction_instances.len(),
        );
        for group in &payload.meshes {
            self.build_mesh_group(group, &payload.textures, res, targets);
        }
        let left_out = res.addon_attachments.len() - attachments + res.particle_hosts.len()
            - particle_hosts
            + res.effect_instances.len()
            - effects
            + res.refraction_instances.len()
            - refractions
            + payload.lights.len()
            + payload.animated_refs.len()
            + payload.ragdoll_refs.len();
        res.addon_attachments.truncate(attachments);
        res.particle_hosts.truncate(particle_hosts);
        res.effect_instances.truncate(effects);
        res.refraction_instances.truncate(refractions);
        if left_out > 0 {
            let models = payload
                .meshes
                .iter()
                .map(|group| group.model_path.as_ref())
                .collect::<Vec<_>>()
                .join(", ");
            warn_once(&format!("dropped-item-effects {models}"), || {
                format!(
                    "dropped {models} carries {left_out} lights, effects, animations or \
                     ragdolls; it is placed without them"
                )
            });
        }
        if drawn {
            self.upload_cell_instances(res, targets);
            self.add_cell_tallies(res);
        } else {
            index_staged_rows(res);
        }
    }

    /// Register/deregister cell colliders so exactly the resident full cells
    /// within the collision ring of the player are in the rapier world, and
    /// move the sim's dynamic-physics center/radius. The ring is
    /// `max(collision_radius, physics_radius)` so a raised debug radius still
    /// gives dynamic bodies static ground to rest on, while the player keeps at
    /// least the vanilla radius-2 static collision.
    /// Payloads stay in `CellResources` for the cell's whole residency, so a
    /// cell can cross the ring boundary repeatedly at Arc-clone cost — the
    /// shapes are never rebuilt.
    ///
    /// All eligible cells register in the SAME frame deliberately: each
    /// broad-phase fold pays a roughly tree-sized constant (optimization +
    /// refit + full pair scan), so one fold absorbing a whole ring shift
    /// beats spreading the inserts across frames — measured: one-cell-per-
    /// frame throttling produced 5x more folds and 2.5x more >33 ms frames.
    fn sync_collision_ring(&mut self) {
        let _span = info_span!("sync_collision_ring").entered();
        let (cx, cy) = self.current_cell;
        let ring = collision_ring_radius(self.collision_radius, self.physics_radius);
        let in_ring = |g: &(i32, i32)| (g.0 - cx).abs().max((g.1 - cy).abs()) <= ring;

        let key = (self.current_cell, ring);
        let center = (self.current_cell, self.physics_radius);
        if !self.collision_ring_dirty
            && self.collision_sync_key == Some(key)
            && center == self.last_physics_center
        {
            return;
        }
        self.collision_ring_dirty = false;
        self.collision_sync_key = Some(key);

        let stale: Vec<(i32, i32)> = self
            .collision_registered
            .iter()
            .filter(|g| !in_ring(g) || !self.holds_full_cell(**g))
            .copied()
            .collect();
        let mut ring_changed = !stale.is_empty();
        for grid in stale {
            self.collision_registered.remove(&grid);
            self.sim_commands
                .push(SimCommand::RemoveCellColliders { grid });
        }

        for dx in -ring..=ring {
            for dy in -ring..=ring {
                let grid = (cx + dx, cy + dy);
                if self.collision_registered.contains(&grid) {
                    continue;
                }
                let Some(command) = self
                    .full_cell_mut(grid)
                    .and_then(|res| cell_registration(grid, res))
                else {
                    continue;
                };
                self.sim_commands.push(command);
                self.collision_registered.insert(grid);
                ring_changed = true;
            }
        }

        // Drive dynamic-body activation — but only when the active set could have
        // changed: the center/radius moved, or the ring gained/lost a cell (new
        // bodies to promote / despawned bodies). A stationary player's idle
        // frames push nothing, so `sim_commands` stays empty (fast path) and the
        // sim skips its per-frame radius reconcile.
        if ring_changed || center != self.last_physics_center {
            self.sim_commands.push(SimCommand::SetPhysicsCenter {
                grid: self.current_cell,
                radius: self.physics_radius,
            });
            self.last_physics_center = center;
        }
    }

    /// Retire a resident cell: roll its marker tally out of the running
    /// total, then release its GPU resources. Every removal from
    /// `loaded`/`lod_loaded` must come through here so the tally balances
    /// the `+=` in `add_cell_tallies`.
    fn retire_cell(&mut self, res: &CellResources, targets: &mut StreamTargets) {
        self.forget_cell_entities(res);
        self.finish_retire(res, targets);
    }

    /// Unload bookkeeping that must happen at once: a reload of the same grid
    /// before the queued release runs re-indexes its entities.
    fn defer_retire(&mut self, res: CellResources) {
        self.forget_cell_entities(&res);
        self.retire_queue.push_back(res);
    }

    /// The navigation meshes of the resident full-detail and interior cells.
    pub(crate) fn nav_world(&self) -> &NavWorld {
        self.nav.world()
    }

    fn forget_cell_entities(&mut self, res: &CellResources) {
        self.nav.retire(&res.nav_meshes);
        res.forget_references(&mut self.entity_cell);
        self.container_cells.forget(res.containers.keys());
        self.animated_events.extend(
            res.animated_entities
                .iter()
                .map(|entity| AnimatedObjectEvent::Removed(*entity)),
        );
        self.ragdoll_events.extend(
            res.ragdoll_entities
                .iter()
                .map(|entity| RagdollEvent::Removed(*entity)),
        );
        if let Some(scripts) = &res.scripts {
            self.script_events
                .push(ScriptCellEvent::Unloaded(Arc::clone(scripts)));
        }
    }

    /// Ragdoll-capable objects that entered or left residency since the last call.
    pub(crate) fn take_ragdoll_events(&mut self) -> Vec<RagdollEvent> {
        std::mem::take(&mut self.ragdoll_events)
    }

    /// Animated objects that entered or left residency since the last call.
    pub(crate) fn take_animated_events(&mut self) -> Vec<AnimatedObjectEvent> {
        std::mem::take(&mut self.animated_events)
    }

    /// Full-detail cells with script data that were drawn or left since the last call.
    pub(crate) fn take_script_events(&mut self) -> Vec<ScriptCellEvent> {
        std::mem::take(&mut self.script_events)
    }

    /// Whether the database holds the script data; without it scripts stay off.
    pub(crate) fn scripts_available(&self) -> bool {
        self.worker_shared.scripts.available
    }

    /// The compiled scripts the cell workers read ahead, the source of the script machine.
    pub(crate) fn script_files(&self) -> Arc<ScriptPrefetch<InstalledScripts>> {
        Arc::clone(&self.worker_shared.scripts.prefetch)
    }

    /// Every enable-parent relation, once its background read finished.
    pub(crate) fn enable_index(&self) -> EnableIndex {
        Arc::clone(&self.worker_shared.scripts.enable_index)
    }

    /// The persistent references' script data, once its background read finished.
    pub(crate) fn persistent_scripts(&self) -> PersistentScripts {
        Arc::clone(&self.worker_shared.scripts.persistent)
    }

    /// Whether the quest and alias scripts are read ahead, once the background read is done.
    pub(crate) fn quest_scripts_read(&self) -> QuestScriptsRead {
        Arc::clone(&self.worker_shared.scripts.quest_scripts_read)
    }

    /// The enable state scripts set this session, which every later cell load honours.
    pub(crate) fn enable_overlay(&self) -> EnableOverlay {
        self.worker_shared.scripts.overlay.clone()
    }

    /// Release queued cells oldest-first until `budget` is spent (at least one
    /// cell per call, so the queue always makes progress).
    fn drain_retire_queue(&mut self, targets: &mut StreamTargets, budget: std::time::Duration) {
        let start = std::time::Instant::now();
        while let Some(res) = self.retire_queue.pop_front() {
            self.finish_retire(&res, targets);
            drop(res);
            if start.elapsed() >= budget {
                break;
            }
        }
    }

    fn finish_retire(&mut self, res: &CellResources, targets: &mut StreamTargets) {
        let _span = tracing::trace_span!("retire_cell").entered();
        self.demand_stale = true;
        if let Some(bounds) = res.caster_bounds {
            self.shadow_invalidations.region(bounds);
        }
        if res.has_grass {
            with_grass_gpu(targets, |grass, gpu| grass.remove_cell(res.residency, gpu));
        }
        self.subtract_cell_tallies(res);
        Self::release_cell(res, targets);
    }

    /// Roll a drawn cell out of the resident tallies: the inverse of `add_cell_tallies`.
    fn subtract_cell_tallies(&mut self, res: &CellResources) {
        self.marker_instance_count -= res.marker_count;
        self.fx_instance_count -= res.fx_count;
        for bucket in 0..DRAW_BUCKET_COUNT {
            debug_assert!(
                self.bucket_potential_total[bucket] >= res.bucket_potential[bucket],
                "bucket {bucket} potential underflow: resident {} < retiring cell {}",
                self.bucket_potential_total[bucket],
                res.bucket_potential[bucket],
            );
            self.bucket_potential_total[bucket] =
                self.bucket_potential_total[bucket].saturating_sub(res.bucket_potential[bucket]);
        }
    }

    /// Hands the cell's grass to the grass stage, keyed by the cell's residency id, hidden until
    /// the cell is promoted. The buffers it creates count against the frame's upload budget.
    fn add_cell_grass(
        res: &mut CellResources,
        grass: &[CellGrass],
        models: &GrassModels,
        targets: &mut StreamTargets,
    ) {
        if grass.is_empty() {
            return;
        }
        let residency = res.residency;
        let added = with_grass_gpu(targets, |stage, gpu| {
            stage.add_cell(residency, grass, models, gpu)
        });
        res.has_grass = added.holds_grass;
        targets.upload_budget.add(added.uploaded_bytes);
    }

    /// Release every GPU resource a cell owns.
    fn release_cell(res: &CellResources, targets: &mut StreamTargets) {
        {
            let _span = tracing::trace_span!("release_slab_ranges").entered();
            if let Some((offset, count)) = res.instance_range {
                targets.object_instances.free(offset, count, targets.queue);
            }
            if let Some((offset, count)) = res.light_range {
                targets.placed_lights.free(offset, count, targets.queue);
            }
        }
        let _span = tracing::trace_span!("release_cell_buffers").entered();
        Self::release_cell_buffers(res, targets);
    }

    /// Release the refcounted, per-cell resources (mega-buffer slots, splat
    /// layers, texture slots) but NOT the object instance-slab or placed-light
    /// slab ranges. Those are freed by `release_cell` for incremental unloads;
    /// the whole-world teardown in `switch_worldspace` skips that per-cell
    /// free and resets the slabs wholesale instead (see there).
    fn release_cell_buffers(res: &CellResources, targets: &mut StreamTargets) {
        for group in &res.object_groups {
            targets.object_mega.release(&group.mega_key);
        }
        if let Some(key) = &res.terrain_mega_key {
            targets.terrain_mega.release(key);
        }
        for key in &res.splat_keys {
            targets.splatmaps.release(key);
        }
        for &handle in &res.texture_refs {
            if targets.texture_array.release(handle) {
                targets.residency.forget(handle);
            }
        }
    }

    /// Flatten the cell's groups into one contiguous slab range and upload
    /// it: one allocate + one write per cell, ~tens of KB, instead of the old
    /// O(total instances) vec rebuild + 48 MB re-upload per membership
    /// change. On allocation failure (instance buffer at the device cap) the
    /// cell's objects stay invisible until the scheduled repack assigns them
    /// a range. A cell that already has a range (an object joined it) gets a
    /// new one; the old one is freed once the new one is written and kept,
    /// still drawing what it held, when allocation fails.
    fn upload_cell_instances(&mut self, res: &mut CellResources, targets: &mut StreamTargets) {
        let _span = info_span!("upload_cell_instances").entered();
        res.group_base = group_base_offsets(&res.object_groups);
        res.caster_bounds = caster_bounds(res);
        if let Some(bounds) = res.caster_bounds {
            self.shadow_invalidations.region(bounds);
            if self.integrated_since_rebind.len() < MAX_TRACKED_INTEGRATIONS {
                self.integrated_since_rebind.push(bounds);
            } else {
                self.rebind_overflow = true;
            }
        }
        let total: usize = res.object_groups.iter().map(|g| g.instances.len()).sum();
        if total == 0 {
            return;
        }
        let mut flat: Vec<GpuInstance> = Vec::with_capacity(total);
        for group in &res.object_groups {
            flat.extend_from_slice(&group.instances);
        }
        match targets
            .object_instances
            .allocate(total as u32, targets.device, targets.queue)
        {
            Some(offset) => {
                targets.object_instances.write(offset, &flat, targets.queue);
                targets
                    .upload_budget
                    .add((total * std::mem::size_of::<GpuInstance>()) as u64);
                if let Some((old_offset, old_count)) =
                    res.instance_range.replace((offset, total as u32))
                {
                    targets
                        .object_instances
                        .free(old_offset, old_count, targets.queue);
                }
            }
            None => {
                self.needs_repack = true;
            }
        }
    }

    /// Reports the addon attachments of a cell that became resident, naming the node indices no
    /// addon record answers to.
    fn log_addon_attachments(&self, res: &CellResources, lights: u32) {
        if res.addon_attachments.is_empty() {
            return;
        }
        let mut unresolved = 0;
        for attachment in &res.addon_attachments {
            let index = attachment.addon.index;
            if self.worker_shared.addon_nodes.get(index).is_none() {
                unresolved += 1;
                crate::utils::warn_once(&format!("addon_index_unresolved:{index}"), || {
                    format!(
                        "addon node {:?} has index {index}, which no addon record answers to; it spawns nothing",
                        attachment.node_name
                    )
                });
            }
        }
        info!(
            "addon attachments: {} refs, {lights} lights, {unresolved} unresolved",
            res.addon_attachments.len()
        );
    }

    /// Flatten the cell's placed lights into one contiguous slab range and
    /// upload it, mirroring `upload_cell_instances`: on allocation failure the
    /// cell's lights stay dark until the scheduled repack assigns a range.
    fn upload_cell_lights(&mut self, res: &mut CellResources, targets: &mut StreamTargets) {
        if res.lights.is_empty() {
            return;
        }
        let count = res.lights.len() as u32;
        match targets
            .placed_lights
            .allocate(count, targets.device, targets.queue)
        {
            Some(offset) => {
                targets
                    .placed_lights
                    .write(offset, &res.lights, targets.queue);
                targets
                    .upload_budget
                    .add(res.lights.len() as u64 * std::mem::size_of::<GpuPlacedLight>() as u64);
                res.light_range = Some((offset, count));
            }
            None => {
                self.needs_light_repack = true;
            }
        }
    }

    /// Rebuild the whole object slab tightly packed from the per-cell CPU
    /// copies and re-point every cell's range. O(total instances) — the cost of
    /// the old per-membership-change rebuild — but runs only on fragmentation
    /// pressure, a slab allocation failure, or an object mega-buffer
    /// compaction (which invalidates every baked offset anyway).
    fn repack_instances(&mut self, targets: &mut StreamTargets) {
        let _span = info_span!("repack_instances").entered();
        // Cells whose slab allocation failed rendered no casters until now;
        // cached cascades covering them have to render again.
        let newly_placed: Vec<Aabb> = self
            .loaded
            .values()
            .chain(self.lod_loaded.values())
            .filter(|r| r.instance_range.is_none())
            .filter_map(|r| r.caster_bounds)
            .collect();
        let mut cells: Vec<&mut CellResources> = self
            .loaded
            .values_mut()
            .chain(self.lod_loaded.values_mut())
            .collect();
        let total: usize = cells
            .iter()
            .flat_map(|r| r.object_groups.iter())
            .map(|g| g.instances.len())
            .sum();
        let uploaded = repack_slab(
            targets.object_instances,
            &mut cells,
            total,
            |res, packed| {
                for group in &res.object_groups {
                    packed.extend_from_slice(&group.instances);
                }
            },
            |res| &mut res.instance_range,
            targets.device,
            targets.queue,
        );
        self.needs_repack = false;
        for bounds in newly_placed {
            self.shadow_invalidations.region(bounds);
        }
        info!("instance slab repacked: {} live instances", uploaded);
    }

    /// Placed-light twin of `repack_instances`.
    fn repack_lights(&mut self, targets: &mut StreamTargets) {
        let _span = info_span!("repack_lights").entered();
        let mut cells: Vec<&mut CellResources> = self
            .loaded
            .values_mut()
            .chain(self.lod_loaded.values_mut())
            .collect();
        let total: usize = cells.iter().map(|r| r.lights.len()).sum();
        let uploaded = repack_slab(
            targets.placed_lights,
            &mut cells,
            total,
            |res, packed| packed.extend_from_slice(&res.lights),
            |res| &mut res.light_range,
            targets.device,
            targets.queue,
        );
        self.needs_light_repack = false;
        self.mark_loaded_changed();
        info!("placed light slab repacked: {} live lights", uploaded);
    }

    /// Rebuild the terrain instance vec from the resident cells. Cheap
    /// (O(resident cells)); runs on any membership change.
    fn rebuild_terrain_instances(&self, terrain_instances: &mut TerrainInstanceBuffer) {
        terrain_instances.instances.clear();
        for res in self.loaded.values().chain(self.lod_loaded.values()) {
            if let Some(t) = &res.terrain {
                terrain_instances.instances.push(*t);
            }
        }
        terrain_instances.dirty = true;
    }

    /// An object mega-buffer compaction moved every slot: re-read each
    /// group's slot by key and rewrite the offsets baked into its CPU
    /// instance copies. The caller must follow with `repack_instances` to push
    /// the patched copies to the GPU.
    fn patch_object_mega_offsets(&mut self, object_mega: &MegaBuffer) {
        for res in self
            .loaded
            .values_mut()
            .chain(self.lod_loaded.values_mut())
            .chain(self.staging.resources_mut())
        {
            for group in &mut res.object_groups {
                if let Some(slot) = object_mega.slot(&group.mega_key) {
                    for inst in &mut group.instances {
                        inst.index_offset = slot.index_offset;
                        inst.index_count = slot.index_count;
                        inst.vertex_offset = slot.vertex_offset;
                    }
                }
            }
        }
    }

    /// Terrain twin of `patch_object_mega_offsets`; the caller must follow
    /// with `rebuild_terrain_instances`.
    fn patch_terrain_mega_offsets(&mut self, terrain_mega: &MegaBuffer) {
        for res in self
            .loaded
            .values_mut()
            .chain(self.lod_loaded.values_mut())
            .chain(self.staging.resources_mut())
        {
            if let (Some(key), Some(t)) = (&res.terrain_mega_key, res.terrain.as_mut())
                && let Some(slot) = terrain_mega.slot(key)
            {
                t.index_offset = slot.index_offset;
                t.index_count = slot.index_count;
                t.vertex_offset = slot.vertex_offset;
            }
        }
    }

    /// Acquire a texture slot with refcounting and record the reference on the
    /// cell. Exhaustion and load failures return `fallback_slot` with no
    /// recorded reference.
    ///
    /// `preloaded` is the cell's worker-side pre-read (see
    /// `CellLoadResult::textures`): the hot path here is a pure GPU upload. A
    /// texture the worker saw resident but that was evicted before
    /// integration gets a placeholder view and an asynchronous load; the
    /// main thread never reads the disk.
    fn acquire_texture(
        &mut self,
        path: &str,
        fallback_slot: u32,
        srgb: bool,
        preloaded: &Prereads,
        res: &mut CellResources,
        targets: &mut StreamTargets,
    ) -> u32 {
        if let Some(handle) = targets.texture_array.try_add_ref(path) {
            res.texture_refs.push(handle);
            return handle.slot;
        }
        let payload = match preloaded.get(path) {
            Some(Ok(payload)) => Some(payload),
            // The worker already tried and warned about the missing file.
            Some(Err(ReadFailure::Missing)) => return fallback_slot,
            Some(Err(ReadFailure::Broken(reason))) => {
                self.broken.push(BrokenAsset::Texture {
                    path: path.to_owned(),
                    reason: reason.clone(),
                });
                return fallback_slot;
            }
            Some(Err(ReadFailure::Transient(reason))) => {
                debug!(
                    "texture '{path}' pre-read failed for a passing reason, the residency reads it again: {reason}"
                );
                None
            }
            None => None,
        };
        let _span = info_span!("texture_admit").entered();
        // Cells integrate atomically, so one texture-heavy cell would upload
        // all of its payloads in a single frame. Once the frame's byte budget
        // is spent large payloads are handed to the residency as finished
        // reads, which its per-frame budgeted pump applies without more IO.
        let upload_now = !(defer_admit_enabled() && targets.upload_budget.exhausted());
        let mut drained = false;
        loop {
            match admit_texture(
                targets.texture_array,
                targets.residency,
                targets.device,
                targets.queue,
                path,
                srgb,
                fallback_slot,
                payload,
                upload_now,
            ) {
                Admission::Admitted {
                    handle,
                    uploaded_bytes,
                } => {
                    targets.upload_budget.add(uploaded_bytes);
                    res.texture_refs.push(handle);
                    return handle.slot;
                }
                // Array exhausted: nothing was inserted. Cells waiting in the
                // retire queue still hold slots, so release them and retry once.
                Admission::Exhausted if !drained && !self.retire_queue.is_empty() => {
                    drained = true;
                    self.drain_retire_queue(targets, std::time::Duration::MAX);
                }
                Admission::Failed(error) => {
                    self.broken.push(BrokenAsset::Texture {
                        path: path.to_owned(),
                        reason: format!("upload rejected: {error}"),
                    });
                    return fallback_slot;
                }
                Admission::Exhausted => return fallback_slot,
            }
        }
    }

    fn acquire_material_slots(
        &mut self,
        mat: &SubMeshMaterial,
        preloaded: &Prereads,
        res: &mut CellResources,
        targets: &mut StreamTargets,
    ) -> MaterialSlots {
        mat.source().resolve_slots(|role, path| {
            self.acquire_texture(
                path,
                role.fallback_slot(),
                role.is_srgb(),
                preloaded,
                res,
                targets,
            )
        })
    }

    /// Records the placements of a water submesh as water-flagged instances:
    /// kept in the slab so mega-buffer compaction and cell retirement treat
    /// them like any instance, but skipped by every cull and shadow pass. The
    /// water stage reads them back through `for_each_placed_water`. No textures
    /// are acquired: the water shader samples the WATR's own noise textures.
    fn push_water_instances(
        group: &PreparedMeshGroup,
        prepared: &PreparedSubMesh,
        shader: WaterShaderToken,
        slot: &crate::rendering::mega_buffer::MeshSlot,
        res: &mut CellResources,
    ) {
        let group_idx = res.object_groups.len();
        let mut cell_group = CellObjectGroup {
            mega_key: Arc::clone(&prepared.mega_key),
            instances: Vec::with_capacity(group.transforms.len()),
        };
        for (instance_idx, placement) in group.transforms.iter().enumerate() {
            let transform = match &prepared.anim {
                Some(part) => *placement * part.rest_in_model,
                None => *placement,
            };
            let (aabb_min, aabb_max) = world_aabb(prepared.local_aabb.as_ref(), &transform);
            cell_group.instances.push(GpuInstance {
                transform: transform.to_cols_array_2d(),
                aabb_min,
                _pad0: 0.0,
                aabb_max,
                _pad1: 0.0,
                index_offset: slot.index_offset,
                index_count: slot.index_count,
                vertex_offset: slot.vertex_offset,
                material_id: FALLBACK_MATERIAL_ID,
                alpha_cutoff: 0.0,
                alpha_mult: 1.0,
                flags: INSTANCE_FLAGS_WATER,
                _pad2: 0,
            });
            res.water_surfaces.push(WaterRef {
                group: group_idx,
                instance: instance_idx,
                water_type: group.water_type.clone(),
                volume: group.water_volume.clone(),
                shader,
            });
        }
        res.object_groups.push(cell_group);
    }

    /// Records the placements of an effect or refraction submesh for their stage. Such a
    /// submesh never enters the object buffers, so no cull, shadow or texture pass sees it.
    /// Returns whether the submesh was taken; marker placements keep every shape in the object
    /// path, where the marker flag hides them.
    fn push_effect_placements(
        group: &PreparedMeshGroup,
        prepared: &PreparedSubMesh,
        res: &mut CellResources,
    ) -> bool {
        if matches!(prepared.route, ShapeRoute::Object) {
            return false;
        }
        let Some(local_aabb) = prepared.local_aabb else {
            crate::utils::warn_once(&format!("effect-bounds:{}", prepared.mega_key), || {
                format!(
                    "{}: effect shape has no vertices to bound; its {} placements are skipped",
                    prepared.mega_key,
                    group.transforms.len()
                )
            });
            return true;
        };
        match &prepared.route {
            ShapeRoute::Object => return false,
            ShapeRoute::Effect { mesh, material } => {
                res.effect_instances
                    .extend(group.transforms.iter().map(|placement| EffectInstance {
                        mesh: Arc::clone(mesh),
                        material: Arc::clone(material),
                        model: *placement,
                        bounds: local_aabb.transformed(placement),
                    }));
            }
            ShapeRoute::Refraction { mesh, material } => {
                res.refraction_instances
                    .extend(group.transforms.iter().map(|placement| RefractionInstance {
                        mesh: Arc::clone(mesh),
                        material: Arc::clone(material),
                        model: *placement,
                        bounds: local_aabb.transformed(placement),
                    }));
            }
        }
        true
    }

    /// Add every placement of one mesh path to the cell. Geometry upload and
    /// material/texture acquisition happen once per submesh; per-placement work
    /// is just an 8-corner AABB transform and an instance push.
    fn build_mesh_group(
        &mut self,
        group: &PreparedMeshGroup,
        preloaded: &Prereads,
        res: &mut CellResources,
        targets: &mut StreamTargets,
    ) {
        if !group.is_marker {
            res.addon_attachments
                .extend(attachments_of(&group.submeshes.extras, &group.transforms));
            if !is_animated_model(&group.submeshes) {
                res.particle_hosts.extend(particle_hosts_of(
                    &group.model_path,
                    &group.submeshes.extras,
                    &group.transforms,
                ));
            }
        }
        for (submesh_index, prepared) in group.submeshes.iter().enumerate() {
            if !group.is_marker && Self::push_effect_placements(group, prepared, res) {
                continue;
            }
            // Material name already decoded at GLB parse time on the worker
            // (SubMeshMaterial::parse) — no string work here. A material-swap group
            // overrides per-submesh materials (different textures / alpha /
            // cull flags); geometry below stays keyed by path and is shared
            // across variants.
            let mat = group
                .overrides
                .get(submesh_index)
                .and_then(|o| o.as_ref())
                .unwrap_or(&prepared.material);

            // Keyed by submesh index, not texture path: two submeshes of one
            // GLB can share a texture but never share geometry.
            let mesh_key = &prepared.mega_key;
            let Some((slot, fresh)) = targets.object_mega.allocate(
                mesh_key,
                &prepared.mesh.vertices,
                &prepared.mesh.indices,
                targets.device,
                targets.queue,
            ) else {
                // Buffer exhausted even after compaction: render without this
                // submesh rather than crash. allocate() already warned.
                continue;
            };
            if fresh {
                targets.upload_budget.add(
                    (prepared.mesh.vertices.len() * std::mem::size_of::<Vertex>()
                        + prepared.mesh.indices.len() * std::mem::size_of::<u32>())
                        as u64,
                );
            }

            if let Some(shader) = mat.water {
                Self::push_water_instances(group, prepared, shader, &slot, res);
                continue;
            }

            let texture_start = res.texture_refs.len();
            let material_id = match mat.gpu_key() {
                Some(key) => {
                    let slots = self.acquire_material_slots(mat, preloaded, res, targets);
                    if mat.alpha_cutoff > 0.0 && mat.diffuse_path.is_some() {
                        targets.texture_array.mark_alpha_tested(slots.diffuse);
                    }
                    build_gpu_material(
                        &mat.source(),
                        key,
                        slots,
                        targets.cube_array,
                        targets.material_registry,
                    )
                }
                None => FALLBACK_MATERIAL_ID,
            };

            let instance_count = group.transforms.len() as u32;
            let visibility = visibility_flag(group.is_marker, group.is_fx, mat);
            if visibility == INSTANCE_FLAGS_MARKER {
                res.marker_count += instance_count;
            } else if visibility == INSTANCE_FLAGS_HIDDEN_FX {
                res.fx_count += instance_count;
            }
            let flags = material_instance_flags(mat) | visibility;
            for bucket in potential_buckets(flags, mat.alpha_cutoff) {
                res.bucket_potential[bucket] += instance_count;
            }

            let mut cell_group = CellObjectGroup {
                mega_key: Arc::clone(mesh_key),
                instances: Vec::with_capacity(group.transforms.len()),
            };

            let scales_start = res.placement_scales.len();
            let mut bounds_min = Vec3::splat(f32::INFINITY);
            let mut bounds_max = Vec3::splat(f32::NEG_INFINITY);
            let mut max_scale = 0.0f32;
            for placement in &group.transforms {
                let transform = &match &prepared.anim {
                    Some(part) => *placement * part.rest_in_model,
                    None => *placement,
                };
                let (aabb_min, aabb_max) = world_aabb(prepared.local_aabb.as_ref(), transform);
                let scale = max_axis_scale(&transform.to_cols_array_2d());
                res.placement_scales.push(scale);
                max_scale = max_scale.max(scale);
                bounds_min = bounds_min.min(Vec3::from(aabb_min));
                bounds_max = bounds_max.max(Vec3::from(aabb_max));

                cell_group.instances.push(GpuInstance {
                    transform: transform.to_cols_array_2d(),
                    aabb_min,
                    _pad0: 0.0,
                    aabb_max,
                    _pad1: 0.0,
                    index_offset: slot.index_offset,
                    index_count: slot.index_count,
                    vertex_offset: slot.vertex_offset,
                    material_id,
                    alpha_cutoff: mat.alpha_cutoff,
                    alpha_mult: mat.alpha_mult,
                    flags,
                    _pad2: 0,
                });
            }

            // Record this submesh's dynamic-clutter rows so the per-frame pose
            // readback can rewrite them. One row per (this submesh × the REFR's
            // instance); recorded after the push so group_idx is final and a
            // submesh skipped on mega-allocation failure contributes none.
            let group_idx = res.object_groups.len();
            for (instance_idx, entity) in group.entities.iter().enumerate() {
                if let Some(entity) = entity {
                    res.ref_rows
                        .entry(*entity)
                        .or_default()
                        .push((group_idx, instance_idx));
                }
            }
            let moving_joint = prepared
                .anim
                .as_ref()
                .filter(|part| !group.dynamic && part.is_moving())
                .map(|part| part.joint);
            if group.dynamic || group.ragdoll || moving_joint.is_some() {
                for (i, entity) in group.entities.iter().enumerate() {
                    if let Some(entity) = entity {
                        let scale = group.transforms[i].to_scale_rotation_translation().0.x;
                        res.dynamic_instances
                            .entry(*entity)
                            .or_default()
                            .push(DynRow {
                                group_idx,
                                instance_idx: i,
                                local_aabb: prepared.local_aabb,
                                scale,
                                local: group.locals.get(i).copied().unwrap_or(Mat4::IDENTITY),
                                joint: moving_joint,
                                last_transform: Mat4::NAN,
                            });
                    }
                }
            }

            res.object_groups.push(cell_group);
            if res.texture_refs.len() > texture_start {
                res.demand_sources.push(DemandSource {
                    textures: texture_start..res.texture_refs.len(),
                    world_per_uv: prepared.world_per_uv,
                    bounds_min,
                    bounds_max,
                    max_scale,
                    placements: Some(SourcePlacements {
                        group: group_idx,
                        scales_start,
                    }),
                });
            }
        }
    }

    fn build_terrain_instance(
        &mut self,
        cpu: &terrain::TerrainCellCpu,
        lod: bool,
        preloaded: &Prereads,
        res: &mut CellResources,
        targets: &mut StreamTargets,
    ) {
        if !lod {
            res.land_lowest_y = Some(cpu.world_bounds().0.y);
        }
        // Full and LOD variants are distinct geometry — distinct keys, or a
        // promotion would forever return the cached LOD slot.
        let variant = if lod { "lod" } else { "full" };
        let mesh_key = format!("terrain_{}_{}_{}", variant, cpu.grid_x, cpu.grid_y);
        let Some((slot, fresh)) = targets.terrain_mega.allocate(
            &mesh_key,
            &cpu.vertices,
            &cpu.indices,
            targets.device,
            targets.queue,
        ) else {
            // Buffer exhausted even after compaction: skip this cell's terrain.
            return;
        };
        if fresh {
            targets.upload_budget.add(
                (cpu.vertices.len() * std::mem::size_of::<Vertex>()
                    + cpu.indices.len() * std::mem::size_of::<u32>()) as u64,
            );
        }
        res.terrain_mega_key = Some(mesh_key);

        let (bounds_min, bounds_max) = cpu.world_bounds();
        let world_per_uv = cpu.world_per_uv();
        let texture_start = res.texture_refs.len();
        let (splat_layers, layer_indices, flags) = if let Some(tile) = &cpu.baked_tile {
            // Baked level-4 LOD tile: one shared texture (up to 16 cells per
            // tile via the refcount), no splat slot consumed — the shader
            // ignores splat weights when TERRAIN_FLAGS_BAKED is set. A load
            // failure here, despite the worker's existence check, leaves the
            // magenta FALLBACK_SLOT as the deliberate last resort.
            let slot = self.acquire_texture(tile, FALLBACK_SLOT, true, preloaded, res, targets);
            let mut layer_indices = [FALLBACK_SLOT; terrain::MAX_LAYERS];
            layer_indices[0] = slot;
            (
                [SPLAT_FALLBACK_LAYER, NO_SPLAT_LAYER],
                layer_indices,
                [TERRAIN_FLAGS_BAKED, 0, 0, 0],
            )
        } else {
            // Splat data is identical for full and LOD variants — shared key;
            // the refcount covers the promotion/demotion overlap window.
            let mut splat_layers = [SPLAT_FALLBACK_LAYER, NO_SPLAT_LAYER];
            for (i, pixels) in cpu.splatmaps.iter().enumerate() {
                let splat_key = format!("splatmap_{}_{}_{i}", cpu.grid_x, cpu.grid_y);
                let mut layer = targets
                    .splatmaps
                    .acquire(&splat_key, &pixels[..], targets.queue);
                if layer == SPLAT_FALLBACK_LAYER && !self.retire_queue.is_empty() {
                    self.drain_retire_queue(targets, std::time::Duration::MAX);
                    layer = targets
                        .splatmaps
                        .acquire(&splat_key, &pixels[..], targets.queue);
                }
                if layer != SPLAT_FALLBACK_LAYER {
                    res.splat_keys.push(splat_key);
                    splat_layers[i] = layer;
                }
            }

            // Layer textures
            let mut layer_indices = [0u32; terrain::MAX_LAYERS];
            for (i, path_opt) in cpu.texture_paths.iter().enumerate() {
                if let Some(path) = path_opt {
                    // Key construction pinned to the worker's pre-read
                    // (db_worker's preload_textures block): both sites must
                    // build byte-identical strings.
                    let tex_path = terrain_layer_texture_key(path);
                    layer_indices[i] = self.acquire_texture(
                        &tex_path,
                        FALLBACK_SLOT,
                        true,
                        preloaded,
                        res,
                        targets,
                    );
                }
            }
            (splat_layers, layer_indices, [0u32; 4])
        };

        if res.texture_refs.len() > texture_start {
            res.demand_sources.push(DemandSource {
                textures: texture_start..res.texture_refs.len(),
                world_per_uv,
                bounds_min,
                bounds_max,
                max_scale: 1.0,
                placements: None,
            });
        }

        let cell_aabb_min = [
            cpu.grid_x as f32 * CELL_SIZE_WORLD,
            -1000.0,
            -((cpu.grid_y + 1) as f32 * CELL_SIZE_WORLD),
        ];
        let cell_aabb_max = [
            (cpu.grid_x + 1) as f32 * CELL_SIZE_WORLD,
            5000.0,
            -(cpu.grid_y as f32 * CELL_SIZE_WORLD),
        ];

        res.terrain = Some(GpuTerrainInstance {
            aabb_min: cell_aabb_min,
            _pad0: 0.0,
            aabb_max: cell_aabb_max,
            _pad1: 0.0,
            index_offset: slot.index_offset,
            index_count: slot.index_count,
            vertex_offset: slot.vertex_offset,
            splat_layer: splat_layers[0],
            layer_indices: [
                layer_indices[0],
                layer_indices[1],
                layer_indices[2],
                layer_indices[3],
            ],
            splat_layer_hi: splat_layers[1],
            _pad2: 0,
            _pad3: 0,
            _pad4: 0,
            layer_indices_hi: [
                layer_indices[4],
                layer_indices[5],
                layer_indices[6],
                layer_indices[7],
            ],
            flags,
        });
    }

    pub(crate) fn camera_to_grid(eye: Vec3) -> (i32, i32) {
        let gx = (eye.x / CELL_SIZE_WORLD).floor() as i32;
        let gy = (-eye.z / CELL_SIZE_WORLD).floor() as i32;
        (gx, gy)
    }

    /// Where the player is for the ambient music: the worldspace or loaded interior, the grid cell
    /// and the point in Bethesda units.
    pub(crate) fn music_place(&self, eye: Vec3) -> PlaceSnapshot {
        Self::place_snapshot(&self.worldspace, self.interior_cell.as_deref(), eye)
    }

    /// Where the player is for the quests: the worldspace or loaded interior and the grid cell.
    pub(crate) fn player_place(&self, eye: Vec3) -> PlayerPlace {
        PlayerPlace {
            worldspace: self.worldspace.clone(),
            interior_cell: self.interior_cell.clone(),
            grid: Self::camera_to_grid(eye),
        }
    }

    fn place_snapshot(worldspace: &str, interior_cell: Option<&str>, eye: Vec3) -> PlaceSnapshot {
        let point = bethesda_space::position_from_engine(eye);
        PlaceSnapshot {
            worldspace: worldspace.to_string(),
            interior_cell: interior_cell.map(str::to_string),
            grid: Self::camera_to_grid(eye),
            point_beth: (point.x, point.y),
        }
    }

    /// Bethesda world position (the `placed_objects` / XTEL coordinate space) to an
    /// engine-space position: `(x, z, -y) * SCALE`. The single source of truth for
    /// this mapping — shared by the per-object placement, the interior/teleport
    /// boot precompute, and the `OPENFO4_SPAWN` dev override.
    pub(crate) fn beth_to_engine(x: f32, y: f32, z: f32) -> Vec3 {
        bethesda_space::position_to_engine(x, y, z)
    }

    pub(crate) fn starting_position(&self) -> Vec3 {
        let x = self.starting_cell.0 as f32 * CELL_SIZE_WORLD + CELL_SIZE_WORLD * 0.5;
        let z = -(self.starting_cell.1 as f32 * CELL_SIZE_WORLD + CELL_SIZE_WORLD * 0.5);
        Vec3::new(x, 200.0, z)
    }

    pub(crate) fn initial_load(&mut self, camera_eye: Vec3) {
        self.current_cell = WorldStreamer::camera_to_grid(camera_eye);
        self.set_demand_camera(Some(camera_eye));
        info!(
            "Initial load at cell ({}, {})",
            self.current_cell.0, self.current_cell.1
        );
        self.begin_load();
    }

    /// Call on every frame the streamer update is skipped (menus), so the
    /// first update after the pause does not record the pause as a slow
    /// frame in `worst_frame_ms`.
    pub fn suspend_frame_meter(&mut self) {
        self.load_frames.suspend();
        self.staging.suspend();
    }

    /// Whether the material bind group should be rebuilt now rather than after its debounce: a
    /// load behind the loading screen has staged cells waiting for nothing else.
    pub(crate) fn wants_views_bound_now(&self) -> bool {
        self.mode == LoadMode::Loading && self.waiting_only_for_binding
    }

    /// Arm the spawn-completion instrumentation (the timer + per-ring finish
    /// markers the `SPAWN_PROGRESS/SPAWN_COMPLETE` logging reads). Shared by every
    /// load entry point — ring load (`begin_load`) and single-cell interior load
    /// (`enter_interior`) — so the auto-drop back to Streaming fires for each.
    fn arm_spawn_timer(&mut self) {
        self.spawn_timer = Some(std::time::Instant::now());
        self.spawn_full = RingTimes::default();
        self.spawn_lod = RingTimes::default();
        self.full_ring_signal.arm();
        self.spawn_progress_tick = 0;
        self.load_frames.reset();
    }

    /// Arm the spawn-completion instrumentation and request the full + LOD
    /// rings around `current_cell`. Shared by `initial_load` (boot) and
    /// `switch_worldspace`; both set `current_cell` first.
    fn begin_load(&mut self) {
        self.arm_spawn_timer();

        // Requests go out nearest-first (see `nearest_first`). A spatially
        // interleaved order was tried and measured SLOWER cold — under the
        // narrow loader pool, adjacent in-flight cells are better, because one
        // shared load unblocks many cells at once.
        let grids = self.desired_cells();
        self.request_cells(&grids);
        let lod_grids = self.desired_lod_cells();
        self.request_lod_cells(&lod_grids);
    }

    /// Advance the worldspace generation. The plain `epoch` (compared on the
    /// main thread in `drain_worker_responses`) and the shared `epoch_arc` (read
    /// by workers) must always hold the same value; this is the only site that
    /// advances either, so they cannot drift.
    fn bump_epoch(&mut self) {
        self.epoch += 1;
        self.epoch_arc.store(self.epoch, Ordering::Release);
    }

    /// Tear down the current worldspace and begin streaming `worldspace`,
    /// starting at `start_cell` (precomputed per worldspace at boot, so no DB
    /// query runs on this frame). Releases every resident cell's GPU resources,
    /// drops the in-flight pipeline, and bumps the epoch so superseded worker
    /// requests/results are discarded. Returns the new player start position;
    /// the caller applies the queued collider removals (`take_sim_commands`) +
    /// `flush_colliders`, then moves the camera and teleports the player.
    ///
    /// The worker-side memo caches are intentionally NOT evicted: the
    /// per-worldspace maps (`persistent_by_grid`, `ws_editor_ids`, `tile_exists`)
    /// are keyed by worldspace, so the old entries are never read again (and are
    /// reused on a switch back), while the path-keyed caches are
    /// worldspace-independent. They grow by one entry per distinct worldspace
    /// visited — bounded, but a focused eviction pass is tracked separately.
    ///
    /// Safe to re-invoke for rapid re-selection: each call is a full teardown
    /// and reset, and the epoch bump invalidates anything still in flight. It
    /// is NOT an equality no-op — the caller is responsible for skipping a call
    /// whose target equals the current worldspace (a same-worldspace call would
    /// pointlessly tear the world down and teleport to its start).
    pub(crate) fn switch_worldspace(
        &mut self,
        worldspace: &str,
        start_cell: (i32, i32),
        targets: &mut StreamTargets,
    ) -> Vec3 {
        // Leaving any interior view: a worldspace switch is always a fresh
        // worldspace load, even back to the one whose name we still hold.
        self.interior_cell = None;
        self.teardown_resident(targets);

        self.worldspace = worldspace.to_string();
        self.starting_cell = start_cell;
        self.current_cell = start_cell;
        let start = self.starting_position();
        self.set_demand_camera(Some(start));

        // Fast-fill like boot unless the user pinned a mode; begin_load re-arms
        // the spawn-complete instrumentation so the auto-drop back to Streaming
        // fires for this load too.
        if !self.mode_pinned {
            self.apply_mode(LoadMode::Loading);
        }
        Self::spawn_persistent_prefetch(&self.db_path, &self.worker_shared, worldspace);
        self.begin_load();

        info!(
            "Worldspace -> {} (epoch {}), start cell ({}, {})",
            worldspace, self.epoch, start_cell.0, start_cell.1
        );

        self.starting_position()
    }

    /// Release every resident cell and supersede the in-flight pipeline — the
    /// teardown shared by `switch_worldspace` and `enter_interior`. Deregisters
    /// colliders (queued for the caller to apply *before* teleporting), frees
    /// every per-cell GPU buffer, resets the running tallies, clears the
    /// pending/buffered sets, bumps the epoch + purges the request channel so
    /// superseded work is dropped, and resets the GPU instance stores. Leaves
    /// `worldspace`/`interior_cell`/`current_cell` for the caller to set.
    fn teardown_resident(&mut self, targets: &mut StreamTargets) {
        self.shadow_invalidations.everything();
        with_grass_gpu(targets, GrassStage::clear_cells);
        self.demand_stale = true;
        // Deregister colliders before their payloads are freed. The caller
        // drains these (take_sim_commands) and applies them to the sim before
        // teleporting the player, so the ground-snap can't latch onto the old
        // content's terrain at an aliased grid.
        for grid in std::mem::take(&mut self.collision_registered) {
            self.sim_commands
                .push(SimCommand::RemoveCellColliders { grid });
        }
        // Per-cell refcounted release (see release_cell_buffers); the instance
        // stores are reset wholesale below, not freed per-cell — a full-world
        // teardown of thousands of cells would otherwise issue thousands of
        // slab frees (heap alloc + GPU zeroing write each), all discarded by
        // the same-frame repack.
        for res in std::mem::take(&mut self.retire_queue) {
            Self::release_cell_buffers(&res, targets);
        }
        for (_, res) in self.loaded.drain() {
            Self::release_cell_buffers(&res, targets);
        }
        self.mark_loaded_changed();
        self.nav.clear();
        for (_, res) in self.lod_loaded.drain() {
            Self::release_cell_buffers(&res, targets);
        }
        for res in self.staging.drain_all() {
            Self::release_cell_buffers(&res, targets);
        }
        self.waiting_only_for_binding = false;
        self.marker_instance_count = 0;
        self.fx_instance_count = 0;
        self.bucket_potential_total = [0; DRAW_BUCKET_COUNT];
        // The drained cells took their dynamic-instance maps with them; the sim
        // despawns the bodies via the RemoveCellColliders pushed above. Reset the
        // physics-center tracker so the new content's first ring sync re-pushes.
        self.entity_cell.clear();
        self.container_cells.clear();
        self.pending_hides.clear();
        self.slot_writes.clear();
        self.light_writes.clear();
        self.buffered_runtime.clear();
        for (_, PendingDrop { spec, .. }) in std::mem::take(&mut self.pending_drops) {
            self.abandon_drop(spec, "the world was torn down");
        }
        self.animated_events.clear();
        self.animated_events.push(AnimatedObjectEvent::Cleared);
        self.ragdoll_events.clear();
        self.ragdoll_events.push(RagdollEvent::Cleared);
        self.script_events.clear();
        self.script_events.push(ScriptCellEvent::Cleared);
        self.last_physics_center = ((i32::MIN, i32::MIN), i32::MIN);

        // Supersede the in-flight pipeline: bump the generation, then purge the
        // request channel in one shot so the superseded backlog can't pile up
        // (it would otherwise drain only one entry per worker pull — slow under
        // a pinned single-worker mode, and unbounded across rapid re-selection).
        // The per-pull epoch skip in db_worker stays as a cheap backstop for the
        // window between a worker's recv and this drain; results a worker is
        // mid-producing arrive stale and are dropped in drain_worker_responses.
        self.pending_cells.clear();
        self.lod_pending_cells.clear();
        self.missing_full.clear();
        self.missing_lod.clear();
        self.buffered_full.clear();
        self.buffered_lod.clear();
        self.bump_epoch();
        while self.req_rx.try_recv().is_ok() {}

        // Reset the GPU instance stores now that no cells are resident. The
        // object and placed-light slabs are reset by the unconditional repacks
        // in update_gpu_driven (needs_repack / needs_light_repack ->
        // reset_packed over the now-empty cells); the terrain
        // instance vec has no repack path, so clear+dirty it here — otherwise
        // the switch frame sees membership_changed == false and the terrain
        // cull keeps dispatching the old content's instances over freed mega
        // ranges until the first new cell integrates.
        self.needs_repack = true;
        self.needs_light_repack = true;
        self.rebuild_terrain_instances(targets.terrain_instances);
    }

    /// Tear down the current content and load a single interior cell (resolved
    /// by `cell_form_key`), keyed at `grid` — the interior's precomputed
    /// anchor grid. `current_cell` is parked there and the camera-driven ring
    /// is frozen (see `update_gpu_driven`), so the one cell stays resident and
    /// in the collision ring however the player moves. Returns the player start
    /// position (`start_world_pos`); the caller applies the queued collider
    /// removals + `flush_colliders`, enables sim interior mode, then teleports.
    ///
    /// Fails when the cell request cannot be sent. The old content is already torn down
    /// by then and no cell is pending, so the caller must not teleport into the void.
    pub(crate) fn enter_interior(
        &mut self,
        cell_form_key: &str,
        grid: (i32, i32),
        start_world_pos: Vec3,
        targets: &mut StreamTargets,
    ) -> Result<Vec3, InteriorRequestError> {
        self.teardown_resident(targets);
        self.interior_cell = Some(cell_form_key.to_string());
        self.set_demand_camera(None);
        self.starting_cell = grid;
        self.current_cell = grid;

        if !self.mode_pinned {
            self.apply_mode(LoadMode::Loading);
        }
        self.arm_spawn_timer();

        // One frozen cell, requested directly by form_key: no ring, no LOD, and
        // no worldspace-persistent prefetch (interiors have none).
        request_interior(
            &self.db_worker_tx,
            &mut self.pending_cells,
            cell_form_key,
            grid,
            self.epoch,
        )?;

        info!(
            "Interior -> {} (epoch {}), start cell ({}, {})",
            cell_form_key, self.epoch, grid.0, grid.1
        );

        Ok(start_world_pos)
    }

    /// Whether a single interior cell is loaded in place of a worldspace.
    pub(crate) fn in_interior(&self) -> bool {
        self.interior_cell.is_some()
    }

    /// The `form_key` of the loaded interior cell, if any — the single source of
    /// truth the debug dropdown reads to show its current selection.
    /// Every shadow-type lamp of the resident full-detail cells whose lights
    /// have a slab range.
    pub(crate) fn shadow_lamp_candidates(&mut self, out: &mut Vec<LampCandidate>) {
        if !std::mem::take(&mut self.lamp_candidates_dirty) {
            return;
        }
        let _span = info_span!("shadow_lamp_candidates").entered();
        out.clear();
        for res in self.loaded.values() {
            let Some((offset, _)) = res.light_range else {
                continue;
            };
            out.extend(res.shadow_lamps.iter().map(|source| LampCandidate {
                key: LampKey {
                    residency: res.residency,
                    light_index: source.light_index,
                },
                light: res.lights[source.light_index as usize],
                spec: source.spec,
                slab_index: offset + source.light_index,
            }));
        }
    }

    /// The caller dropped its candidate list; the next request must rebuild it.
    pub(crate) fn invalidate_lamp_candidates(&mut self) {
        self.lamp_candidates_dirty = true;
    }

    pub(crate) fn take_shadow_invalidations(&mut self) -> ShadowInvalidations {
        self.shadow_invalidations.take()
    }

    pub(crate) fn current_interior(&self) -> Option<&str> {
        self.interior_cell.as_deref()
    }

    /// Every resident water instance (full-detail cells only), read from the
    /// CPU mirror of the instance slab so offsets stay current across
    /// mega-buffer remaps.
    pub(crate) fn for_each_placed_water(&self, mut visit: impl FnMut(PlacedWater<'_>)) {
        for res in self.loaded.values() {
            for water in &res.water_surfaces {
                let instance = &res.object_groups[water.group].instances[water.instance];
                visit(PlacedWater {
                    transform: Mat4::from_cols_array_2d(&instance.transform),
                    aabb_min: Vec3::from(instance.aabb_min),
                    aabb_max: Vec3::from(instance.aabb_max),
                    index_offset: instance.index_offset,
                    index_count: instance.index_count,
                    vertex_offset: instance.vertex_offset,
                    water_type: water.water_type.as_deref(),
                    shader: water.shader,
                    volume: water.volume.as_ref(),
                });
            }
        }
    }

    /// Every effect-shader placement of the resident full-detail cells, for the effect stage.
    pub(crate) fn for_each_effect_instance(&self, mut visit: impl FnMut(&EffectInstance)) {
        for res in self.loaded.values() {
            res.effect_instances.iter().for_each(&mut visit);
        }
    }

    /// Every heat-haze placement of the resident full-detail cells, for the refraction stage.
    pub(crate) fn for_each_refraction_instance(&self, mut visit: impl FnMut(&RefractionInstance)) {
        for res in self.loaded.values() {
            res.refraction_instances.iter().for_each(&mut visit);
        }
    }

    /// Every addon node of the placed models of the resident full-detail cells, with the engine
    /// transform the addon attaches at. Attachments live and die with their cell.
    pub(crate) fn for_each_addon_attachment(&self, mut visit: impl FnMut(AddonAttachment<'_>)) {
        for res in self.loaded.values() {
            for (ordinal, attachment) in res.addon_attachments.iter().enumerate() {
                visit(AddonAttachment {
                    key: AttachmentKey {
                        residency: res.residency,
                        ordinal: ordinal as u32,
                    },
                    node_name: &attachment.node_name,
                    addon: &attachment.addon,
                    transform: attachment.transform,
                });
            }
        }
    }

    /// Every placed light of the resident full-detail cells as the GPU slab holds it
    /// (pre-animation colour), for the lights an effect draw is lit by.
    pub(crate) fn for_each_placed_light(&self, mut visit: impl FnMut(LightKey, &GpuPlacedLight)) {
        for res in self.loaded.values() {
            for (light_index, light) in res.lights.iter().enumerate() {
                visit(
                    LightKey {
                        residency: res.residency,
                        light_index: light_index as u32,
                    },
                    light,
                );
            }
        }
    }

    /// Every placed light of the resident full-detail cells whose record names a light model,
    /// which may animate it.
    pub(crate) fn for_each_model_light(&self, mut visit: impl FnMut(ModelLight<'_>)) {
        for res in self.loaded.values() {
            for source in &res.light_models {
                visit(ModelLight {
                    key: LightKey {
                        residency: res.residency,
                        light_index: source.light_index,
                    },
                    slab_index: res
                        .light_range
                        .map(|(offset, _)| offset + source.light_index),
                    base: &res.lights[source.light_index as usize],
                    model: &source.model,
                    frame: source.frame,
                });
            }
        }
    }

    /// Every placed model of the resident full-detail cells that carries particle systems of
    /// its own.
    pub(crate) fn for_each_particle_host(&self, mut visit: impl FnMut(ParticleHost<'_>)) {
        for res in self.loaded.values() {
            for (ordinal, host) in res.particle_hosts.iter().enumerate() {
                visit(ParticleHost {
                    key: AttachmentKey {
                        residency: res.residency,
                        ordinal: ordinal as u32,
                    },
                    model_path: &host.model_path,
                    transform: host.transform,
                });
            }
        }
    }

    /// The addon record a node index stands for.
    pub(crate) fn addon_node(
        &self,
        index: i32,
    ) -> Option<&crate::assets::db::addon_nodes::AddonNode> {
        self.worker_shared.addon_nodes.get(index)
    }

    /// Every resident full-detail cell with terrain: the cells FO4 would have
    /// loaded, which get their own water surface (`water_world::cell_water`).
    pub(crate) fn for_each_loaded_cell(&self, mut visit: impl FnMut(LoadedCell)) {
        for (&(x, y), res) in &self.loaded {
            if let Some(land_lowest_y) = res.land_lowest_y {
                visit(LoadedCell {
                    x,
                    y,
                    land_lowest_y,
                });
            }
        }
    }

    /// Resolve a worldspace's player start grid: the most-populated gridded
    /// cell, else (0,0). The fallback cases are distinguished, not lumped: an
    /// empty worldspace (no populated gridded cell) and a row with a null grid
    /// coordinate are expected and logged at info/warn, while a genuine query
    /// failure is surfaced as a warn rather than silently swallowed. Run at boot
    /// (the streamer's own start, and the debug dropdown's per-worldspace
    /// precompute) so a switch never pays this query on a render frame.
    pub(crate) fn resolve_start_cell(db: &DbClient, worldspace: &str) -> (i32, i32) {
        match db.get_populated_cell(worldspace) {
            Ok(c) => {
                if let (Some(x), Some(y)) = (c.grid_x, c.grid_y) {
                    (i32::from(x), i32::from(y))
                } else {
                    warn!(
                        "worldspace {worldspace}: populated cell has a null grid coordinate; starting at (0, 0)"
                    );
                    (0, 0)
                }
            }
            Err(e) => {
                if let Some(rusqlite::Error::QueryReturnedNoRows) =
                    e.downcast_ref::<rusqlite::Error>()
                {
                    info!(
                        "worldspace {worldspace} has no populated gridded cell; starting at (0, 0)"
                    );
                } else {
                    warn!("worldspace {worldspace}: start-cell query failed: {e}");
                }
                (0, 0)
            }
        }
    }

    /// Saves the collider-cache sidecar hash index off the main thread: the
    /// initial load has just hashed every sidecar its cells needed.
    fn flush_sidecar_hash_index_in_background(&self) {
        let shared = self.worker_shared.clone();
        let spawned = thread::Builder::new()
            .name("sidecar_hash_index_flush".into())
            .spawn(move || {
                crate::utils::lower_thread_priority();
                shared.bake_cache.flush_sidecar_index();
            });
        if let Err(e) = spawned {
            tracing::warn!("collision cache: can't start the index flush thread: {e}");
        }
    }

    /// Warm a worldspace's persistent REFRs on a background thread before the
    /// pool needs them (see `worldspace_persistents`). Opens its own read-only
    /// connection from the path; a spawn or open failure only forfeits the
    /// prefetch (the pool falls back to the lock-guarded lazy load).
    fn spawn_persistent_prefetch(db_path: &str, shared: &Arc<WorkerShared>, worldspace: &str) {
        let shared = shared.clone();
        let worldspace = worldspace.to_string();
        let db_path = db_path.to_string();
        let spawned = thread::Builder::new()
            .name("persistent_prefetch".into())
            .spawn(move || {
                crate::utils::lower_thread_priority();
                match DbClient::new(&db_path) {
                    Ok(db) => {
                        // Load failures are logged inside; the call only fills the shared cache.
                        drop(worldspace_persistents(&db, &shared, &worldspace));
                    }
                    Err(e) => warn!("persistent prefetch: failed to open DB: {e}"),
                }
            });
        if let Err(e) = spawned {
            warn!("persistent prefetch: failed to spawn thread: {e}");
        }
    }

    /// On a background thread, reads ahead the scripts every placed reference's scripts extend,
    /// then the enable-parent index (see `EnableIndex`), then the persistent references' script
    /// data (see `PersistentScripts`). Opens its own read-only connection from the path; a spawn
    /// or open failure leaves both empty: Enable and Disable then reach no children, and
    /// persistent references attach only when their cell is drawn.
    fn spawn_script_data_read(db_path: &str, shared: &Arc<WorkerShared>) {
        let thread_shared = shared.clone();
        let db_path = db_path.to_string();
        let spawned = thread::Builder::new()
            .name("script_data".into())
            .spawn(move || {
                crate::utils::lower_thread_priority();
                let _quest_scripts_mark = thread_shared.scripts.mark_quest_scripts_read_on_exit();
                thread_shared.scripts.read_reference_scripts_ahead();
                match DbClient::new(&db_path) {
                    Ok(db) => {
                        thread_shared.scripts.read_quest_scripts_ahead(&db);
                        thread_shared.scripts.load_enable_index(&db);
                        thread_shared.scripts.load_persistent(&db);
                    }
                    Err(e) => error!("script data: failed to open DB: {e}"),
                }
            });
        if let Err(e) = spawned {
            error!("script data: failed to spawn thread: {e}");
            shared.scripts.mark_quest_scripts_read();
        }
    }

    /// Take the collider commands accumulated so far this frame. The switch
    /// path uses this to apply its `RemoveCellColliders` to the sim *before*
    /// the player is teleported (see the caller); `update_gpu_driven` drains
    /// the same vec, so whatever is taken here must be applied by the caller.
    pub(crate) fn take_sim_commands(&mut self) -> Vec<SimCommand> {
        std::mem::take(&mut self.sim_commands)
    }

    pub(crate) fn loaded_cell_count(&self) -> usize {
        self.loaded.len()
    }

    pub(crate) fn pending_cell_count(&self) -> usize {
        self.pending_cells.len()
    }

    pub(crate) fn lod_loaded_cell_count(&self) -> usize {
        self.lod_loaded.len()
    }

    pub(crate) fn lod_pending_cell_count(&self) -> usize {
        self.lod_pending_cells.len()
    }

    /// The drawn cells, of either ring, that use a texture which is not loaded and bound.
    pub(crate) fn drawn_cells_with_unready_textures(
        &self,
        residency: &TextureResidency,
        array: &TextureArray,
        grass: &GrassStage,
    ) -> Vec<Draw> {
        let unready = |res: &CellResources| {
            Self::cell_textures(res, grass).any(|handle| {
                TextureReadiness::of_handle(residency, array, handle) != TextureReadiness::Ready
            })
        };
        let full = self
            .loaded
            .iter()
            .filter(|(_, res)| unready(res))
            .map(|(&grid, _)| Draw::FullCell(grid));
        let lod = self
            .lod_loaded
            .iter()
            .filter(|(_, res)| unready(res))
            .map(|(&grid, _)| Draw::LodCell(grid));
        full.chain(lod).collect()
    }

    /// Whether some cells are loaded and no cell of either ring is still loading or waiting to be
    /// integrated.
    pub(crate) fn fully_streamed(&self) -> bool {
        !self.loaded.is_empty()
            && self.pending_cells.is_empty()
            && self.lod_pending_cells.is_empty()
            && self.buffered_full.is_empty()
            && self.buffered_lod.is_empty()
    }

    /// (full, LOD) integration rates in cells/s, averaged over the last
    /// 0.5 s (see `SpawnRate`). `&mut` because reading prunes aged entries.
    pub(crate) fn spawn_rates(&mut self) -> (f32, f32) {
        (
            self.full_spawn_rate.cells_per_sec(),
            self.lod_spawn_rate.cells_per_sec(),
        )
    }

    pub(crate) fn marker_instance_count(&self) -> u32 {
        self.marker_instance_count
    }

    pub(crate) fn fx_instance_count(&self) -> u32 {
        self.fx_instance_count
    }

    /// Resident per-bucket potential — the hard upper bound used to size the
    /// object indirect-draw buffers (see [`potential_buckets`]).
    pub(crate) fn bucket_potential(&self) -> [u32; DRAW_BUCKET_COUNT] {
        self.bucket_potential_total
    }

    pub(crate) fn stream_radius_mut(&mut self) -> &mut i32 {
        &mut self.stream_radius
    }

    pub(crate) fn lod_radius_mut(&mut self) -> &mut i32 {
        &mut self.lod_radius
    }

    pub(crate) fn max_cells_per_frame_mut(&mut self) -> &mut usize {
        &mut self.max_cells_per_frame
    }

    pub(crate) fn physics_radius_mut(&mut self) -> &mut i32 {
        &mut self.physics_radius
    }

    pub(crate) fn mode(&self) -> LoadMode {
        self.mode
    }

    /// External (debug-menu) mode choice: pins the mode so `SPAWN_COMPLETE`
    /// won't auto-revert it.
    pub(crate) fn set_mode(&mut self, mode: LoadMode) {
        self.mode_pinned = true;
        if mode != self.mode {
            self.apply_mode(mode);
            info!("load mode -> {} (manual)", mode.label());
        }
    }

    /// Mode switches are safe mid-stream: workers check the gate between
    /// cells, and in-flight responses are gated/dropped by
    /// `stage_full/stage_lod` like any other stale result.
    fn apply_mode(&mut self, mode: LoadMode) {
        self.mode = mode;
        let active = match mode {
            LoadMode::Streaming => 1,
            LoadMode::Loading => self.pool_size,
        };
        self.active_workers.store(active, Ordering::Release);
    }

    pub(crate) fn pool_size(&self) -> usize {
        self.pool_size
    }

    pub(crate) fn active_worker_count(&self) -> usize {
        self.active_workers.load(Ordering::Relaxed)
    }

    fn effective_cells_per_frame(&self) -> usize {
        cells_per_frame(self.mode, self.max_cells_per_frame)
    }

    /// Per-frame integration upload cap for the current mode (see
    /// `UPLOAD_BUDGET_BYTES` / `LOADING_UPLOAD_BUDGET_BYTES`).
    pub(crate) fn upload_budget_limit(&self) -> u64 {
        match self.mode {
            LoadMode::Streaming => UPLOAD_BUDGET_BYTES,
            LoadMode::Loading => LOADING_UPLOAD_BUDGET_BYTES,
        }
    }
}

/// Engine-space rotation of a placed reference from its Bethesda Euler angles.
/// Shared by every placement (instances and lights) so they agree on the
/// convention.
pub(crate) fn placement_rotation(obj: &PlacedObject) -> Mat4 {
    Mat4::from_quat(bethesda_space::rotation_to_engine(
        obj.rotation_x as f32,
        obj.rotation_y as f32,
        obj.rotation_z as f32,
    ))
}

/// Rewrite `slab` as the tightly packed concatenation of every cell's
/// `contents` and point each cell's `range` at its part. Cells whose part did
/// not fit (device cap) lose their range so nothing points at unwritten slots.
/// Returns the uploaded element count.
fn repack_slab<T: SlabElement>(
    slab: &mut GpuSlab<T>,
    cells: &mut [&mut CellResources],
    total: usize,
    contents: impl Fn(&CellResources, &mut Vec<T>),
    range: fn(&mut CellResources) -> &mut Option<(u32, u32)>,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> u32 {
    let mut packed: Vec<T> = Vec::with_capacity(total);
    for cell in cells.iter_mut() {
        let start = packed.len() as u32;
        contents(cell, &mut packed);
        let count = packed.len() as u32 - start;
        *range(cell) = (count > 0).then_some((start, count));
    }
    let uploaded = slab.reset_packed(&packed, device, queue);
    if (uploaded as usize) < packed.len() {
        for cell in cells.iter_mut() {
            let cell_range = range(cell);
            if cell_range.is_some_and(|(start, count)| start + count > uploaded) {
                *cell_range = None;
            }
        }
    }
    uploaded
}

// Cache caps (all four caches are SharedCache instances, global across the
// worker pool — the same meshes appear in many cells, so per-worker copies
// would multiply both misses and memory).
//
// Mesh cap: sized for the unique-mesh working set of a full+LOD ring (~5k
// paths once SCOL combo meshes spawn). At 512 the cache thrashed: every ring
// shift re-parsed multi-MB SCOL GLBs (measured 25x per-cell parse cost in
// the 2026-06-11 fly soak).
const MESH_CACHE_CAP: u64 = 4096;

const COLLIDER_CACHE_CAP: u64 = 2048;

// Byte-bounded rather than entry-bounded because entries span ~100 KB to
// ~20 MB. Must hold the worker->integrate handoff window: when integration
// lags the workers, evicting a preloaded DDS before its cell integrates
// forces a synchronous main-thread re-read. 64 MB thrashed once SCOL
// textures joined the working set.
const DDS_CACHE_MAX_BYTES: u64 = 256 * 1024 * 1024;

/// Runs `f` with the grass stage and the GPU services its materials need, which
/// `StreamTargets` holds as separate fields.
fn with_grass_gpu<R>(
    targets: &mut StreamTargets,
    f: impl FnOnce(&mut GrassStage, &mut CharacterGpuContext) -> R,
) -> R {
    let mut gpu = CharacterGpuContext {
        device: targets.device,
        queue: targets.queue,
        texture_array: &mut *targets.texture_array,
        residency: &mut *targets.residency,
        material_registry: &mut *targets.material_registry,
        cube_array: &mut *targets.cube_array,
    };
    f(&mut *targets.grass, &mut gpu)
}

/// Everything the worker pool shares. Lookups are read-only after
/// construction; the caches are internally synchronized (`SharedCache`);
/// the small maps are Mutex'd one-shot/memoized lookups.
struct WorkerShared {
    base_object_lookup: HashMap<String, BaseObjectInfo>,
    /// The leveled lists linked references roll at full-detail cell loads, and the items they
    /// keep for the session.
    placeholders: Placeholders,
    /// The player level and load count those rolls draw from.
    rolls: RollState,
    /// Assembled weapons of the WEAP bases in `base_object_lookup`.
    weapons: WeaponAssemblies,
    /// LIGH `form_key` -> validated light parameters (lights whose row failed
    /// validation are absent and were logged at build time).
    light_lookup: HashMap<String, LightBase>,
    /// LIGH `form_key` -> light model path relative to the asset root.
    light_models: HashMap<String, Arc<str>>,
    /// ADDN rows by `BSValueNode` index.
    addon_nodes: AddonNodes,
    base_material_swaps: HashMap<String, String>,
    swap_entries: HashMap<String, Arc<Vec<SwapEntry>>>,
    ltex_to_diffuse: Arc<HashMap<String, String>>,
    grass: GrassWorkerData,
    grass_models: GrassModelCache,
    asset_root: String,
    /// Collision metadata for every mesh that has a `.col.json`, loaded once at
    /// startup (key = lowercased `meshes\<rel>.glb`). Cell assembly looks dynamic/
    /// mass up here in-RAM — no filesystem access — and absence means "no
    /// collision". The bulky shapes are read lazily from the loose sidecar only
    /// when a cold `.colbin` miss forces a bake.
    collision_manifest: HashMap<String, CollisionMeta>,
    /// Which models run a behavior graph; their placements are admitted as runtime objects.
    graph_models: GraphModels,
    /// Which collision layers never touch the player; static sidecar shapes on
    /// those layers are left out of the bake.
    player_layers: PlayerCollisionLayers,
    /// `TextureArray`'s path mirror (see `TextureArray::resident_paths`):
    /// workers skip pre-reading DDS files that are already GPU-resident.
    resident_textures: Arc<Mutex<HashSet<String>>>,
    texture_policy: ResidencyPolicy,
    /// Where texture demand is measured from; the main thread publishes it
    /// every frame. Without a camera (interior) every texture loads at full
    /// resolution.
    demand_view: Mutex<DemandView>,
    /// Path -> DDS header. Present entries weigh one (LRU-bounded by
    /// `LAYOUT_CACHE_CAP`); a failure weighs nothing, is pinned,
    /// and records missing or broken files so they are probed once.
    layout_cache: SharedCache<String, Result<Arc<texture::TextureLayout>, ReadFailure>>,
    /// Path -> parsed submeshes. Failed loads cache as empty vecs so broken
    /// meshes aren't re-parsed per cell.
    mesh_cache: SharedCache<String, Arc<PreparedModel>>,
    /// Mesh path -> parsed sidecar shapes; populated lazily, only when a cold
    /// `.colbin` miss forces a bake; `None` records missing/unreadable sidecars
    /// so absent files aren't re-probed.
    collider_cache: SharedCache<String, Option<SidecarData>>,
    /// Item base -> the box around the collision a drop of it gets.
    item_boxes: ItemBoxes,
    /// (Texture path, first mip) -> the mips from there down; a failure records
    /// a missing or broken file — it weighs zero bytes and never evicts.
    ///
    /// This complements (not replaces) the resident-set check: the resident
    /// set dedups against what's already on the GPU; this cache dedups
    /// across cells in flight together — a boundary crossing requests a
    /// whole row of cells sharing ground/rock textures, none resident yet.
    dds_cache: SharedCache<(String, u32), Result<Arc<TexturePayload>, ReadFailure>>,
    bake_cache: crate::sim::bake::ShapeBakeCache,
    /// Baked terrain-LOD tile lookups, memoized for the pool's lifetime: one
    /// DB round-trip per worldspace and one fs metadata call per tile.
    ws_editor_ids: Mutex<HashMap<String, Vec<String>>>,
    tile_exists: Mutex<HashMap<String, bool>>,
    /// Worldspace persistent REFRs (WRLD.TopCell) are unreachable through
    /// the grid query — loaded once per worldspace, bucketed by the grid
    /// cell their position falls in, so each streamed cell spawns its own
    /// share. The one-shot query runs INSIDE the lock on purpose: that IS
    /// the dedup (other workers genuinely need the data and wait for it).
    persistent_by_grid: Mutex<HashMap<String, Arc<PersistentBuckets>>>,
    /// Mode gate: worker `i` pulls requests only while `i < active_workers`.
    active_workers: Arc<AtomicUsize>,
    /// Current worldspace generation (see [`WorldStreamer::epoch`]). A worker
    /// discards a pulled request whose epoch no longer matches, draining the
    /// superseded backlog at pull cost instead of fully processing it.
    epoch: Arc<AtomicU64>,
    /// The script data full-detail cells read, and the enable state scripts set.
    scripts: ScriptData,
}

/// The parts of an install the cell workers could not read and replaced with a fallback, each
/// logged where it was replaced. The game plays on with the fallbacks; an offline bake must not.
#[derive(Debug, Default)]
pub(super) struct Fallbacks(Vec<String>);

impl Fallbacks {
    fn note(&mut self, part: &str, error: &dyn std::fmt::Display) {
        self.0.push(format!("{part} ({error:#})"));
    }

    fn extend(&mut self, other: Fallbacks) {
        self.0.extend(other.0);
    }

    /// An error naming every fallback, if there is any.
    pub(super) fn into_result(self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.0.is_empty(),
            "parts of the install could not be read: {}",
            self.0.join("; ")
        );
        Ok(())
    }
}

impl WorkerShared {
    /// The lookups and caches of the cell workers for the install at `asset_root`, read from `db`.
    fn load(
        db: &DbClient,
        asset_root: &str,
        resident_textures: Arc<Mutex<HashSet<String>>>,
        texture_policy: ResidencyPolicy,
        grass_settings: GrassSettings,
        active_workers: Arc<AtomicUsize>,
        epoch: Arc<AtomicU64>,
        graph_models: GraphModels,
    ) -> anyhow::Result<(Self, Fallbacks)> {
        let mut fallbacks = Fallbacks::default();
        let lights = load_lights(db, &mut fallbacks);
        let BaseLookup {
            bases: base_object_lookup,
            weapon_mods,
            marker_bases,
            fallbacks: base_fallbacks,
        } = build_base_object_lookup(db, &lights);
        fallbacks.extend(base_fallbacks);
        let placeholders = Placeholders::new(marker_bases, read_leveled_lists(db)?);
        let light_lookup = build_light_lookup(&lights, db.schema().light_columns_present);
        let light_models = build_light_models(&lights);
        let addon_nodes = db.get_addon_nodes()?;
        let player_layers = db.get_player_collision_layers().unwrap_or_else(|error| {
            error!("collision layers unreadable ({error:#}); every collision shape stays solid");
            fallbacks.note("the collision layers", &error);
            PlayerCollisionLayers::all_solid()
        });

        // Material swaps (FO4 MSWP): base-record swaps (MODS) + the
        // pre-resolved substitution entries. A ref-level swap (XMSP) comes per
        // row from placed_objects. Tolerate their absence so an engine built
        // after the swap work still runs against an older database.
        let base_material_swaps = db.get_base_material_swaps().unwrap_or_else(|e| {
            warn!("base material swaps unavailable (pre-swap DB?): {e}");
            fallbacks.note("the base material swaps", &e);
            HashMap::new()
        });
        let swap_entries = db.get_material_swap_entries().unwrap_or_else(|e| {
            warn!("material swap entries unavailable (pre-swap DB?): {e}");
            fallbacks.note("the material swap entries", &e);
            HashMap::new()
        });
        info!(
            "Material swaps: {} swap-bearing bases, {} swaps with {} entries",
            base_material_swaps.len(),
            swap_entries.len(),
            swap_entries.values().map(|v| v.len()).sum::<usize>()
        );

        let ltex_records = db.get_landscape_textures()?;
        let mut ltex_to_diffuse: HashMap<String, String> = HashMap::new();
        let mut ltex_missing = 0usize;
        for r in &ltex_records {
            if let Some(diffuse) = &r.texture_set_diffuse {
                ltex_to_diffuse.insert(r.form_key.clone(), diffuse.clone());
            } else {
                ltex_missing += 1;
                warn!(
                    "LTEX {} ({}) has no diffuse path; terrain layers using it render fallback",
                    r.form_key,
                    r.editor_id.as_deref().unwrap_or("?")
                );
            }
        }
        if ltex_missing > 0 {
            warn!(
                "{}/{} landscape textures missing a diffuse path",
                ltex_missing,
                ltex_records.len()
            );
        }
        if let Some(diffuse) = db.get_texture_set_diffuse(terrain::DEFAULT_LAND_TEXTURE_SET)? {
            ltex_to_diffuse.insert(terrain::DEFAULT_LAND_TEXTURE_SET.to_string(), diffuse);
        } else {
            warn!(
                "default land texture set {} has no diffuse path; quadrants without a base layer render fallback",
                terrain::DEFAULT_LAND_TEXTURE_SET
            );
        }
        let ltex_to_diffuse = Arc::new(ltex_to_diffuse);
        let grass = GrassWorkerData::load(db, asset_root, grass_settings);
        let collision_manifest = load_manifest(&collision_manifest_path(asset_root))
            .unwrap_or_else(|error| {
                error!("collision: {error:#}; ALL object collision disabled");
                fallbacks.note("the collision manifest", &error);
                HashMap::new()
            });
        let roll_seed = session_roll_seed(std::env::var(ROLL_SEED_VAR), seed_from_clock());
        info!(
            "leveled roll seed {roll_seed}; set {ROLL_SEED_VAR}={roll_seed} to roll the same items again"
        );
        let shared = Self {
            base_object_lookup,
            placeholders,
            rolls: RollState::new(roll_seed),
            weapons: WeaponAssemblies::new(asset_root, weapon_mods),
            light_lookup,
            light_models,
            addon_nodes,
            base_material_swaps,
            swap_entries,
            ltex_to_diffuse,
            grass,
            grass_models: GrassModelCache::new(asset_root),
            asset_root: asset_root.to_string(),
            collision_manifest,
            graph_models,
            player_layers: player_layers.clone(),
            resident_textures,
            texture_policy,
            demand_view: Mutex::new(DemandView::default()),
            mesh_cache: SharedCache::new(MESH_CACHE_CAP),
            collider_cache: SharedCache::new(COLLIDER_CACHE_CAP),
            item_boxes: ItemBoxes::default(),
            layout_cache: SharedCache::new(LAYOUT_CACHE_CAP),
            dds_cache: SharedCache::new(DDS_CACHE_MAX_BYTES),
            bake_cache: new_bake_cache(asset_root, &player_layers),
            ws_editor_ids: Mutex::new(HashMap::new()),
            tile_exists: Mutex::new(HashMap::new()),
            persistent_by_grid: Mutex::new(HashMap::new()),
            active_workers,
            epoch,
            scripts: ScriptData::new(db, Path::new(asset_root)),
        };
        Ok((shared, fallbacks))
    }
}

/// The full-detail square and the LOD square around it, as plain arithmetic.
#[derive(Clone, Copy)]
struct Rings {
    center: (i32, i32),
    full_radius: i32,
    outer_radius: i32,
}

impl Rings {
    fn chebyshev(&self, grid: (i32, i32)) -> i32 {
        (grid.0 - self.center.0)
            .abs()
            .max((grid.1 - self.center.1).abs())
    }

    fn in_full(&self, grid: (i32, i32)) -> bool {
        self.chebyshev(grid) <= self.full_radius
    }

    fn in_lod(&self, grid: (i32, i32)) -> bool {
        let distance = self.chebyshev(grid);
        distance <= self.outer_radius && distance > self.full_radius
    }

    fn in_any(&self, grid: (i32, i32)) -> bool {
        self.chebyshev(grid) <= self.outer_radius
    }

    /// Every cell of the full-detail square.
    fn full_cells(&self) -> Vec<(i32, i32)> {
        let (cx, cy) = self.center;
        let radius = self.full_radius;
        (-radius..=radius)
            .flat_map(|dx| (-radius..=radius).map(move |dy| (cx + dx, cy + dy)))
            .collect()
    }

    /// Every cell of the LOD annulus around the full-detail square.
    fn lod_cells(&self) -> Vec<(i32, i32)> {
        let (cx, cy) = self.center;
        let outer = self.outer_radius;
        (-outer..=outer)
            .flat_map(|dx| (-outer..=outer).map(move |dy| (cx + dx, cy + dy)))
            .filter(|cell| self.in_lod(*cell))
            .collect()
    }

    /// Full-ring cells that were outside the full ring of `previous`.
    fn full_cells_entering(&self, previous: &Rings) -> Vec<(i32, i32)> {
        self.full_cells()
            .into_iter()
            .filter(|cell| !previous.in_full(*cell))
            .collect()
    }

    /// LOD-ring cells that were not in the LOD ring of `previous`, including
    /// cells that were full-detail before.
    fn lod_cells_entering(&self, previous: &Rings) -> Vec<(i32, i32)> {
        self.lod_cells()
            .into_iter()
            .filter(|cell| !previous.in_lod(*cell))
            .collect()
    }

    /// `grids` ordered nearest-first (Chebyshev ring, then Euclidean) around the center.
    fn nearest_first(&self, grids: &[(i32, i32)]) -> Vec<(i32, i32)> {
        let mut sorted = grids.to_vec();
        sorted.sort_by_key(|&(gx, gy)| {
            let (dx, dy) = (gx - self.center.0, gy - self.center.1);
            (dx.abs().max(dy.abs()), dx * dx + dy * dy)
        });
        sorted
    }
}

/// Cells integrated per frame: the configured cap, never below one while
/// streaming and never below the loading-screen floor while loading.
fn cells_per_frame(mode: LoadMode, configured: usize) -> usize {
    match mode {
        LoadMode::Streaming => configured.max(1),
        LoadMode::Loading => configured.max(LOADING_CELLS_PER_FRAME),
    }
}

/// Cells around the player that register static colliders: the vanilla-like
/// minimum, widened to wherever dynamic bodies are kept awake.
fn collision_ring_radius(collision_radius: i32, physics_radius: i32) -> i32 {
    collision_radius.max(physics_radius)
}

/// `VecDeque::retain` that frees the discarded results on the drop thread.
fn retain_deferred_drop(
    queue: &mut VecDeque<CellLoadResult>,
    keep: impl Fn(&CellLoadResult) -> bool,
) {
    let (kept, stale): (VecDeque<_>, VecDeque<_>) =
        std::mem::take(queue).into_iter().partition(|r| keep(r));
    *queue = kept;
    if !stale.is_empty() {
        drop_off_thread(stale);
    }
}

/// Mesh-cache loader: GLB -> prepared submeshes (parse + AABB + material
/// decode, once per path — never per placed instance or per cell). An animated
/// model yields one part per mesh node, vertices kept in the node's space.
fn parse_glb_submeshes(shared: &WorkerShared, path: &str) -> Arc<PreparedModel> {
    let (file, reposes) = match parse_variant_path(path) {
        Ok(parsed) => parsed,
        Err(error) => {
            crate::utils::warn_once(&format!("model-path:{path}"), || {
                format!("model path {path:?} is unusable ({error}); refs using it render nothing")
            });
            return Arc::new(PreparedModel::of_submeshes(Vec::new()));
        }
    };
    let full_path = format!("{}/{}", shared.asset_root, file);
    let loaded = load_posed_model(
        &shared.asset_root,
        file,
        path,
        reposes,
        is_havok_dynamic(shared, path),
    );
    let model = match loaded {
        Ok(ModelAsset {
            model: LoadedModel::Static(meshes),
            extras,
        }) => PreparedModel {
            submeshes: meshes
                .into_iter()
                .enumerate()
                .map(|(index, mesh)| prepare_submesh(path, index, mesh, None))
                .collect(),
            extras,
        },
        Ok(ModelAsset {
            model: LoadedModel::Animated(model),
            extras,
        }) => PreparedModel {
            submeshes: prepare_animated_submeshes(path, model),
            extras,
        },
        Err(e) => {
            crate::utils::warn_once(path, || {
                format!(
                    "mesh '{full_path}' missing or failed to parse: {e}; refs using it render nothing"
                )
            });
            PreparedModel::of_submeshes(Vec::new())
        }
    };
    Arc::new(model)
}

fn is_havok_dynamic(shared: &WorkerShared, path: &str) -> bool {
    shared
        .collision_manifest
        .get(&manifest_key(path))
        .is_some_and(|meta| meta.dynamic)
}

/// An animated model whose animation data is unusable still renders, static.
/// A Havok-dynamic model is rigid-body driven, so it loads static as well: its
/// node transforms stay baked into the vertices.
fn load_model(
    full_path: &str,
    path: &str,
    havok_dynamic: bool,
) -> Result<ModelAsset, ModelLoadError> {
    if havok_dynamic {
        return load_static_model(full_path);
    }
    match LoadedModel::load(full_path) {
        Err(
            error @ (ModelLoadError::Import(_)
            | ModelLoadError::Rig(_)
            | ModelLoadError::PartWithoutJoint(_)),
        ) => {
            crate::utils::warn_once(path, || {
                format!("animated mesh '{full_path}' is unusable ({error}); rendering it static")
            });
            load_static_model(full_path)
        }
        other => other,
    }
}

fn load_static_model(full_path: &str) -> Result<ModelAsset, ModelLoadError> {
    let model = CpuMesh::load_model(full_path)?;
    Ok(ModelAsset {
        model: LoadedModel::Static(model.meshes),
        extras: model.extras,
    })
}

fn load_static_model_reposed(
    full_path: &str,
    reposes: &[NodeRepose],
) -> Result<ModelAsset, ModelLoadError> {
    let model = CpuMesh::load_model_reposed(full_path, reposes)?;
    Ok(ModelAsset {
        model: LoadedModel::Static(model.meshes),
        extras: model.extras,
    })
}

fn prepare_animated_submeshes(path: &str, model: AnimatedModel) -> Vec<PreparedSubMesh> {
    info!(
        "anim: model {path} clips={} parts={} roles={}",
        model.rig.asset.clips.len(),
        model.parts.len(),
        model.rig.roles().describe(&model.rig.asset.clips)
    );
    model
        .parts
        .into_iter()
        .enumerate()
        .map(|(index, part)| {
            let anim = PartAnim {
                rig: Arc::clone(&model.rig),
                joint: part.joint,
                rest_in_model: model.rig.rest_model()[part.joint as usize],
            };
            prepare_submesh(path, index, part.mesh, Some(anim))
        })
        .collect()
}

fn prepare_submesh(
    path: &str,
    index: usize,
    mesh: CpuMesh,
    anim: Option<PartAnim>,
) -> PreparedSubMesh {
    let local_aabb = Aabb::from_points(mesh.vertices.iter().map(|v| Vec3::from(v.position)));
    let mut material = SubMeshMaterial::parse(mesh.texture_path.as_deref());
    let ShapeClass { route, visibility } = classify(
        &ShapeFacts {
            is_refraction: material.is_refraction,
            is_effect: material.is_effect_shader,
            has_effect_key: material.has_effect_key,
            is_helper: material.is_helper_shape,
            is_water: material.water.is_some(),
            animated: anim.is_some(),
        },
        mesh.effect.clone(),
        mesh.refraction.clone(),
        || Arc::new(EffectMeshData::from_cpu_mesh(&mesh)),
    );
    material.object_visibility = visibility;
    material.gpu_key();
    // Without usable UVs the texture is assumed to span the mesh
    // once: detail follows the mesh's distance instead of an
    // infinite demand at any range.
    let world_per_uv = uv_density::world_per_uv(&mesh.vertices, &mesh.indices)
        .or_else(|| {
            local_aabb
                .as_ref()
                .map(|aabb| (aabb.max - aabb.min).max_element())
                .filter(|extent| extent.is_finite() && *extent > 0.0)
        })
        .unwrap_or(demand::NO_UV_DENSITY);
    PreparedSubMesh {
        mega_key: format!("{path}#{index}").into(),
        mesh,
        local_aabb,
        world_per_uv,
        material,
        anim,
        route,
    }
}

/// Loose-sidecar shape loader: `foo.glb` -> `{asset_root}/foo.col.json`. `None`
/// means no collider (missing or unparseable sidecar). Read only on a cold
/// `.colbin` miss.
fn load_collider_sidecar(
    asset_root: &str,
    path: &str,
    layers: &PlayerCollisionLayers,
) -> Option<SidecarData> {
    let (file, reposes) = match parse_variant_path(path) {
        Ok(parsed) => parsed,
        Err(error) => {
            crate::utils::warn_once(&format!("collision-model-path:{path}"), || {
                format!("collision: model path {path:?} is unusable ({error}); no collider")
            });
            return None;
        }
    };
    let stem = file.strip_suffix(".glb")?;
    let mut sidecar = load_sidecar_file(&format!("{asset_root}/{stem}.col.json"), layers)?;
    let applied = applied_reposes(asset_root, file, reposes);
    if !applied.reposes.is_empty() {
        sidecar.shapes = Arc::new(repose_shapes(&sidecar.shapes, &applied.shape_deltas));
    }
    Some(sidecar)
}

/// The reposes of a model path that its model can take.
struct AppliedReposes {
    reposes: Vec<NodeRepose>,
    /// The delta of each model node whose collision shapes follow a repose.
    shape_deltas: HashMap<String, Mat4>,
}

/// `reposes` when the model can take all of them, else none: the mesh and the colliders of a
/// model that cannot take them (a node it lacks, an unreadable file) both stay where the file
/// keeps them, and one warning per model says why.
fn applied_reposes(asset_root: &str, file: &str, reposes: Vec<NodeRepose>) -> AppliedReposes {
    let none = || AppliedReposes {
        reposes: Vec::new(),
        shape_deltas: HashMap::new(),
    };
    if reposes.is_empty() {
        return none();
    }
    let document = match gltf::Gltf::open(format!("{asset_root}/{file}")) {
        Ok(gltf) => gltf.document,
        Err(error) => {
            crate::utils::warn_once(&format!("repose-unreadable:{file}"), || {
                format!(
                    "model {file} is unreadable ({error}); its moved nodes stay where it keeps them"
                )
            });
            return none();
        }
    };
    match adjustments_by_name(&document, &reposes) {
        Ok(shape_deltas) => AppliedReposes {
            reposes,
            shape_deltas,
        },
        Err(error) => {
            crate::utils::warn_once(&format!("repose-node:{file}"), || {
                format!("model {file}: {error}; its moved nodes stay where it keeps them")
            });
            none()
        }
    }
}

/// The model of `file` with the reposes it can take; the plain model when it can take none.
fn load_posed_model(
    asset_root: &str,
    file: &str,
    path: &str,
    reposes: Vec<NodeRepose>,
    havok_dynamic: bool,
) -> Result<ModelAsset, ModelLoadError> {
    let full_path = format!("{asset_root}/{file}");
    let applied = applied_reposes(asset_root, file, reposes);
    if applied.reposes.is_empty() {
        load_model(&full_path, path, havok_dynamic)
    } else {
        load_static_model_reposed(&full_path, &applied.reposes)
    }
}

/// The box around the collision a dropped `form_key` gets, in its model space: the base model's,
/// or the parts of a weapon's default assembly posed as its body poses them.
fn item_collision_box(shared: &WorkerShared, form_key: &str) -> Result<CollisionBox, ItemBoxError> {
    shared.item_boxes.get_or_compute(form_key, || {
        let info = shared
            .base_object_lookup
            .get(form_key)
            .ok_or_else(|| ItemBoxError::UnknownBase(form_key.to_owned()))?;
        let parts: Vec<(String, Option<PartLocal>)> = if let Some(weapon) = &info.weapon {
            shared
                .weapons
                .placed(weapon, &info.model_path, &shared.collision_manifest)
                .parts
                .iter()
                .filter(|part| part.collision.is_some())
                .map(|part| (part.mesh_path.clone(), Some(part.collider_pose())))
                .collect()
        } else {
            let mesh_path = glb_key(&info.model_path);
            let has_collision = shared
                .collision_manifest
                .contains_key(&manifest_key(&mesh_path));
            has_collision
                .then_some((mesh_path, None))
                .into_iter()
                .collect()
        };
        parts
            .iter()
            .filter_map(|(path, pose)| {
                CollisionBox::of_shapes(&load_collision_shapes(shared, path), *pose, path)
            })
            .reduce(CollisionBox::union)
            .ok_or_else(|| ItemBoxError::NoCollision(form_key.to_owned()))
    })
}

/// `foo.glb` -> `{asset_root}/foo.col.json`, the sidecar carrying the ragdoll bodies.
fn ragdoll_sidecar_path(asset_root: &str, path: &str) -> Option<String> {
    let stem = file_of(path).strip_suffix(".glb")?;
    Some(format!("{asset_root}/{stem}.col.json"))
}

/// Lazy shape provider for `bake_cell`: resolves a mesh's shapes through the
/// per-process collider cache (so repeated scales of one mesh read the sidecar
/// once). Called only on a cold `.colbin` miss; a warm launch never reaches here.
/// It is only ever called for a `path` the manifest already said has collision,
/// so an empty result here means the sidecar is missing/unreadable/degenerate
/// (manifest⇄disk drift) — warned once rather than silently dropping the
/// collider, since the static collider path is otherwise silent.
///
/// Dynamic meshes keep every shape: their bodies also collide with the world
/// and each other, so only static geometry is thinned by player layers.
fn load_collision_shapes(shared: &WorkerShared, path: &str) -> Arc<Vec<PartShape>> {
    let key = [path.to_string()];
    let layers = if is_havok_dynamic(shared, path) {
        &PlayerCollisionLayers::all_solid()
    } else {
        &shared.player_layers
    };
    let sidecar = shared
        .collider_cache
        .resolve(
            &key,
            |p| load_collider_sidecar(&shared.asset_root, p, layers),
            |_| 1,
        )
        .get(path)
        .cloned()
        .flatten();
    let dropped_for_player = sidecar.as_ref().map_or(0, |sd| sd.dropped_for_player);
    let shapes = sidecar.map_or_default(|sd| sd.shapes);
    if shapes.is_empty() && dropped_for_player > 0 {
        tracing::debug!(
            "collision: every shape of {path} ({dropped_for_player}) sits on a layer that never touches the player; no collider"
        );
    } else if shapes.is_empty() {
        crate::utils::warn_once(path, || {
            format!(
                "collision: manifest lists collision for {path} but its sidecar loaded no \
                 usable shapes (missing, unreadable, or all-degenerate); no collider"
            )
        });
    }
    bind_shapes_to_joints(shared, path, shapes)
}

/// The shape bake cache of an install, keyed by the layer table its sidecars are filtered with.
fn new_bake_cache(
    asset_root: &str,
    layers: &PlayerCollisionLayers,
) -> crate::sim::bake::ShapeBakeCache {
    crate::sim::bake::ShapeBakeCache::new(crate::sim::bake::physics_cache_dir(asset_root))
        .with_player_layers(layers)
}

fn bake_cell_colliders(
    shared: &WorkerShared,
    batch: &CellColliderBatch,
) -> crate::sim::bake::BakedCellColliders {
    shared.bake_cache.bake_cell(
        &batch.objects,
        |path| load_collision_shapes(shared, path),
        |path| joint_fingerprint(shared, path),
        |path| ragdoll_sidecar_path(&shared.asset_root, path),
    )
}

/// The joints an animated mesh's collider blobs are keyed by; `None` for a mesh nothing moves.
fn joint_fingerprint(shared: &WorkerShared, path: &str) -> Option<u64> {
    animation_rig_for(shared, path).and_then(|rig| rig.moving_joint_fingerprint())
}

/// The volume a water mesh's water fills, from its collision sidecar. `None`
/// (logged once) when the mesh has no usable collision: its water is drawn
/// but covers no position for height queries.
fn load_water_volume(shared: &WorkerShared, path: &str) -> Option<Arc<VolumeShapes>> {
    let volume = load_collider_sidecar(
        &shared.asset_root,
        path,
        &PlayerCollisionLayers::all_solid(),
    )
    .and_then(|sidecar| VolumeShapes::from_sidecar(&sidecar.shapes, path))
    .map(Arc::new);
    if volume.is_none() {
        crate::utils::warn_once(&format!("water-volume:{path}"), || {
            format!(
                "water mesh {path} has no usable collision sidecar; its water covers no position"
            )
        });
    }
    volume
}

fn animation_rig_for(shared: &WorkerShared, path: &str) -> Option<Arc<AnimationRig>> {
    shared
        .mesh_cache
        .resolve(
            &[path.to_string()],
            |p| parse_glb_submeshes(shared, p),
            |_| 1,
        )
        .get(path)
        .and_then(|submeshes| animation_rig_of(submeshes))
        .cloned()
}

fn animation_rig_of(submeshes: &[PreparedSubMesh]) -> Option<&Arc<AnimationRig>> {
    submeshes
        .iter()
        .find_map(|submesh| submesh.anim.as_ref())
        .map(|anim| &anim.rig)
}

fn is_animated_model(submeshes: &[PreparedSubMesh]) -> bool {
    animation_rig_of(submeshes).is_some()
}

/// A door/container/activator/furniture placement awaiting the check that its
/// model animates.
struct InteractablePlacement<'a> {
    mesh_path: String,
    form_key: &'a str,
    transform: Mat4,
    activatable: bool,
    kind: ActivatorKind,
}

/// The placements whose model animates, as activatable objects. A Havok-dynamic
/// model loads static, so it never carries a rig and is not activatable.
fn animated_refs(
    interactables: Vec<InteractablePlacement<'_>>,
    resolved: &HashMap<String, Arc<PreparedModel>>,
    graph_models: &GraphModels,
) -> Vec<AnimatedRefr> {
    interactables
        .into_iter()
        .filter_map(|placement| {
            let rig = animation_rig_of(resolved.get(&placement.mesh_path)?)?;
            let graph_project = graph_models
                .engaged_project(&placement.mesh_path)
                .map(str::to_owned);
            Some(AnimatedRefr {
                entity: refr_entity_id(placement.form_key),
                model_path: placement.mesh_path,
                form_key: placement.form_key.to_owned(),
                world: placement.transform,
                rig: Arc::clone(rig),
                activatable: placement.activatable,
                kind: placement.kind,
                graph_project,
            })
        })
        .filter(AnimatedRefr::is_runtime_object)
        .collect()
}

/// Resolve each shape's owning node to the animated joint it follows. Shapes of
/// a static model, shapes without node data and shapes on nodes no clip moves
/// stay static (joint `None`).
fn bind_shapes_to_joints(
    shared: &WorkerShared,
    path: &str,
    shapes: Arc<Vec<PartShape>>,
) -> Arc<Vec<PartShape>> {
    let Some(rig) = animation_rig_for(shared, path) else {
        return shapes;
    };
    if shapes.iter().all(|part| part.node.is_none()) {
        crate::utils::warn_once(&format!("collision-nodes:{path}"), || {
            format!(
                "collision: {path} is animated but its sidecar has no node data (old converter output); colliders stay static"
            )
        });
        return shapes;
    }
    Arc::new(
        shapes
            .iter()
            .map(|part| {
                let joint = part.node.as_deref().and_then(|node| if let Some(joint) = rig.joint_by_name(node) { rig.is_moving(joint).then_some(joint) } else {
                    crate::utils::warn_once(&format!("collision-node:{path}:{node}"), || {
                        format!("collision: {path} shape names node {node:?}, which the model lacks; shape stays static")
                    });
                    None
                });
                PartShape { joint, ..part.clone() }
            })
            .collect(),
    )
}

/// Worldspace persistent REFRs (WRLD.TopCell), loaded once per worldspace
/// and bucketed by grid cell. The one-shot query runs INSIDE the map lock on
/// purpose — that IS the dedup: every cell of the worldspace needs the data,
/// so callers that lose the race wait for it. At boot a prefetch thread
/// (spawned in `WorldStreamer::new`) runs this before the workers reach their
/// first cell; previously all 31 workers stacked up behind whichever one ran
/// the ~33k-row query at t=0.
fn worldspace_persistents(
    db: &DbClient,
    shared: &WorkerShared,
    worldspace: &str,
) -> Arc<PersistentBuckets> {
    try_worldspace_persistents(db, shared, worldspace).unwrap_or_else(|e| {
        warn!("Failed to load worldspace persistent refs: {e:#}");
        // Kept, so the other cells of the worldspace do not query again.
        shared
            .persistent_by_grid
            .lock()
            .unwrap()
            .entry(worldspace.to_string())
            .or_default()
            .clone()
    })
}

/// `worldspace_persistents` that returns a failed load and keeps nothing of it.
fn try_worldspace_persistents(
    db: &DbClient,
    shared: &WorkerShared,
    worldspace: &str,
) -> anyhow::Result<Arc<PersistentBuckets>> {
    let mut by_worldspace = shared.persistent_by_grid.lock().unwrap();
    if let Some(buckets) = by_worldspace.get(worldspace) {
        return Ok(Arc::clone(buckets));
    }
    let objs = db.get_worldspace_persistent_objects(worldspace)?;
    let mut buckets = PersistentBuckets::new();
    let total = objs.len();
    for obj in objs {
        // Same frame as the grid coords: Bethesda cell = floor(pos / 4096).
        let pgx = (obj.position_x / f64::from(CELL_SIZE_BETH)).floor() as i32;
        let pgy = (obj.position_y / f64::from(CELL_SIZE_BETH)).floor() as i32;
        buckets.entry((pgx, pgy)).or_default().push(obj);
    }
    info!(
        "Loaded {} worldspace persistent refs across {} grid cells",
        total,
        buckets.len()
    );
    let buckets = Arc::new(buckets);
    by_worldspace.insert(worldspace.to_string(), Arc::clone(&buckets));
    Ok(buckets)
}

/// One worker-pool thread: pull cell requests while the mode gate admits
/// this worker's index, prepare each cell, ship the result. The whole pool
/// is spawned up front; Streaming mode parks all but worker 0. The gate
/// check sits between cells, so a mid-cell worker finishes (and sends)
/// before parking, and a parked worker costs a 25 ms poll, not a request.
#[allow(
    clippy::needless_pass_by_value,
    reason = "thread entry point: the worker owns its channel ends, DB connection and shared state for its lifetime"
)]
fn db_worker(
    index: usize,
    rx: crossbeam_channel::Receiver<CellRequest>,
    tx: mpsc::SyncSender<WorkerResponse>,
    db: DbClient,
    shared: Arc<WorkerShared>,
) {
    // Below-normal priority (like the cache loader pool): in loading mode
    // the pool may saturate every core, and the main thread must keep
    // winning the scheduler or integration throughput collapses.
    crate::utils::lower_thread_priority();
    loop {
        if index >= shared.active_workers.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(25));
            continue;
        }
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(request) => {
                // The worldspace switched after this request was queued:
                // drop it at pull cost instead of paying its full prepare,
                // so the new worldspace's requests aren't stuck behind a
                // backlog of superseded ones.
                if request.epoch() != shared.epoch.load(Ordering::Acquire) {
                    continue;
                }
                let response = process_request(&request, &db, &shared);
                // Bounded channel: blocking here until the main thread
                // drains is the backpressure that keeps payload memory flat.
                if tx.send(response).is_err() {
                    break;
                }
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
        }
    }
}

/// Prepare one cell: `SQLite` queries, terrain CPU build, transform
/// resolution, GLB parse / sidecar load / shape bake / DDS pre-read — all
/// cached and deduped across the pool via `WorkerShared`. A pure function of
/// the request (plus caches): any worker can prepare any cell, and the main
/// thread's pending-set gating already tolerates arbitrary response order.
fn process_request(request: &CellRequest, db: &DbClient, shared: &WorkerShared) -> WorkerResponse {
    let (grid, is_lod, epoch, source) = match request {
        CellRequest::Full {
            gx,
            gy,
            worldspace,
            epoch,
        } => (
            (*gx, *gy),
            false,
            *epoch,
            CellSource::Exterior { worldspace },
        ),
        CellRequest::Lod {
            gx,
            gy,
            worldspace,
            epoch,
        } => (
            (*gx, *gy),
            true,
            *epoch,
            CellSource::Exterior { worldspace },
        ),
        CellRequest::Interior {
            cell_form_key,
            grid,
            epoch,
        } => (*grid, false, *epoch, CellSource::Interior { cell_form_key }),
        CellRequest::RuntimeObject(request) => {
            return WorkerResponse::RuntimeObject(runtime_object_payload(request, shared));
        }
    };
    let wrap = |result: CellLoadResult| {
        if is_lod {
            WorkerResponse::Lod(result)
        } else {
            WorkerResponse::Full(result)
        }
    };

    let _span = info_span!("db_query_cell", gx = grid.0, gy = grid.1, is_lod).entered();

    let mut result = CellLoadResult::empty(grid, epoch);
    let fail_lod = |result: &mut CellLoadResult, reason: String| {
        if is_lod {
            result.load_failure = Some(reason);
        }
    };

    match source {
        // Exterior cell: resolved by grid + worldspace, with terrain and the
        // worldspace's persistent REFRs folded in.
        CellSource::Exterior { worldspace } => {
            let (gx, gy) = grid;
            // Built alongside the render data for full cells, packed into
            // result.colliders before every send.
            let mut terrain_collider;

            let cell = match db.get_cell(gx, gy, worldspace) {
                Ok(c) => c,
                Err(e) => {
                    warn!("Cell ({}, {}) not found: {}", gx, gy, e);
                    if !is_absent_row(&e) {
                        fail_lod(&mut result, format!("the cell query failed: {e:#}"));
                    }
                    return wrap(result);
                }
            };

            let cell_form_key = if let Some(fk) = &cell.form_key {
                fk.clone()
            } else {
                warn!("Cell ({}, {}) has no form_key", gx, gy);
                fail_lod(&mut result, "the cell row has no form_key".to_owned());
                return wrap(result);
            };

            if !is_lod {
                result.navmeshes = load_cell_navmeshes(db, &cell_form_key);
            }

            {
                let _span = info_span!("build_terrain").entered();
                let cell_terrain = resolve_cell_terrain(
                    db.get_landscape_at(worldspace, gx, gy),
                    gx,
                    gy,
                    |landscape| {
                        let cpu = if is_lod {
                            terrain::build_cell_cpu_lod(landscape, &shared.ltex_to_diffuse)?
                        } else {
                            terrain::build_cell_cpu(landscape, &shared.ltex_to_diffuse)?
                        };
                        // Copy positions before the cpu mesh moves on:
                        // the physics trimesh must match the render mesh
                        // exactly. (Baked-tile UV remaps don't touch
                        // positions, so copying here is safe.)
                        let collision = if is_lod {
                            TerrainCollision::Absent
                        } else {
                            TerrainCollision::Present(terrain_collider_spec(&cpu))
                        };
                        Ok((cpu, collision))
                    },
                );
                if let Some(reason) = cell_terrain.failure {
                    fail_lod(&mut result, format!("its terrain failed: {reason}"));
                }
                terrain_collider = cell_terrain.collision;
                result.terrain = cell_terrain.cpu;
                if let (false, Some(landscape)) = (is_lod, &cell_terrain.landscape) {
                    result.grass = shared
                        .grass
                        .place(db, worldspace, &cell_form_key, landscape);
                }
            }
            result.grass_models = shared.grass_models.prepare(&result.grass);

            // Baked level-4 LOD tiles texture every LOD cell (vanilla distant
            // terrain, and no splat-layer cost) and any full-detail cell whose
            // LAND has no splat layers (unpainted border cells — magenta
            // otherwise). Decided here, not on the main thread: the UV remap and
            // the mode must be set atomically.
            if let Some(cpu) = result.terrain.as_mut() {
                let unpainted = cpu.texture_paths.iter().all(std::option::Option::is_none);
                if is_lod || unpainted {
                    let editor_ids = shared
                        .ws_editor_ids
                        .lock()
                        .unwrap()
                        .entry(worldspace.to_string())
                        .or_insert_with(|| baked_tile_editor_ids(db, worldspace))
                        .clone();
                    let tx = terrain::baked_tile_coord(gx);
                    let ty = terrain::baked_tile_coord(gy);
                    // Single construction site: this string is also the
                    // texture cache/refcount key on the main thread.
                    let tile = first_existing_baked_tile(
                        &editor_ids,
                        |eid| format!("{TEXTURES_DIR}/Terrain/{eid}/{eid}.4.{tx}.{ty}.DDS"),
                        |rel| {
                            *shared
                                .tile_exists
                                .lock()
                                .unwrap()
                                .entry(rel.to_owned())
                                .or_insert_with(|| {
                                    std::path::Path::new(&format!("{}/{rel}", shared.asset_root))
                                        .is_file()
                                })
                        },
                    );
                    if let Some(rel) = tile {
                        terrain::apply_baked_tile_uvs(cpu, rel);
                    }
                }
            }

            let placed_objects = {
                let _span = info_span!("db_get_placed_objects").entered();
                match db.get_placed_objects(&cell_form_key) {
                    Ok(objs) => objs,
                    Err(e) => {
                        warn!("Failed to load placed objects for ({}, {}): {}", gx, gy, e);
                        fail_lod(
                            &mut result,
                            format!("its placed objects could not be loaded: {e:#}"),
                        );
                        if !is_lod {
                            // Ship the terrain collider anyway: a cell that lost
                            // its objects should still be walkable ground. Without
                            // terrain the objects were the ground, so it has none.
                            let batch = Arc::new(CellColliderBatch {
                                terrain: std::mem::take(&mut terrain_collider).without_objects(),
                                objects: Vec::new(),
                                primitives: Vec::new(),
                            });
                            result.baked_colliders = Some(bake_cell_colliders(shared, &batch));
                            result.colliders = Some(batch);
                        }
                        return wrap(result);
                    }
                }
            };

            let persistent_buckets = worldspace_persistents(db, shared, worldspace);
            let persistent_objs: &[PlacedObject] = persistent_buckets
                .get(&(gx, gy))
                .map_or(&[], std::vec::Vec::as_slice);

            if !is_lod {
                result.scripts = shared
                    .scripts
                    .cell(db, placed_objects.iter().chain(persistent_objs.iter()));
                result.marker_primitives =
                    read_marker_primitives(db, placed_objects.iter().chain(persistent_objs.iter()));
            }
            assemble_cell_payload(
                &mut result,
                placed_objects.iter().chain(persistent_objs.iter()),
                placed_objects.len() + persistent_objs.len(),
                terrain_collider,
                is_lod,
                false,
                shared,
            );
        }
        // Interior cell: resolved directly by form_key (no grid/worldspace).
        // No LAND terrain and no worldspace-persistent refs — the floor is the
        // placed object meshes themselves.
        CellSource::Interior { cell_form_key } => {
            let cell = match db.get_cell_by_form_key(cell_form_key) {
                Ok(c) => c,
                Err(e) => {
                    if is_absent_row(&e) {
                        info!("Interior cell {cell_form_key} not found");
                    } else {
                        warn!("Interior cell {cell_form_key} query failed: {e}");
                    }
                    return wrap(result);
                }
            };
            let cell_form_key = if let Some(fk) = &cell.form_key {
                fk.clone()
            } else {
                warn!("Interior cell row has no form_key");
                return wrap(result);
            };
            result.navmeshes = load_cell_navmeshes(db, &cell_form_key);
            let placed_objects = match db.get_placed_objects(&cell_form_key) {
                Ok(objs) => objs,
                Err(e) => {
                    warn!("Failed to load placed objects for interior {cell_form_key}: {e}");
                    return wrap(result);
                }
            };
            result.scripts = shared.scripts.cell(db, placed_objects.iter());
            result.marker_primitives = read_marker_primitives(db, placed_objects.iter());
            assemble_cell_payload(
                &mut result,
                placed_objects.iter(),
                placed_objects.len(),
                TerrainCollision::Absent,
                false,
                false,
                shared,
            );
        }
    }

    wrap(result)
}

/// What decides whether a placed reference registers as a container.
#[derive(Clone, Copy, Debug)]
struct ContainerRefKind {
    /// Its base is a container record.
    container_base: bool,
    /// It stands on an editor marker model.
    is_marker: bool,
    /// It is in a reduced-detail cell.
    is_lod: bool,
    /// It is a runtime object the player dropped.
    dropped: bool,
}

/// The container a placed reference registers as: one that spawns (not initially hidden), on a
/// container base, not a marker, in a full-detail cell and placed by the game data, with a form
/// key to keep its contents under. It carries the reference's lock data as stored.
fn placed_container_of(
    obj: &PlacedObject,
    base_key: &str,
    kind: ContainerRefKind,
    overlay: &HashMap<String, bool>,
) -> Option<PlacedContainer> {
    let registers = spawns(obj, overlay) && kind.container_base && !kind.is_marker && !kind.is_lod;
    let form_key = obj
        .form_key
        .as_deref()
        .filter(|_| registers && !kind.dropped)?;
    Some(PlacedContainer {
        entity: refr_entity_id(form_key),
        ref_key: form_key.to_owned(),
        base: base_key.to_owned(),
        lock: obj.lock_level.map(|level| LockData {
            level,
            key: obj.lock_key.clone(),
            flags: obj.lock_flags,
        }),
        owner: obj.owner.clone(),
    })
}

/// Builds the one-object payload of a dropped item: the reference `PlacedObject::runtime`
/// describes, assembled like a placed one but always as a moving body.
/// The reference a dropped stack is built as.
fn dropped_object(ref_key: &str, spec: &DroppedItemSpec) -> PlacedObject {
    let position = bethesda_space::position_from_engine(spec.position);
    PlacedObject::runtime(
        ref_key.to_owned(),
        spec.base.clone(),
        [position.x, position.y, position.z].map(f64::from),
        f64::from(rotation_z_from_yaw(spec.yaw)),
        i64::from(spec.count),
    )
}

fn runtime_object_payload(
    request: &RuntimeObjectRequest,
    shared: &WorkerShared,
) -> RuntimeObjectResult {
    let _span = info_span!("runtime_object", key = request.ref_key.as_str()).entered();
    let object = dropped_object(&request.ref_key, &request.spec);
    let mut payload = CellLoadResult::empty(request.grid, request.epoch);
    assemble_cell_payload(
        &mut payload,
        std::iter::once(&object),
        1,
        TerrainCollision::Absent,
        false,
        true,
        shared,
    );
    RuntimeObjectResult {
        entity: refr_entity_id(&request.ref_key),
        residency: request.residency,
        payload,
    }
}

/// Whether a query failed only because no row matched, as for a grid without a cell.
fn is_absent_row(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref::<rusqlite::Error>(),
        Some(rusqlite::Error::QueryReturnedNoRows)
    )
}

/// The LAND query for a cell failed with this error; the failure is already logged.
#[derive(Debug)]
struct LandscapeLookupFailed(String);

struct CellTerrain<C> {
    landscape: Option<Landscape>,
    cpu: Option<C>,
    collision: TerrainCollision,
    /// Why the lookup or the build failed, when `collision` is `Failed`.
    failure: Option<String>,
}

/// The collider of a cell's full-detail terrain: the exact heights of the vertices the renderer
/// uploads.
fn terrain_collider_spec(cpu: &terrain::TerrainCellCpu) -> TerrainColliderSpec {
    TerrainColliderSpec {
        heights: cpu.vertices.iter().map(|v| v.position[1]).collect(),
    }
}

/// Looks up and builds a cell's terrain. `Absent` means legitimately landless; a failed lookup or
/// build is `Failed`, so the cell never counts as ground-ready.
fn resolve_cell_terrain<C>(
    lookup: anyhow::Result<Option<Landscape>>,
    gx: i32,
    gy: i32,
    build: impl FnOnce(&Landscape) -> anyhow::Result<(C, TerrainCollision)>,
) -> CellTerrain<C> {
    let landscape = match terrain_landscape(lookup, gx, gy) {
        Ok(Some(landscape)) if landscape.vertex_height_map.is_some() => landscape,
        Ok(_) => {
            return CellTerrain {
                landscape: None,
                cpu: None,
                collision: TerrainCollision::Absent,
                failure: None,
            };
        }
        Err(LandscapeLookupFailed(reason)) => {
            return CellTerrain {
                landscape: None,
                cpu: None,
                collision: TerrainCollision::Failed,
                failure: Some(format!("the landscape lookup failed: {reason}")),
            };
        }
    };
    match build(&landscape) {
        Ok((cpu, collision)) => CellTerrain {
            landscape: Some(landscape),
            cpu: Some(cpu),
            collision,
            failure: None,
        },
        Err(e) => {
            warn!("Failed to build terrain for ({gx}, {gy}): {e}");
            CellTerrain {
                landscape: Some(landscape),
                cpu: None,
                collision: TerrainCollision::Failed,
                failure: Some(format!("the build failed: {e:#}")),
            }
        }
    }
}

/// The LAND a cell's terrain is built from: `None` for a cell without LAND anywhere in its
/// worldspace chain, which is legitimately landless, unlike a failed lookup.
fn terrain_landscape(
    lookup: anyhow::Result<Option<Landscape>>,
    gx: i32,
    gy: i32,
) -> Result<Option<Landscape>, LandscapeLookupFailed> {
    lookup.map_err(|error| {
        warn!("Failed to look up the landscape of ({gx}, {gy}): {error:#}");
        LandscapeLookupFailed(format!("{error:#}"))
    })
}

/// The editor ids whose baked terrain tile folders can texture a worldspace, preferred first: its
/// own, then that of the worldspace whose LOD data it uses (a child worldspace may ship no tiles).
fn baked_tile_editor_ids(db: &DbClient, worldspace: &str) -> Vec<String> {
    let lod_owner = db.lod_data_owner(worldspace).unwrap_or_else(|error| {
        warn!("No LOD data owner for worldspace {worldspace}: {error:#}");
        worldspace.to_owned()
    });
    let mut form_keys = vec![worldspace];
    if lod_owner != worldspace {
        form_keys.push(&lod_owner);
    }
    form_keys
        .into_iter()
        .filter_map(|form_key| match db.get_worldspace(form_key) {
            Ok(worldspace) => worldspace.editor_id,
            Err(error) => {
                warn!("No editor id for worldspace {form_key}: {error:#}");
                None
            }
        })
        .collect()
}

/// The first baked tile, in editor id preference order, that exists.
fn first_existing_baked_tile(
    editor_ids: &[String],
    tile_key: impl Fn(&str) -> String,
    mut exists: impl FnMut(&str) -> bool,
) -> Option<String> {
    editor_ids
        .iter()
        .map(|editor_id| tile_key(editor_id))
        .find(|key| exists(key))
}

/// Decodes and builds the navigation meshes of one cell on the worker. A cell whose query fails
/// or whose meshes are malformed loses those meshes only; each failure is logged with its form key.
fn load_cell_navmeshes(db: &DbClient, cell_form_key: &str) -> Vec<NavMesh> {
    let _span = info_span!("load_navmeshes").entered();
    let records = match db.get_navmeshes_for_cell(cell_form_key) {
        Ok(records) => records,
        Err(e) => {
            error!("Failed to load navmeshes for cell {cell_form_key}: {e}");
            return Vec::new();
        }
    };
    let outcome = build_meshes(&records);
    for failure in &outcome.failures {
        error!(
            "navmesh {} in cell {cell_form_key} skipped: {}",
            failure.form_key, failure.error
        );
    }
    outcome.meshes
}

/// The REFR origin in engine space.
fn refr_position(obj: &PlacedObject) -> Vec3 {
    bethesda_space::position_to_engine(
        obj.position_x as f32,
        obj.position_y as f32,
        obj.position_z as f32,
    )
}

/// The REFR's world matrix: position, rotation and uniform scale.
fn refr_world(obj: &PlacedObject) -> Mat4 {
    Mat4::from_translation(refr_position(obj))
        * placement_rotation(obj)
        * Mat4::from_scale(Vec3::splat(obj.scale as f32))
}

/// The item record of a placed reference of an item base; `count` is the reference's own or,
/// for a linked reference, its roll's.
fn placed_item_of(
    obj: &PlacedObject,
    form_key: &str,
    base: &str,
    count: Option<i64>,
) -> PlacedItem {
    placed_item(
        refr_entity_id(form_key),
        base,
        count,
        obj.owner.as_deref(),
        refr_position(obj),
    )
}

/// Expands a weapon REFR into one mesh group entry and one collision placement
/// per assembled part. All parts carry the REFR's pose, scale and entity id,
/// so they render and simulate as one object. Returns the kind of body the
/// REFR's collision makes (`None` when it was not expanded).
fn expand_weapon_refr(
    obj: &PlacedObject,
    weapon: &WeaponBase,
    info: &BaseObjectInfo,
    shared: &WorkerShared,
    sinks: &mut WeaponSinks,
) -> BodyKind {
    if !sinks.claim(obj.form_key.as_deref()) {
        return BodyKind::None;
    }
    let placed = shared
        .weapons
        .placed(weapon, &info.model_path, &shared.collision_manifest);
    if trace_enabled() {
        info!(
            "{}",
            placed.trace_line(obj.form_key.as_deref().unwrap_or("?"))
        );
    }
    if placed.skip.is_some() {
        return BodyKind::None;
    }
    add_weapon_parts(
        &placed,
        &WeaponRefr {
            world: refr_world(obj),
            scale: obj.scale as f32,
            ref_key: obj.form_key.as_deref(),
        },
        sinks,
    );
    placed.body_kind()
}

/// Resolve placements -> render mesh groups + collider batch + preloaded DDS,
/// the half of cell preparation shared by exterior (grid + worldspace) and
/// interior (single `form_key`) loads. Pure transform/parse/bake/preload work:
/// the caller has already set `result.grid` and `result.terrain`; this fills
/// `meshes`, `colliders`, `baked_colliders`, and `textures`. `is_lod` selects
/// LOD mesh variants and suppresses collision (distant shells never collide);
/// `terrain_collider` is the cell's terrain collision, packed into the collision batch
/// (always `Absent` for interiors and LOD).
fn assemble_cell_payload<'a>(
    result: &mut CellLoadResult,
    placements: impl Iterator<Item = &'a PlacedObject>,
    placement_count: usize,
    terrain_collider: TerrainCollision,
    is_lod: bool,
    dropped: bool,
    shared: &WorkerShared,
) {
    let (gx, gy) = result.grid;
    let placements: Vec<&PlacedObject> = placements.collect();
    let marker_primitives = std::mem::take(&mut result.marker_primitives);
    let mut marker_colliders = Vec::new();

    // Resolve placements to mesh paths, grouped so each path parses once.
    // Keyed by (path, is_marker, is_fx, swap): a mesh placed under more
    // than one classification must split into per-flag groups so only the
    // marker copies carry INSTANCE_FLAGS_MARKER (and only the FX copies
    // INSTANCE_FLAGS_HIDDEN_FX), and
    // material-swap variants split so each group binds its own textures
    // (geometry stays shared — mega-buffer slots are keyed by path).
    // Per key: the placement transforms plus the parallel per-transform entity
    // ids (used only if the mesh turns out Havok-dynamic; see the assembly
    // below). Combined into one map so the key string is hashed/owned once.
    let mut groups_by_key: HashMap<GroupKey, GroupInstances> = HashMap::new();
    // Collision placements per mesh path. Full cells only; marker REFRs
    // (and everything skipped before the transform is built) collide
    // exactly as much as they render: not at all.
    let mut collision = CollisionPlacements::default();
    // Item records of those references with their mesh path; kept once the path collides.
    let mut item_candidates: Vec<(String, PlacedItem)> = Vec::new();
    let mut expanded_weapon_refs: HashSet<String> = HashSet::new();
    // Full-detail placements of doors/containers/activators/furniture; the ones
    // whose model turns out animated become activatable objects.
    let mut interactables: Vec<InteractablePlacement<'a>> = Vec::new();
    let rolls = if is_lod || dropped {
        Rolls::Unrolled
    } else {
        Rolls::Load(shared.rolls.next_cell())
    };
    // Lights are never baked into precombined meshes, so they are
    // placed before the precombined skip, in full-detail cells only.
    let place_lights = |obj: &PlacedObject| {
        if let (false, Some(base_key)) = (is_lod, obj.base_object.as_deref())
            && let Some(light) = shared.light_lookup.get(base_key)
        {
            let light_index = result.lights.len() as u32;
            let placed = place_light(
                light.place(obj),
                base_key,
                &mut result.lights,
                &mut result.shadow_lamps,
            );
            if placed && let Some(key) = obj.form_key.as_deref() {
                result
                    .ref_lights
                    .by_ref
                    .entry(refr_entity_id(key))
                    .or_default()
                    .push(light_index);
            }
            if placed && let Some(model) = shared.light_models.get(base_key) {
                result.light_models.push(LightModelRef {
                    light_index,
                    model: Arc::clone(model),
                    frame: Mat3::from_mat4(placement_rotation(obj)) * obj.scale as f32,
                });
            }
        }
    };
    {
        let _span = info_span!("resolve_transforms", count = placement_count).entered();
        // The enable state the cell's script data was read with, so the scripts learn exactly
        // which references this load built.
        let overlay = result.scripts.as_ref().map_or_else(
            || shared.scripts.overlay.snapshot(),
            |scripts| Arc::clone(&scripts.enable_state),
        );
        if !is_lod {
            marker_colliders = MarkerColliders {
                primitives: &marker_primitives,
                layers: &shared.player_layers,
            }
            .colliders(placements.iter().copied(), &overlay);
        }
        for (obj, model) in walk_refs(
            placements.iter().copied(),
            is_lod,
            rolls,
            shared,
            Arc::clone(&overlay),
            place_lights,
        ) {
            let MeshRef {
                mesh_path,
                info,
                base_key,
                item_count,
                is_marker,
                is_fx,
            } = match model {
                RefModel::Weapon {
                    weapon,
                    info,
                    base_key,
                    item_count,
                } => {
                    if expand_weapon_refr(
                        obj,
                        weapon,
                        info,
                        shared,
                        &mut WeaponSinks {
                            placements_by_path: &mut collision.plain,
                            groups_by_key: &mut groups_by_key,
                            expanded_refs: &mut expanded_weapon_refs,
                        },
                    )
                    .holds_item_body(dropped)
                        && info.pickable
                        && let Some(form_key) = obj.form_key.as_deref()
                    {
                        result
                            .items
                            .push(placed_item_of(obj, form_key, base_key, item_count));
                    }
                    continue;
                }
                RefModel::Mesh(mesh) => mesh,
            };

            // Effective material swap: the ref's XMSP overrides the base
            // record's MODS. Applies to LOD passes too — vanilla authors
            // explicit substitutions for LOD materials (94 entries: machine
            // kit colors, DecoKit brick walls, wet coast cliffs, Glowing
            // Sea rocks); LOD models without authored LOD entries match
            // nothing and render default, exactly like vanilla (all
            // billboards share one generic LOD ad). Swaps without resolved
            // entries don't split the instancing group.
            let swap = obj
                .material_swap
                .clone()
                .or_else(|| shared.base_material_swaps.get(base_key).cloned())
                .filter(|s| shared.swap_entries.contains_key(s));

            let transform = refr_world(obj);

            if !is_lod && let Some(role) = mesh_ref_collision(obj, is_marker, info) {
                if let RefCollision::Item(form_key) = role {
                    item_candidates.push((
                        mesh_path.clone(),
                        placed_item_of(obj, form_key, base_key, item_count),
                    ));
                }
                collision.add_ref(obj, &mesh_path, transform, role);
            }

            result.containers.extend(placed_container_of(
                obj,
                base_key,
                ContainerRefKind {
                    container_base: info.container,
                    is_marker,
                    is_lod,
                    dropped,
                },
                &overlay,
            ));

            if let (false, Some(form_key)) = (is_lod, obj.form_key.as_deref()) {
                interactables.push(InteractablePlacement {
                    mesh_path: mesh_path.clone(),
                    form_key,
                    transform,
                    activatable: info.interactable,
                    kind: info.kind.clone(),
                });
            }

            let entity = obj.form_key.as_deref().map(refr_entity_id);
            groups_by_key
                .entry((
                    mesh_path,
                    is_marker,
                    is_fx,
                    swap,
                    info.water_type.clone(),
                    false,
                ))
                .or_default()
                .push(transform, entity, None);
        }
    }

    {
        let _span = info_span!("parse_meshes", paths = groups_by_key.len()).entered();
        // Dedupe: a path can appear under several flag/swap keys but
        // must resolve only once.
        let paths: Vec<String> = groups_by_key
            .keys()
            .map(|(path, ..)| path)
            .collect::<HashSet<_>>()
            .into_iter()
            .cloned()
            .collect();
        let resolved =
            shared
                .mesh_cache
                .resolve(&paths, |path| parse_glb_submeshes(shared, path), |_| 1);

        // The render half reads which paths collide as which body; LOD
        // cells have no collision and keep these empty.
        let mut groups = CollisionGroups::default();
        if !is_lod {
            groups = collision.into_groups(shared, dropped);
            result.items.extend(
                item_candidates
                    .drain(..)
                    .filter(|(path, _)| groups.item_paths.contains(path))
                    .map(|(_, item)| item),
            );
            let batch = Arc::new(CellColliderBatch {
                terrain: terrain_collider,
                objects: std::mem::take(&mut groups.objects),
                primitives: std::mem::take(&mut marker_colliders),
            });
            {
                // Trimesh BVH builds happen here, off the main thread — add_cell
                // only instantiates colliders from the result. Shapes are read from
                // the loose `.col.json` only for (path, scale) pairs not already
                // baked to `.colbin` (cold); a warm launch reads no shapes at all.
                let _span = info_span!("bake_colliders").entered();
                result.baked_colliders = Some(bake_cell_colliders(shared, &batch));
            }
            result.colliders = Some(batch);
        }

        let mut swapped_groups = 0usize;
        for (
            (path, is_marker, is_fx, swap, water_type, weapon_part),
            GroupInstances {
                transforms,
                entities,
                locals,
            },
        ) in groups_by_key
        {
            let dynamic = weapon_part
                || groups.dynamic_paths.contains(&path)
                || groups.pinned_paths.contains(&path);
            if let Some(submeshes) = resolved.get(&path) {
                if submeshes.has_content() {
                    let ragdoll = groups.ragdoll_paths.contains(&path);
                    let overrides = swap
                        .as_ref()
                        .and_then(|s| shared.swap_entries.get(s))
                        .map_or_default(|entries| compute_swap_overrides(submeshes, entries));
                    if overrides.iter().any(std::option::Option::is_some) {
                        swapped_groups += 1;
                    }
                    if ragdoll {
                        let skin = ragdoll_skin_plan(
                            is_marker || is_fx,
                            swap.as_deref(),
                            submeshes,
                            &shared.swap_entries,
                        );
                        result
                            .ragdoll_refs
                            .extend(entities.iter().zip(&transforms).filter_map(
                                |(entity, world)| {
                                    Some(RagdollRefr {
                                        entity: (*entity)?,
                                        model_path: path.clone(),
                                        world: *world,
                                        skin: skin.clone(),
                                    })
                                },
                            ));
                    }
                    let water_volume = water_type
                        .as_ref()
                        .and_then(|_| load_water_volume(shared, &path));
                    if !is_lod && !is_marker {
                        result.addon_lights += place_addon_lights(
                            &AddonLightSources {
                                addon_nodes: &shared.addon_nodes,
                                light_lookup: &shared.light_lookup,
                                light_models: &shared.light_models,
                            },
                            &submeshes.extras,
                            &transforms,
                            &mut LightSink {
                                lights: &mut result.lights,
                                shadow_lamps: &mut result.shadow_lamps,
                                light_models: &mut result.light_models,
                            },
                        );
                    }
                    result.meshes.push(PreparedMeshGroup {
                        model_path: Arc::from(path.as_str()),
                        submeshes: submeshes.clone(),
                        transforms,
                        locals,
                        is_marker,
                        is_fx,
                        water_type,
                        water_volume,
                        overrides,
                        dynamic,
                        ragdoll,
                        entities: if is_lod { Vec::new() } else { entities },
                    });
                } else if is_marker {
                    // Marker NIFs whose shapes were all stripped at
                    // conversion (EditorMarker geometry: XMarkers, flag
                    // and comment markers) parse to empty GLBs.
                    // Substitute a gizmo box so the "Show markers"
                    // toggle has something to reveal.
                    result.meshes.push(PreparedMeshGroup {
                        model_path: Arc::from(""),
                        submeshes: marker_gizmo(),
                        transforms,
                        locals: Vec::new(),
                        is_marker: true,
                        is_fx: false,
                        water_type: None,
                        water_volume: None,
                        overrides: Vec::new(),
                        dynamic: false,
                        ragdoll: false,
                        entities: Vec::new(),
                    });
                }
            }
        }
        if swapped_groups > 0 {
            debug!("cell ({gx},{gy}): {swapped_groups} mesh groups material-swapped");
        }
        result.animated_refs = animated_refs(interactables, &resolved, &shared.graph_models);
    }

    // Pre-read the mips of every texture the cell will acquire at
    // integration, so the main thread's acquire_texture is a pure GPU upload.
    // The keys built here must be byte-identical to the ones acquire_texture
    // is called with: submesh paths come from the same SubMeshMaterial::parse
    // output, the terrain layer key is pinned to its twin in
    // build_terrain_instance, and the baked tile string has a single
    // construction site above.
    preload_textures(result, shared);
}

/// Worker half of texture residency: read, for every texture the cell needs
/// and the GPU does not hold yet, exactly the mips its distance to the camera
/// calls for.
fn preload_textures(result: &mut CellLoadResult, shared: &WorkerShared) {
    let view = *shared.demand_view.lock().unwrap();

    let mut demands: HashMap<String, f32> = HashMap::new();
    let mut note = |path: &str, demand: f32| {
        demands
            .entry(path.to_string())
            .and_modify(|d| *d = d.max(demand))
            .or_insert(demand);
    };
    for group in &result.meshes {
        for (i, sub) in group.submeshes.iter().enumerate() {
            // Material-swap overrides replace texture paths; pre-read
            // exactly what build_mesh_group will acquire.
            let mat = group
                .overrides
                .get(i)
                .and_then(|o| o.as_ref())
                .unwrap_or(&sub.material);
            let demand = placements_demand(
                &view,
                sub.world_per_uv,
                group.transforms.iter().map(|placement| {
                    let transform = match &sub.anim {
                        Some(part) => *placement * part.rest_in_model,
                        None => *placement,
                    };
                    let (min, max) = world_aabb(sub.local_aabb.as_ref(), &transform);
                    (min, max, max_axis_scale(&transform.to_cols_array_2d()))
                }),
            );
            for (_, path) in mat.source().texture_paths() {
                if let Some(path) = path {
                    note(path, demand);
                }
            }
        }
    }
    if let Some(cpu) = &result.terrain {
        let (min, max) = cpu.world_bounds();
        let demand = view.pixels_per_uv(min, max, cpu.world_per_uv());
        if let Some(tile) = &cpu.baked_tile {
            note(tile, demand);
        } else {
            for path in cpu.texture_paths.iter().flatten() {
                note(&terrain_layer_texture_key(path), demand);
            }
        }
    }

    // One lock per cell: skip everything already GPU-resident (the main
    // thread will just bump its refcount; residency adjusts its resolution).
    let to_read: Vec<(String, f32)> = {
        let resident = shared.resident_textures.lock().unwrap();
        demands
            .into_iter()
            .filter(|(path, _)| !resident.contains(path))
            .collect()
    };
    let _span = info_span!("preload_textures", count = to_read.len()).entered();

    let paths: Vec<String> = to_read.iter().map(|(path, _)| path.clone()).collect();
    let layouts = shared.layout_cache.resolve_keeping(
        &paths,
        |path| {
            let full_path = format!("{}/{}", shared.asset_root, path);
            texture::read_layout(&full_path)
                .map(Arc::new)
                .map_err(|error| preread_failure(path, &error))
        },
        |layout| u64::from(layout.is_ok()),
        |layout| !is_transient(layout),
    );

    let mut wanted: Vec<(String, u32)> = Vec::with_capacity(to_read.len());
    for (path, demand) in to_read {
        match &layouts[&path] {
            Ok(layout) => {
                let first = residency::initial_first_mip(shared.texture_policy, layout, demand);
                wanted.push((path, first));
            }
            Err(failure) => {
                result.textures.insert(path, Err(failure.clone()));
            }
        }
    }

    let payloads = shared.dds_cache.resolve_keeping(
        &wanted,
        |(path, first)| {
            let Ok(layout) = &layouts[path] else {
                unreachable!("only textures with a layout are wanted");
            };
            let full_path = format!("{}/{}", shared.asset_root, path);
            texture::read_mips(&full_path, layout, *first..layout.mip_count)
                .map(Arc::new)
                .map_err(|error| preread_failure(path, &error))
        },
        |payload| payload.as_ref().map_or(0, |p| p.data.len() as u64),
        |payload| !is_transient(payload),
    );
    for key in wanted {
        let payload = payloads[&key].clone();
        result.textures.insert(key.0, payload);
    }
}

/// Whether a pre-read failed for a reason that may pass; such a failure is not cached.
fn is_transient<T>(read: &Result<T, ReadFailure>) -> bool {
    matches!(read, Err(ReadFailure::Transient(_)))
}

/// Classifies a failed pre-read and warns once about a missing file; a broken one is reported
/// by the main thread when the cell integrates, and a transient one is read again by the
/// texture residency.
fn preread_failure(path: &str, error: &texture::TextureError) -> ReadFailure {
    let failure = ReadFailure::from(error);
    if failure == ReadFailure::Missing {
        crate::utils::warn_once(&format!("texture-preload:{path}"), || {
            format!("texture '{path}' unreadable: {error}")
        });
    }
    failure
}

/// Shared stand-in for marker NIFs that convert to empty GLBs: a chest-high
/// box (3 world units; SCALE=0.1 ⇒ ~30 Bethesda units) that deliberately
/// renders with the magenta fallback material so spawned-but-invisible
/// markers are unmistakable when the "Show markers" toggle is on.
fn marker_gizmo() -> Arc<PreparedModel> {
    static GIZMO: std::sync::OnceLock<Arc<PreparedModel>> = std::sync::OnceLock::new();
    GIZMO
        .get_or_init(|| {
            const H: f32 = 1.5;
            let mut vertices = Vec::with_capacity(24);
            let mut indices = Vec::with_capacity(36);
            // Per face: normal plus two in-plane axes with u × v = n, so
            // every quad winds CCW seen from outside (front-face convention).
            let faces: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
                ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
                ([-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
                ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
                ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
                ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
                ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]),
            ];
            for (normal, u, v) in faces {
                let (n, u, v) = (Vec3::from(normal), Vec3::from(u), Vec3::from(v));
                let base = vertices.len() as u32;
                for (su, sv) in [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                    let p = (n + u * su + v * sv) * H;
                    vertices.push(Vertex {
                        position: p.to_array(),
                        tex_coords: [su * 0.5 + 0.5, sv * 0.5 + 0.5],
                        normal: n.to_array(),
                        tangent: [u.x, u.y, u.z, 1.0],
                    });
                }
                indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            }
            let mesh = CpuMesh {
                vertices,
                topology: crate::assets::types::mesh::Topology::Triangles,
                indices,
                texture_path: None,
                vertex_colors: None,
                effect: None,
                refraction: None,
            };
            let local_aabb =
                Aabb::from_points(mesh.vertices.iter().map(|v| Vec3::from(v.position)));
            let material = SubMeshMaterial::parse(None);
            material.gpu_key();
            let world_per_uv = uv_density::world_per_uv(&mesh.vertices, &mesh.indices)
                .unwrap_or(demand::NO_UV_DENSITY);
            Arc::new(PreparedModel::of_submeshes(vec![PreparedSubMesh {
                mega_key: "marker_gizmo#0".into(),
                mesh,
                local_aabb,
                world_per_uv,
                material,
                anim: None,
                route: ShapeRoute::Object,
            }]))
        })
        .clone()
}

/// Per-submesh swapped materials for one placement group: for each submesh
/// whose source BGSM (the GLB "src:" token) matches a substitution's
/// `original_material`, build a `SubMeshMaterial` with the installer-resolved
/// replacement textures and render flags. Both sides are normalized census
/// keys ("materials/.../foo.bgsm"), so matching is exact string equality.
/// Shader class doesn't change with a swap: helper/FX semantics stay with the
/// original shape.
fn compute_swap_overrides(
    submeshes: &[PreparedSubMesh],
    entries: &[SwapEntry],
) -> Vec<Option<SubMeshMaterial>> {
    submeshes
        .iter()
        .map(|sub| {
            let src = sub.material.source_material.as_deref()?;
            let entry = entries.iter().find(|e| e.original_material == src)?;
            let material = swapped_material(sub, entry);
            material.gpu_key();
            Some(material)
        })
        .collect()
}

/// How a ragdoll placement's skinned replacement is drawn. The static rows hide
/// marker geometry and apply the placement's material swap; a skinned
/// instance reproduces the swap by name (helper and water parts are handled
/// where the skinned mesh is uploaded) and cannot express an entry without one.
fn ragdoll_skin_plan(
    hidden_by_default: bool,
    swap: Option<&str>,
    submeshes: &[PreparedSubMesh],
    swap_entries: &HashMap<String, Arc<Vec<SwapEntry>>>,
) -> SkinPlan {
    if hidden_by_default {
        return SkinPlan::HiddenByDefault;
    }
    let mut overrides: Vec<MaterialOverride> = Vec::new();
    if let Some(entries) = swap.and_then(|swap| swap_entries.get(swap)) {
        for source in submeshes
            .iter()
            .filter_map(|sub| sub.material.source_material.as_deref())
        {
            let Some(entry) = entries
                .iter()
                .find(|entry| entry.original_material == source)
            else {
                continue;
            };
            let Some(replacement) = entry
                .material_name
                .as_deref()
                .filter(|name| MaterialName::parse(name).is_ok())
            else {
                return SkinPlan::Unsupported(format!(
                    "the material swap of {source} has no usable material name"
                ));
            };
            if overrides.iter().all(|existing| existing.original != source) {
                overrides.push(MaterialOverride {
                    original: source.to_owned(),
                    replacement: replacement.to_owned(),
                });
            }
        }
    }
    let swap = if overrides.is_empty() {
        None
    } else {
        swap.map(str::to_owned)
    };
    SkinPlan::Skin(PropLook {
        swap,
        overrides: overrides.into(),
    })
}

/// Replacement material of one swap entry. The entry's `material_name` (same
/// grammar as a GLB name) carries textures, alpha, lighting and effect/env
/// parameters; databases
/// converted before that column existed fall back to the entry's plain
/// texture and alpha fields with matte lighting. Shader class doesn't change
/// with a swap: decal/helper semantics and the source key stay with the
/// original shape.
fn swapped_material(original: &PreparedSubMesh, entry: &SwapEntry) -> SubMeshMaterial {
    let named = entry.material_name.as_deref().and_then(|name| match MaterialName::parse(name) {
        Ok(decoded) => Some(SubMeshMaterial::from_name(decoded)),
        Err(e) => {
            crate::utils::warn_once(name, || {
                format!("material swap name '{name}' is invalid: {e}; using the entry's plain fields")
            });
            None
        }
    });
    let replacement = named.unwrap_or_else(|| SubMeshMaterial {
        diffuse_path: entry.diffuse.as_deref().map(texture_key),
        normal_path: entry.normal.as_deref().map(texture_key),
        specular_path: None,
        glow_path: None,
        surface: LEGACY_SURFACE,
        alpha_cutoff: entry.alpha_test.map_or(0.0, |n| f32::from(n) / 255.0),
        alpha_mult: entry.alpha_mult,
        is_blend: entry.is_blend,
        two_sided: entry.two_sided,
        is_decal: false,
        is_helper_shape: false,
        effect: None,
        env: None,
        water: None,
        is_effect_shader: false,
        has_effect_key: false,
        is_refraction: false,
        object_visibility: ObjectVisibility::ByMaterialRule,
        source_material: None,
        gpu_key: std::sync::OnceLock::default(),
    });
    SubMeshMaterial {
        is_decal: original.material.is_decal,
        is_helper_shape: original.material.is_helper_shape,
        is_effect_shader: original.material.is_effect_shader,
        has_effect_key: original.material.has_effect_key,
        is_refraction: original.material.is_refraction,
        object_visibility: original.material.object_visibility,
        water: original.material.water,
        source_material: original.material.source_material.clone(),
        ..replacement
    }
}

/// Lights that fail to load leave placed lamps dark; like the material-swap
/// tables, that degrades the scene instead of blocking boot.
fn load_lights(db: &DbClient, fallbacks: &mut Fallbacks) -> Vec<Light> {
    db.get_lights().unwrap_or_else(|e| {
        warn!("light bases unavailable, placed lights will not render: {e}");
        fallbacks.note("the light bases", &e);
        Vec::new()
    })
}

fn build_light_models(lights: &[Light]) -> HashMap<String, Arc<str>> {
    lights
        .iter()
        .filter_map(|light| {
            let model = light
                .model_path
                .as_deref()
                .filter(|path| !path.is_empty())?;
            Some((light.form_key.clone()?, Arc::from(glb_key(model).as_str())))
        })
        .collect()
}

fn build_light_lookup(lights: &[Light], light_columns_present: bool) -> HashMap<String, LightBase> {
    let mut lookup = HashMap::new();
    let mut without_form_key = 0usize;
    let mut unusable = 0usize;
    for light in lights {
        let Some(form_key) = &light.form_key else {
            without_form_key += 1;
            continue;
        };
        match LightBase::from_row(light) {
            Ok(base) => {
                lookup.insert(form_key.clone(), base);
            }
            Err(
                e @ (LightBaseError::MissingRadius
                | LightBaseError::MissingColor
                | LightBaseError::MissingFlags),
            ) => {
                unusable += 1;
                warn!("light {form_key} has incomplete data and is dropped: {e}");
            }
            Err(
                e @ (LightBaseError::InvalidColor(_)
                | LightBaseError::FlagsOutOfRange(_)
                | LightBaseError::AmbiguousShadowType(_)),
            ) => {
                unusable += 1;
                warn!("light {form_key} has corrupt data and is dropped: {e}");
            }
        }
    }
    if without_form_key > 0 {
        warn!("{without_form_key} light rows have no form_key and are dropped");
    }
    info!(
        "Placed lights: {} light bases, {} usable, {} dropped; light-data columns {}",
        lights.len(),
        lookup.len(),
        unusable + without_form_key,
        if light_columns_present {
            "present"
        } else {
            "missing (attenuation, FOV and flicker use defaults)"
        },
    );
    lookup
}

fn instance_aabb(instance: &GpuInstance) -> Aabb {
    Aabb {
        min: Vec3::from(instance.aabb_min),
        max: Vec3::from(instance.aabb_max),
    }
}

fn caster_bounds(res: &CellResources) -> Option<Aabb> {
    let objects = res
        .object_groups
        .iter()
        .flat_map(|group| &group.instances)
        .map(instance_aabb);
    let terrain = res.terrain.iter().map(|terrain| Aabb {
        min: Vec3::from(terrain.aabb_min),
        max: Vec3::from(terrain.aabb_max),
    });
    Aabb::from_points(objects.chain(terrain).flat_map(|aabb| [aabb.min, aabb.max]))
}

/// Append a reference's light to the cell payload. Each failure kind is
/// reported once per light base, not once per reference.
fn place_light(
    placement: Result<LightPlacement, PlacedLightError>,
    base_key: &str,
    lights: &mut Vec<GpuPlacedLight>,
    shadow_lamps: &mut Vec<ShadowLampSource>,
) -> bool {
    match placement {
        Ok(LightPlacement::Lit(PlacedLight { gpu, shadow })) => {
            if let Some(spec) = shadow {
                shadow_lamps.push(ShadowLampSource {
                    light_index: lights.len() as u32,
                    spec,
                });
            }
            lights.push(gpu);
            return true;
        }
        Ok(LightPlacement::FadedOut) => {
            crate::utils::info_once(&format!("placed_light_faded_out:{base_key}"), || {
                format!("placed light of {base_key} skipped: combined fade 0 switches it off")
            });
        }
        Err(e @ PlacedLightError::NonPositiveRadius(_)) => {
            crate::utils::warn_once(&format!("placed_light_radius:{base_key}"), || {
                format!("placed light of {base_key} dropped: {e}")
            });
        }
        Err(e @ PlacedLightError::InvalidFov(_)) => {
            crate::utils::warn_once(&format!("placed_light_fov:{base_key}"), || {
                format!("placed light of {base_key} dropped: {e}")
            });
        }
        Err(e @ PlacedLightError::NonFiniteFade(_)) => {
            crate::utils::warn_once(&format!("placed_light_fade:{base_key}"), || {
                format!("placed light of {base_key} dropped: {e}")
            });
        }
        Err(e @ PlacedLightError::InvalidNearClip(_)) => {
            crate::utils::warn_once(&format!("placed_light_near_clip:{base_key}"), || {
                format!("placed light of {base_key} dropped: {e}")
            });
        }
        Err(e @ PlacedLightError::NearClipBeyondRadius { .. }) => {
            crate::utils::warn_once(&format!("placed_light_near_clip_radius:{base_key}"), || {
                format!("placed light of {base_key} dropped: {e}")
            });
        }
    }
    false
}

/// A failed table read leaves that category of base objects unplaceable; say so
/// instead of silently rendering a world without it.
fn rows_or_warn<T>(query: &str, rows: anyhow::Result<Vec<T>>, fallbacks: &mut Fallbacks) -> Vec<T> {
    rows.unwrap_or_else(|e| {
        warn!("{query} failed, its objects will not be placed: {e:#}");
        fallbacks.note(query, &e);
        Vec::new()
    })
}

/// What cell assembly knows about base objects.
struct BaseLookup {
    bases: HashMap<String, BaseObjectInfo>,
    /// The mod rows the weapon assemblies read.
    weapon_mods: HashMap<String, ModRow>,
    /// The marker item bases: without a leveled link their references spawn nothing.
    marker_bases: HashSet<String>,
    fallbacks: Fallbacks,
}

fn build_base_object_lookup(db: &DbClient, lights: &[Light]) -> BaseLookup {
    let mut fallbacks = Fallbacks::default();
    let mut map = HashMap::new();
    let mut water_activators: Vec<(String, Arc<str>)> = Vec::new();
    let mut door_names: Vec<(String, Option<Arc<str>>)> = Vec::new();
    let mut container_bases: Vec<String> = Vec::new();
    // `fx_filename`: whether the fx-filename half of `is_fx_model` applies
    // (movable statics only).
    let mut insert = |fk: &Option<String>,
                      mp: &Option<String>,
                      marker: bool,
                      lod: Option<String>,
                      distant: bool,
                      fx_filename: bool,
                      interactable: bool| {
        if let (Some(fk), Some(mp)) = (fk, mp) {
            map.insert(
                fk.clone(),
                BaseObjectInfo {
                    model_path: mp.clone(),
                    is_marker: marker,
                    is_fx: is_fx_model(mp, fx_filename),
                    lod_model_path: lod,
                    has_distant_lod: distant,
                    interactable,
                    kind: ActivatorKind::Other,
                    water_type: None,
                    weapon: None,
                    pickable: false,
                    container: false,
                },
            );
        }
    };
    for s in rows_or_warn("get_statics", db.get_statics(), &mut fallbacks) {
        insert(
            &s.form_key,
            &s.model_path,
            s.is_marker,
            s.lod_model_path.clone(),
            s.has_distant_lod,
            false,
            false,
        );
    }
    for s in rows_or_warn("get_furniture", db.get_furniture(), &mut fallbacks) {
        insert(
            &s.form_key,
            &s.model_path,
            s.is_marker,
            None,
            false,
            false,
            true,
        );
    }
    for s in rows_or_warn("get_doors", db.get_doors(), &mut fallbacks) {
        // Automatic doors are walk-in triggers (see `rendering::walk_in`), not geometry.
        let automatic = s.is_automatic().unwrap_or_else(|error| {
            tracing::warn!("{error}; the door is placed as an ordinary door");
            fallbacks.note("the door automatic flag", &error);
            false
        });
        insert(
            &s.form_key,
            &s.model_path,
            s.is_marker || automatic,
            None,
            false,
            false,
            true,
        );
        if let Some(form_key) = &s.form_key {
            door_names.push((
                form_key.clone(),
                non_blank(s.name.as_deref()).map(Arc::from),
            ));
        }
    }
    for s in rows_or_warn("get_containers", db.get_containers(), &mut fallbacks) {
        insert(
            &s.form_key,
            &s.model_path,
            s.is_marker,
            None,
            false,
            false,
            true,
        );
        container_bases.extend(s.form_key);
    }
    for s in rows_or_warn(
        "get_movable_statics",
        db.get_movable_statics(),
        &mut fallbacks,
    ) {
        insert(
            &s.form_key,
            &s.model_path,
            s.is_marker,
            None,
            false,
            true,
            false,
        );
    }
    for s in rows_or_warn("get_activators", db.get_activators(), &mut fallbacks) {
        insert(
            &s.form_key,
            &s.model_path,
            s.is_marker,
            None,
            false,
            false,
            true,
        );
        if let (Some(form_key), Some(water_type)) = (&s.form_key, &s.water_type) {
            water_activators.push((form_key.clone(), Arc::from(water_type.as_str())));
        }
    }
    for s in rows_or_warn("get_flora", db.get_flora(), &mut fallbacks) {
        insert(
            &s.form_key,
            &s.model_path,
            s.is_marker,
            None,
            false,
            false,
            false,
        );
    }
    for s in rows_or_warn("get_trees", db.get_trees(), &mut fallbacks) {
        insert(
            &s.form_key,
            &s.model_path,
            s.is_marker,
            None,
            false,
            false,
            false,
        );
    }
    // Light bases with a model (lamp fixtures, glow meshes, effect cards)
    // render it like any other object; their light comes from `light_lookup`.
    for l in lights {
        insert(
            &l.form_key,
            &l.model_path,
            l.is_marker,
            None,
            false,
            false,
            false,
        );
    }
    // SCOL merged combo meshes (building facades, street assemblies, tree
    // clusters). No per-SCOL LOD model exists, so they only render inside the
    // full-detail ring.
    for s in rows_or_warn(
        "get_static_collections",
        db.get_static_collections(),
        &mut fallbacks,
    ) {
        insert(
            &s.form_key,
            &s.model_path,
            s.is_marker,
            None,
            false,
            false,
            false,
        );
    }
    for (form_key, name) in door_names {
        if let Some(info) = map.get_mut(&form_key) {
            info.kind = ActivatorKind::Door { name };
        }
    }
    for form_key in container_bases {
        if let Some(info) = map.get_mut(&form_key) {
            info.container = true;
        }
    }
    for (form_key, water_type) in water_activators {
        if let Some(info) = map.get_mut(&form_key) {
            info.water_type = Some(water_type);
        }
    }
    let (weapon_mods, marker_bases) = add_item_bases(db, &mut map, &mut fallbacks);
    BaseLookup {
        bases: map,
        weapon_mods,
        marker_bases,
        fallbacks,
    }
}

/// Registers the weapon bases (`add_weapon_bases`) and, on a database that knows which items
/// are CK-only markers, every other item base with a model that is not one. Without that
/// knowledge no other item base is registered (a marker would draw and get a body) and no
/// weapon is pick-upable; weapons draw as before either way. Returns the weapon mod rows and
/// the marker item bases.
fn add_item_bases(
    db: &DbClient,
    map: &mut HashMap<String, BaseObjectInfo>,
    fallbacks: &mut Fallbacks,
) -> (HashMap<String, ModRow>, HashSet<String>) {
    let weapon_mods = add_weapon_bases(db, map, fallbacks);
    let mut markers = HashSet::new();
    if !db.schema().item_marker_column_present {
        warn!(
            "the database has no items.is_marker column: placed items other than weapons are \
             not drawn and nothing can be picked up; reconvert the database"
        );
        fallbacks.note("get_items", &"the items.is_marker column is missing");
        return (weapon_mods, markers);
    }
    let rows = match db.get_items() {
        Ok(rows) => rows,
        Err(e) => {
            warn!("get_items failed, placed items other than weapons will not be drawn: {e:#}");
            fallbacks.note("get_items", &e);
            return (weapon_mods, markers);
        }
    };
    for row in rows {
        if row.is_marker == Some(true) {
            markers.insert(row.form_key.clone());
        }
        let Some(kind) = item_kind_of(&row.item_type) else {
            continue;
        };
        let role = item_base_role(row.is_marker, row.name.as_deref());
        if kind == ItemKind::Weapon {
            register_weapon_role(map, &row.form_key, role);
        } else if let Some(model_path) = row.model_path.filter(|path| !path.trim().is_empty()) {
            register_item_base(map, row.form_key, model_path, role);
        }
    }
    (weapon_mods, markers)
}

fn register_weapon_role(
    map: &mut HashMap<String, BaseObjectInfo>,
    form_key: &str,
    role: ItemBaseRole,
) {
    match role {
        ItemBaseRole::Marker => {
            map.remove(form_key);
        }
        ItemBaseRole::Pickable => {
            if let Some(info) = map.get_mut(form_key) {
                info.pickable = true;
            }
        }
        ItemBaseRole::UnknownMarker | ItemBaseRole::Loose => {}
    }
}

fn register_item_base(
    map: &mut HashMap<String, BaseObjectInfo>,
    form_key: String,
    model_path: String,
    role: ItemBaseRole,
) {
    let pickable = match role {
        ItemBaseRole::Pickable => true,
        ItemBaseRole::Loose => false,
        ItemBaseRole::Marker | ItemBaseRole::UnknownMarker => return,
    };
    map.insert(
        form_key,
        BaseObjectInfo {
            is_fx: is_fx_model(&model_path, false),
            model_path,
            is_marker: false,
            lod_model_path: None,
            has_distant_lod: false,
            interactable: false,
            kind: ActivatorKind::Other,
            water_type: None,
            weapon: None,
            pickable,
            container: false,
        },
    );
}

/// Registers every weapon base that has a model. Returns the mod rows its
/// default combination needs; both stay empty for a database converted before
/// weapon assembly, whose placed weapons then stay undrawn (the schema logs it).
fn add_weapon_bases(
    db: &DbClient,
    map: &mut HashMap<String, BaseObjectInfo>,
    fallbacks: &mut Fallbacks,
) -> HashMap<String, ModRow> {
    let rows = match db.get_weapons() {
        Ok(Some(rows)) => rows,
        Ok(None) => {
            fallbacks.note(
                "get_weapons",
                &"the database was converted before weapon assembly",
            );
            return HashMap::new();
        }
        Err(e) => {
            warn!("get_weapons failed, placed weapons will not be drawn: {e:#}");
            fallbacks.note("get_weapons", &e);
            return HashMap::new();
        }
    };
    let records = WeaponRecords::load(rows, |keys| match db.get_mod_models(keys) {
        Ok(rows) => rows.unwrap_or_default(),
        Err(e) => {
            warn!("get_mod_models failed, weapon mods will not be drawn: {e:#}");
            fallbacks.note("get_mod_models", &e);
            Vec::new()
        }
    });
    for (base, model_path) in records.bases {
        map.insert(
            base.form_key.clone(),
            BaseObjectInfo {
                model_path,
                is_marker: false,
                is_fx: false,
                lod_model_path: None,
                has_distant_lod: false,
                interactable: false,
                kind: ActivatorKind::Other,
                water_type: None,
                weapon: Some(Arc::new(base)),
                pickable: false,
                container: false,
            },
        );
    }
    records.mods
}

/// A converted installation's cells, built by the streaming worker exactly as at runtime. For
/// ignored real-install tests elsewhere in the crate.
#[cfg(test)]
pub(crate) mod real_install {
    use std::collections::HashSet;
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use super::{
        AnimatedRefr, CellLoadResult, CellRequest, PlacedContainer, PlacedItem, WorkerResponse,
        WorldStreamer, process_request,
    };
    use crate::assets::db::DbClient;
    use crate::assets::db::test_support::installed_database_path;
    use crate::assets::ini::GameIni;
    use crate::assets::types::grass_placement::GrassSettings;
    use crate::assets::world_settings::test_support::grid_of_side;
    use crate::assets::{AssetRootEnv, resolve_asset_root};
    use crate::game_flow::spawn_locations::COMMONWEALTH;
    use crate::rendering::texture_streaming::policy::ResidencyPolicy;
    use crate::sim::bake::BakedCellColliders;
    use crate::sim::collision::CellColliderBatch;

    /// A cell's collision batch and its baked shapes.
    pub(crate) type CellCollision = (Arc<CellColliderBatch>, BakedCellColliders);

    /// The collision of the interior cell `cell_form_key`.
    pub(crate) fn interior_collision(cell_form_key: &str) -> CellCollision {
        let cell = interior_cell(cell_form_key);
        (cell.colliders, cell.baked_colliders)
    }

    /// A converted model whose sidecar holds nothing but plain hinges, and the base objects that
    /// place it.
    pub(crate) struct PlainHingeModel {
        pub(crate) path: String,
        pub(crate) bodies: usize,
        pub(crate) hinges: usize,
        base_objects: Vec<String>,
    }

    /// Every model of the installation whose `.col.json` has constraints, all of them plain hinges.
    pub(crate) fn plain_hinge_models() -> Vec<PlainHingeModel> {
        let streamer = installed_streamer();
        let shared = &streamer.worker_shared;
        let mut models: std::collections::BTreeMap<String, Option<PlainHingeModel>> =
            std::collections::BTreeMap::new();
        for (form_key, info) in &shared.base_object_lookup {
            let path = crate::assets::types::glb_key::glb_key(&info.model_path);
            let entry = models
                .entry(path.clone())
                .or_insert_with(|| plain_hinge_sidecar(&shared.asset_root, &path));
            if let Some(model) = entry {
                model.base_objects.push(form_key.clone());
            }
        }
        models.into_values().flatten().collect()
    }

    fn plain_hinge_sidecar(asset_root: &str, path: &str) -> Option<PlainHingeModel> {
        let sidecar = super::ragdoll_sidecar_path(asset_root, path)?;
        let text = match std::fs::read_to_string(&sidecar) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => panic!("{sidecar}: {error}"),
        };
        let document: serde_json::Value =
            serde_json::from_str(&text).unwrap_or_else(|error| panic!("{sidecar}: {error}"));
        let constraints = document["constraints"].as_array()?;
        let hinges = constraints
            .iter()
            .filter(|constraint| constraint["type"] == "hinge")
            .count();
        (hinges > 0 && hinges == constraints.len()).then(|| PlainHingeModel {
            path: path.to_owned(),
            bodies: document["bodies"].as_array().map_or(0, Vec::len),
            hinges,
            base_objects: Vec::new(),
        })
    }

    /// The interior cells that place any of `models`, in form key order.
    pub(crate) fn interior_cells_placing(models: &[PlainHingeModel]) -> Vec<String> {
        let base_objects: Vec<&str> = models
            .iter()
            .flat_map(|model| model.base_objects.iter().map(String::as_str))
            .collect();
        installed_db()
            .get_interior_cells_placing(&base_objects)
            .expect("the installed database lists the cells")
    }

    /// What the streaming worker hands the game for one interior cell.
    pub(crate) struct InstalledInterior {
        pub(crate) colliders: Arc<CellColliderBatch>,
        pub(crate) baked_colliders: BakedCellColliders,
        pub(crate) containers: Vec<PlacedContainer>,
        pub(crate) items: Vec<PlacedItem>,
        pub(crate) animated_refs: Vec<AnimatedRefr>,
    }

    /// The interior cell `cell_form_key` as the streaming worker builds it.
    pub(crate) fn interior_cell(cell_form_key: &str) -> InstalledInterior {
        let streamer = installed_streamer();
        let result = built_cell(
            &streamer,
            &installed_db(),
            &CellRequest::Interior {
                cell_form_key: cell_form_key.to_owned(),
                grid: (0, 0),
                epoch: 0,
            },
        );
        InstalledInterior {
            colliders: result
                .colliders
                .expect("the interior has a collision batch"),
            baked_colliders: result
                .baked_colliders
                .expect("the interior's collision is baked"),
            containers: result.containers,
            items: result.items,
            animated_refs: result.animated_refs,
        }
    }

    /// The collision of each Commonwealth cell of `grids`, in order; `None` for a cell without
    /// collision.
    pub(crate) fn commonwealth_collision(grids: &[(i32, i32)]) -> Vec<Option<CellCollision>> {
        let streamer = installed_streamer();
        let db = installed_db();
        grids
            .iter()
            .map(|&(gx, gy)| {
                cell_collision(
                    &streamer,
                    &db,
                    &CellRequest::Full {
                        gx,
                        gy,
                        worldspace: COMMONWEALTH.to_owned(),
                        epoch: 0,
                    },
                )
            })
            .collect()
    }

    /// The converted installation the real-install tests read, as the text the asset layer takes.
    pub(crate) fn installed_asset_root() -> String {
        resolve_asset_root(
            &AssetRootEnv::from_process(),
            Path::new(env!("CARGO_MANIFEST_DIR")),
        )
        .expect("set OPENFO4_INSTALL_DIR to a converted installation")
        .to_str()
        .expect("the asset root is UTF-8")
        .to_owned()
    }

    pub(super) fn installed_streamer() -> WorldStreamer {
        let db_path = installed_database_path();
        let asset_root = installed_asset_root();
        let grass = GrassSettings::from_ini(&GameIni::from_texts(["[Grass]\niMinGrassSize=20\n"]))
            .expect("the grass settings parse");
        WorldStreamer::new(
            &db_path,
            &asset_root,
            COMMONWEALTH,
            Arc::new(Mutex::new(HashSet::new())),
            ResidencyPolicy {
                global_skip: 0,
                max_anisotropy: 1,
            },
            grid_of_side(5),
            grass,
        )
        .expect("the streamer starts on the installed database")
    }

    pub(super) fn installed_db() -> DbClient {
        DbClient::new(&installed_database_path()).expect("the installed database opens")
    }

    fn built_cell(
        streamer: &WorldStreamer,
        db: &DbClient,
        request: &CellRequest,
    ) -> CellLoadResult {
        let WorkerResponse::Full(result) = process_request(request, db, &streamer.worker_shared)
        else {
            panic!("a full or interior request answers with a full cell");
        };
        result
    }

    fn cell_collision(
        streamer: &WorldStreamer,
        db: &DbClient,
        request: &CellRequest,
    ) -> Option<CellCollision> {
        let result = built_cell(streamer, db, request);
        let batch = result.colliders?;
        let baked = result
            .baked_colliders
            .expect("a cell's collision batch is baked");
        Some((batch, baked))
    }
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    reason = "tests compare exact sentinels and copied values"
)]
mod tests {
    use std::collections::{BTreeSet, HashSet};

    use bytemuck::Zeroable;

    use super::placeholders::Effective;
    use super::world_edits::AddedObject;
    use super::*;
    use crate::anim::object_graph::model_index::ModelGraphIndex;
    use crate::assets::types::model_repose::variant_path;
    use crate::leveled_items::{LeveledLists, resolve};
    use crate::random::SplitMix64;
    use crate::sim::pipboy::character::STARTING_LEVEL;

    const ROLLS_PER_LIST: u64 = 64;

    /// A model whose only part is animated by a rig with one clamped clip, so that placed
    /// objects of it neither loop nor (unless told) respond to activation.
    fn clamped_animated_model() -> Arc<PreparedModel> {
        use crate::anim::{AnimationAsset, Clip, Cycle, Interpolation, Keys, NodeTrack, Skeleton};
        let skeleton = Skeleton::new(
            vec!["node".to_owned()],
            vec![None],
            vec![crate::anim::Trs::IDENTITY],
        )
        .unwrap();
        let track = NodeTrack {
            node_name: "node".to_owned(),
            translation: Some(
                Keys::new(vec![0.0], vec![Vec3::ZERO], Interpolation::Linear).unwrap(),
            ),
            rotation: None,
            scale: None,
        };
        let clip = Clip::new("Swing".to_owned(), 1.0, Cycle::Clamp, vec![track], vec![]).unwrap();
        let rig = Arc::new(
            AnimationRig::new(AnimationAsset {
                skeleton,
                anim_joints: vec![],
                clips: vec![clip],
                skins: vec![],
                warnings: vec![],
            })
            .unwrap(),
        );
        let mesh = CpuMesh {
            vertices: Vec::new(),
            topology: crate::assets::types::mesh::Topology::Triangles,
            indices: Vec::new(),
            texture_path: None,
            vertex_colors: None,
            effect: None,
            refraction: None,
        };
        let material = SubMeshMaterial::parse(None);
        Arc::new(PreparedModel::of_submeshes(vec![PreparedSubMesh {
            mega_key: "pod#0".into(),
            mesh,
            local_aabb: None,
            world_per_uv: demand::NO_UV_DENSITY,
            material,
            anim: Some(PartAnim {
                rig,
                joint: 0,
                rest_in_model: Mat4::IDENTITY,
            }),
            route: ShapeRoute::Object,
        }]))
    }

    fn placement(mesh_path: &str) -> InteractablePlacement<'static> {
        InteractablePlacement {
            mesh_path: mesh_path.to_owned(),
            form_key: "000001:Test.esm",
            transform: Mat4::IDENTITY,
            activatable: false,
            kind: ActivatorKind::Other,
        }
    }

    #[test]
    fn the_workers_load_the_installs_graph_index_so_its_models_engage_a_graph() {
        let root = tempfile::tempdir().unwrap();
        let meshes = root.path().join("meshes");
        std::fs::create_dir_all(&meshes).unwrap();
        std::fs::write(
            meshes.join("behavior_graphs.json"),
            r#"{"version":1,"models":{"furniture/cryopod/cryopod02.nif":["genericbehaviors/stagescycle/stagescycle.hkx"]}}"#,
        )
        .unwrap();
        let db = crate::assets::db::test_support::database_with("");

        let (shared, _) = WorkerShared::load(
            &db,
            root.path().to_str().unwrap(),
            Arc::new(Mutex::new(HashSet::new())),
            ResidencyPolicy {
                global_skip: 0,
                max_anisotropy: 1,
            },
            GrassSettings::from_ini(&crate::assets::ini::GameIni::from_texts([
                "[Grass]\niMinGrassSize=20\n",
            ]))
            .unwrap(),
            Arc::new(AtomicUsize::new(1)),
            Arc::new(AtomicU64::new(0)),
            GraphModels::of_install(root.path().to_str().unwrap()),
        )
        .unwrap();

        assert_eq!(
            shared
                .graph_models
                .engaged_project(r"meshes\Furniture\CryoPod\CryoPod02.glb"),
            Some("genericbehaviors/stagescycle/stagescycle.hkx")
        );
    }

    #[test]
    fn a_placement_whose_model_engages_a_graph_is_admitted_without_activation_or_a_loop() {
        let pod = r"meshes\Furniture\CryoPod\CryoPod02.glb";
        let other = r"meshes\Props\Crate.glb";
        let resolved = HashMap::from([
            (pod.to_owned(), clamped_animated_model()),
            (other.to_owned(), clamped_animated_model()),
        ]);
        let index = GraphModels::Indexed(
            ModelGraphIndex::from_models([(
                "furniture/cryopod/cryopod02.nif".to_owned(),
                vec!["genericbehaviors/stagescycle/stagescycle.hkx".to_owned()],
            )])
            .unwrap(),
        );

        let refs = animated_refs(vec![placement(pod), placement(other)], &resolved, &index);

        assert_eq!(refs.len(), 1, "the crate neither loops nor activates");
        assert_eq!(
            refs[0].graph_project.as_deref(),
            Some("genericbehaviors/stagescycle/stagescycle.hkx")
        );
    }

    #[test]
    fn a_dropped_stack_is_built_with_the_rotation_its_placement_assumed() {
        for yaw in [-2.9_f32, -1.0, 0.0, 0.6, 2.2] {
            let spec = DroppedItemSpec {
                base: "0F3B01:Test.esm".to_owned(),
                count: 3,
                position: Vec3::new(1.0, 2.0, 3.0),
                yaw,
            };
            let built = placement_rotation(&dropped_object("000001:*dropped", &spec));
            let assumed = Mat4::from_quat(dropped_item_rotation(yaw));
            assert!(built.abs_diff_eq(assumed, 1e-5), "{yaw}");
        }
    }

    #[test]
    fn door_bases_are_doors_with_their_name_unless_it_is_blank_and_other_bases_are_not() {
        let db = crate::assets::db::test_support::database_with(
            "INSERT INTO doors (form_key, name, model_path, flags) VALUES
                 ('DOOR_NAMED', 'Door', 'door.nif', '0'),
                 ('DOOR_BLANK', '  ', 'door.nif', '0'),
                 ('DOOR_NULL', NULL, 'door.nif', '0');
             INSERT INTO containers (form_key, name, model_path) VALUES
                 ('CHEST', 'Chest', 'chest.nif');",
        );

        let lookup = build_base_object_lookup(&db, &[]).bases;

        let named = ActivatorKind::Door {
            name: Some(Arc::from("Door")),
        };
        let nameless = ActivatorKind::Door { name: None };
        assert_eq!(lookup["DOOR_NAMED"].kind, named);
        assert_eq!(lookup["DOOR_BLANK"].kind, nameless);
        assert_eq!(lookup["DOOR_NULL"].kind, nameless);
        assert_eq!(lookup["CHEST"].kind, ActivatorKind::Other);
    }

    const CHEST_REF: &str = "0C0F01:Test.esm";
    const CHEST_BASE: &str = "0C0001:Test.esm";
    const PLACED_CHEST: ContainerRefKind = ContainerRefKind {
        container_base: true,
        is_marker: false,
        is_lod: false,
        dropped: false,
    };

    fn chest_ref() -> PlacedObject {
        PlacedObject::runtime(
            CHEST_REF.to_owned(),
            CHEST_BASE.to_owned(),
            [0.0; 3],
            0.0,
            1,
        )
    }

    #[test]
    fn a_placed_container_registers_under_its_ref_key_with_its_base() {
        assert_eq!(
            placed_container_of(&chest_ref(), CHEST_BASE, PLACED_CHEST, &HashMap::new()),
            Some(PlacedContainer {
                entity: refr_entity_id(CHEST_REF),
                ref_key: CHEST_REF.to_owned(),
                base: CHEST_BASE.to_owned(),
                lock: None,
                owner: None,
            })
        );
    }

    #[test]
    fn a_placed_container_carries_its_effective_owner() {
        let owned = PlacedObject {
            owner: Some("0D0001:Test.esm".to_owned()),
            ..chest_ref()
        };

        let container =
            placed_container_of(&owned, CHEST_BASE, PLACED_CHEST, &HashMap::new()).unwrap();

        assert_eq!(container.owner.as_deref(), Some("0D0001:Test.esm"));
    }

    #[test]
    fn a_locked_container_carries_its_lock_level_key_and_flags() {
        let locked = PlacedObject {
            lock_level: Some(75),
            lock_key: Some("0C0FFF:Test.esm".to_owned()),
            lock_flags: Some(4),
            ..chest_ref()
        };

        let container =
            placed_container_of(&locked, CHEST_BASE, PLACED_CHEST, &HashMap::new()).unwrap();

        assert_eq!(
            container.lock,
            Some(LockData {
                level: 75,
                key: Some("0C0FFF:Test.esm".to_owned()),
                flags: Some(4),
            })
        );
    }

    #[test]
    fn markers_reduced_detail_dropped_and_non_container_refs_do_not_register() {
        let cases = [
            ContainerRefKind {
                container_base: false,
                ..PLACED_CHEST
            },
            ContainerRefKind {
                is_marker: true,
                ..PLACED_CHEST
            },
            ContainerRefKind {
                is_lod: true,
                ..PLACED_CHEST
            },
            ContainerRefKind {
                dropped: true,
                ..PLACED_CHEST
            },
        ];
        for kind in cases {
            assert_eq!(
                placed_container_of(&chest_ref(), CHEST_BASE, kind, &HashMap::new()),
                None,
                "{kind:?}"
            );
        }
    }

    #[test]
    fn a_hidden_container_or_one_without_a_form_key_does_not_register() {
        let hidden = PlacedObject {
            initially_hidden: true,
            ..chest_ref()
        };
        let unkeyed = PlacedObject {
            form_key: None,
            ..chest_ref()
        };
        assert_eq!(
            placed_container_of(&hidden, CHEST_BASE, PLACED_CHEST, &HashMap::new()),
            None
        );
        assert_eq!(
            placed_container_of(&unkeyed, CHEST_BASE, PLACED_CHEST, &HashMap::new()),
            None
        );
    }

    #[test]
    fn a_container_the_scripts_disabled_does_not_register_and_one_they_enabled_does() {
        let hidden = PlacedObject {
            initially_hidden: true,
            ..chest_ref()
        };
        let enabled = HashMap::from([(CHEST_REF.to_owned(), true)]);
        let disabled = HashMap::from([(CHEST_REF.to_owned(), false)]);

        assert!(placed_container_of(&hidden, CHEST_BASE, PLACED_CHEST, &enabled).is_some());
        assert_eq!(
            placed_container_of(&chest_ref(), CHEST_BASE, PLACED_CHEST, &disabled),
            None
        );
    }

    #[test]
    fn container_bases_and_only_they_place_containers() {
        let db = crate::assets::db::test_support::database_with(
            "INSERT INTO containers (form_key, name, model_path) VALUES
                 ('CHEST', 'Chest', 'chest.nif');
             INSERT INTO doors (form_key, name, model_path, flags) VALUES
                 ('DOOR', 'Door', 'door.nif', '0');
             INSERT INTO furniture (form_key, model_path) VALUES
                 ('BENCH', 'bench.nif');",
        );

        let lookup = build_base_object_lookup(&db, &[]).bases;

        assert!(lookup["CHEST"].container && lookup["CHEST"].interactable);
        assert!(!lookup["DOOR"].container);
        assert!(!lookup["BENCH"].container);
    }

    const ITEM_BASES: &str =
        "INSERT INTO items (form_key, item_type, name, model_path, is_marker) VALUES
             ('MUG', 'MISC', 'Mug', 'clutter\\mug.nif', 0),
             ('PROP', 'MISC', ' ', 'clutter\\prop.nif', 0),
             ('XMARK', 'MISC', 'Marker', 'markers\\dummy.nif', 1),
             ('NOMODEL', 'MISC', 'Ghost', NULL, 0),
             ('STIM', 'ALCH', 'Stim', 'aid\\stim.nif', 0),
             ('NOTE', 'BOOK', 'Note', 'paper\\note.nif', 0),
             ('TAPE', 'HOLT', 'Tape', 'tape.nif', 0),
             ('KEY', 'KEYM', 'Key', 'key.nif', 0),
             ('SHELL', 'AMMO', 'Shell', 'shell.nif', 0),
             ('HAT', 'ARMO', 'Hat', 'hat.nif', 0),
             ('RECIPE', 'COBJ', 'Recipe', 'recipe.nif', 0),
             ('GUN', 'WEAP', 'Gun', 'gun.nif', 0),
             ('NAMELESSGUN', 'WEAP', NULL, 'gun.nif', 0),
             ('MARKERGUN', 'WEAP', 'Dummy', 'markers\\gun.nif', 1);
         INSERT INTO weapons (form_key) VALUES ('GUN'), ('NAMELESSGUN'), ('MARKERGUN');";

    fn registered(lookup: &HashMap<String, BaseObjectInfo>) -> Vec<(&str, bool)> {
        let mut bases: Vec<(&str, bool)> = lookup
            .iter()
            .map(|(form_key, info)| (form_key.as_str(), info.pickable))
            .collect();
        bases.sort_unstable();
        bases
    }

    #[test]
    fn item_bases_known_not_to_be_markers_draw_and_only_named_ones_are_pickable() {
        let db = crate::assets::db::test_support::database_with(ITEM_BASES);

        let lookup = build_base_object_lookup(&db, &[]).bases;

        assert_eq!(
            registered(&lookup),
            vec![
                ("GUN", true),
                ("HAT", true),
                ("KEY", true),
                ("MUG", true),
                ("NAMELESSGUN", false),
                ("NOTE", true),
                ("PROP", false),
                ("SHELL", true),
                ("STIM", true),
                ("TAPE", true),
            ]
        );
        let mug = &lookup["MUG"];
        assert_eq!(mug.model_path, "clutter\\mug.nif");
        assert!(!mug.is_marker && mug.weapon.is_none() && !mug.interactable);
        assert!(lookup["GUN"].weapon.is_some());
    }

    #[test]
    fn without_the_marker_column_only_weapons_draw_and_nothing_is_pickable() {
        let db = crate::assets::db::test_support::database_with(&format!(
            "{ITEM_BASES} ALTER TABLE items DROP COLUMN is_marker;"
        ));

        let lookup = build_base_object_lookup(&db, &[]);

        assert_eq!(
            registered(&lookup.bases),
            vec![("GUN", false), ("MARKERGUN", false), ("NAMELESSGUN", false)]
        );
        let error = lookup.fallbacks.into_result().unwrap_err().to_string();
        assert!(
            error.contains("items.is_marker column is missing"),
            "{error}"
        );
    }

    #[test]
    #[ignore = "reads the converted installation's database (OPENFO4_INSTALL_DIR)"]
    fn the_installed_database_registers_3424_item_bases_3553_pickable_bases_and_no_marker() {
        let db = crate::assets::db::test_support::installed_database();
        let items = db.get_items().unwrap();

        let lookup = build_base_object_lookup(&db, &[]).bases;

        let markers: Vec<&str> = items
            .iter()
            .filter(|row| row.is_marker == Some(true))
            .map(|row| row.form_key.as_str())
            .collect();
        assert_eq!(markers.len(), 116);
        assert!(
            markers
                .iter()
                .all(|form_key| !lookup.contains_key(*form_key))
        );
        let non_weapon_item_bases = items
            .iter()
            .filter(|row| {
                item_kind_of(&row.item_type).is_some_and(|kind| kind != ItemKind::Weapon)
                    && lookup.contains_key(&row.form_key)
            })
            .count();
        assert_eq!(non_weapon_item_bases, 3424);
        assert_eq!(lookup.values().filter(|info| info.pickable).count(), 3553);
    }

    #[test]
    fn marker_item_bases_are_the_placeholder_bases() {
        let db = crate::assets::db::test_support::database_with(ITEM_BASES);

        let marker_bases = build_base_object_lookup(&db, &[]).marker_bases;

        assert_eq!(
            marker_bases,
            HashSet::from(["XMARK".to_owned(), "MARKERGUN".to_owned()])
        );
    }

    fn every_installed_reference(db: &DbClient) -> Vec<PlacedObject> {
        let mut cells = db.get_interior_cells().unwrap();
        let mut refs = Vec::new();
        for worldspace in db.get_worldspaces().unwrap() {
            let Some(form_key) = worldspace.form_key.as_deref() else {
                continue;
            };
            cells.extend(db.get_cells(form_key).unwrap());
            refs.extend(db.get_worldspace_persistent_objects(form_key).unwrap());
        }
        for chunk in cells.chunks(500) {
            refs.extend(db.get_placed_objects_batched(chunk).unwrap());
        }
        refs
    }

    #[test]
    #[ignore = "reads the converted installation's database (OPENFO4_INSTALL_DIR)"]
    fn every_linked_reference_rolls_a_registered_item_or_nothing_from_a_chance_none() {
        let db = crate::assets::db::test_support::installed_database();
        let lookup = build_base_object_lookup(&db, &[]);
        let rows = db.get_leveled_items().unwrap();
        let chance_none: HashMap<String, u8> = rows
            .iter()
            .map(|row| (row.form_key.clone(), row.chance_none))
            .collect();
        let lists = LeveledLists::from_rows(rows.clone());
        let placeholders = Placeholders::new(lookup.marker_bases.clone(), rows);
        let rolls = RollState::new(0x5EED);
        let is_item = |key: &str| lookup.bases.contains_key(key);
        let linked: Vec<PlacedObject> = every_installed_reference(&db)
            .into_iter()
            .filter(|obj| obj.leveled_item.is_some() && !obj.initially_hidden)
            .collect();

        let linked_lists: BTreeSet<&str> = linked
            .iter()
            .filter_map(|obj| obj.leveled_item.as_deref())
            .collect();
        for list in linked_lists {
            for seed in 0..ROLLS_PER_LIST {
                let mut rng = SplitMix64::new(seed);
                match resolve(&lists, &is_item, list, STARTING_LEVEL, &mut rng) {
                    Ok(Some(stack)) => assert!(
                        lookup.bases.contains_key(&stack.base),
                        "{list} rolled {}, which is not registered",
                        stack.base
                    ),
                    Ok(None) => assert!(
                        chance_none[list] > 0,
                        "{list} rolled nothing and has no chance none"
                    ),
                    Err(error) => panic!("{list} does not resolve: {error}"),
                }
            }
        }

        let mut resolved = 0;
        let mut linked_real_items = 0;
        for obj in &linked {
            let list = obj.leveled_item.as_deref().unwrap_or_default();
            if obj
                .base_object
                .as_ref()
                .is_some_and(|base| lookup.bases.contains_key(base))
            {
                linked_real_items += 1;
            }
            match placeholders.effective(obj, &rolls.next_cell(), &is_item) {
                Effective::Resolved(stack) => {
                    assert!(
                        lookup.bases.contains_key(&stack.base),
                        "{:?} rolled {} from {list}, which is not registered",
                        obj.form_key,
                        stack.base
                    );
                    resolved += 1;
                }
                Effective::Vacant => assert!(
                    chance_none[list] > 0,
                    "{:?} rolled nothing from {list}, which has no chance none",
                    obj.form_key
                ),
                Effective::Own => panic!("{:?} has a link and kept its own base", obj.form_key),
            }
        }
        assert_eq!(
            linked_real_items, 5,
            "linked references on a real item base"
        );
        assert!(resolved > 0, "no linked reference resolved");
    }

    fn cell_with_colliders() -> CellResources {
        CellResources {
            collider_payload: Some((Arc::new(CellColliderBatch::default()), None)),
            ..CellResources::default()
        }
    }

    #[test]
    fn a_cell_registers_with_the_items_taken_from_it() {
        let mut res = cell_with_colliders();
        Arc::make_mut(&mut res.edits.removed).insert(EntityId(31));

        let Some(SimCommand::AddCellCollidersSkipping { grid, skip, .. }) =
            cell_registration((4, -5), &mut res)
        else {
            panic!("an edited cell registers with its skip set");
        };

        assert_eq!(grid, (4, -5));
        assert_eq!(*skip, HashSet::from([EntityId(31)]));
    }

    #[test]
    fn a_cell_registers_the_items_dropped_into_it() {
        let mut res = cell_with_colliders();
        let dropped = Arc::new(CellColliderBatch::default());
        res.edits.added.push(AddedObject {
            entity: EntityId(32),
            batch: Arc::clone(&dropped),
            baked: None,
        });

        let Some(SimCommand::AddCellCollidersSkipping { added, .. }) =
            cell_registration((0, 0), &mut res)
        else {
            panic!("a cell with a dropped item registers it");
        };

        assert_eq!(added.len(), 1);
        assert!(Arc::ptr_eq(&added[0].batch, &dropped));
    }

    #[test]
    fn a_cell_without_colliders_registers_nothing() {
        let mut res = CellResources::default();
        Arc::make_mut(&mut res.edits.removed).insert(EntityId(31));

        assert!(cell_registration((0, 0), &mut res).is_none());
    }

    #[test]
    fn the_bake_cache_is_keyed_by_the_players_layer_table() {
        use crate::assets::db::collision_layers::fixtures::dropping_layer;
        let install = tempfile::tempdir().unwrap();
        let assets = install.path().join("assets");
        let assets = assets.to_str().unwrap();
        let unfiltered = new_bake_cache(assets, &PlayerCollisionLayers::all_solid());
        let filtered = new_bake_cache(assets, &dropping_layer(12));
        assert_ne!(unfiltered.layer_table(), filtered.layer_table());
        assert_eq!(
            filtered.layer_table(),
            new_bake_cache(assets, &dropping_layer(12)).layer_table()
        );
    }

    #[test]
    fn interior_request_is_pending_and_delivered_when_the_workers_listen() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut pending = HashSet::new();

        request_interior(&tx, &mut pending, "Cell:1", (3, 4), 7).unwrap();

        assert!(pending.contains(&(3, 4)));
        match rx.try_recv().unwrap() {
            CellRequest::Interior {
                cell_form_key,
                grid,
                epoch,
            } => {
                assert_eq!((cell_form_key.as_str(), grid, epoch), ("Cell:1", (3, 4), 7));
            }
            _ => panic!("expected an interior request"),
        }
    }

    #[test]
    fn failed_interior_request_reports_the_cell_and_leaves_nothing_pending() {
        let (tx, rx) = crossbeam_channel::unbounded();
        drop(rx);
        let mut pending = HashSet::from([(9, 9)]);

        let error = request_interior(&tx, &mut pending, "Cell:1", (3, 4), 7).unwrap_err();

        assert_eq!(error.cell_form_key, "Cell:1");
        assert_eq!(pending, HashSet::from([(9, 9)]));
    }

    #[test]
    fn every_texture_of_a_staged_cell_carries_the_demand_floor() {
        let mut residency = TextureResidency::new(
            ResidencyPolicy {
                global_skip: 0,
                max_anisotropy: 16,
            },
            "no-such-asset-root",
        );
        let res = CellResources {
            texture_refs: vec![TextureHandle {
                slot: 7,
                generation: 1,
            }],
            ..CellResources::default()
        };

        WorldStreamer::note_staged_cell_demand(&res, &DemandView::default(), &mut residency);

        assert_eq!(residency.sweep_demand(7), STAGED_DEMAND_FLOOR);
    }

    fn landscape() -> Landscape {
        Landscape {
            form_key: None,
            editor_id: None,
            cell: "cell".to_owned(),
            grid_x: 1,
            grid_y: 2,
            vertex_height_map: Some(Vec::new()),
            vertex_colors: None,
            layers: None,
            flags: None,
        }
    }

    #[test]
    fn a_worldspace_with_its_own_baked_tile_keeps_it_over_its_lod_owners() {
        let ids = ["Own".to_owned(), "Owner".to_owned()];
        let tile = first_existing_baked_tile(&ids, |id| format!("{id}.dds"), |_| true);
        assert_eq!(tile.as_deref(), Some("Own.dds"));
    }

    #[test]
    fn a_worldspace_without_its_own_baked_tile_falls_back_to_its_lod_owners() {
        let ids = ["Own".to_owned(), "Owner".to_owned()];
        let tile =
            first_existing_baked_tile(&ids, |id| format!("{id}.dds"), |key| key == "Owner.dds");
        assert_eq!(tile.as_deref(), Some("Owner.dds"));
    }

    #[test]
    fn a_worldspace_without_any_baked_tile_gets_none() {
        let ids = ["Own".to_owned(), "Owner".to_owned()];
        assert_eq!(
            first_existing_baked_tile(&ids, |id| format!("{id}.dds"), |_| false),
            None
        );
        assert_eq!(
            first_existing_baked_tile(&[], std::borrow::ToOwned::to_owned, |_| true),
            None
        );
    }

    #[test]
    fn terrain_is_built_only_from_a_landscape_that_was_found() {
        assert!(matches!(
            terrain_landscape(Ok(Some(landscape())), 1, 2),
            Ok(Some(_))
        ));
    }

    fn present() -> ((), TerrainCollision) {
        (
            (),
            TerrainCollision::Present(TerrainColliderSpec::flat(0.0)),
        )
    }

    #[test]
    fn the_terrain_collider_takes_the_heights_of_the_rendered_vertices() {
        let mut blob = 2.0f32.to_le_bytes().to_vec();
        blob.extend((0..terrain::TERRAIN_VERTS * terrain::TERRAIN_VERTS).map(|i| (i % 7) as u8));
        let record = Landscape {
            vertex_height_map: Some(blob),
            ..landscape()
        };
        let cpu = terrain::build_cell_cpu(&record, &HashMap::new()).unwrap();

        let spec = terrain_collider_spec(&cpu);

        assert!(spec.validate().is_ok());
        assert!(
            spec.heights
                .iter()
                .zip(&cpu.vertices)
                .all(|(height, vertex)| height.to_bits() == vertex.position[1].to_bits())
        );
    }

    #[test]
    fn a_built_terrain_keeps_its_landscape_and_collider() {
        let terrain = resolve_cell_terrain(Ok(Some(landscape())), 1, 2, |_| Ok(present()));
        assert!(terrain.landscape.is_some() && terrain.cpu.is_some());
        assert!(matches!(terrain.collision, TerrainCollision::Present(_)));
        assert_eq!(terrain.failure, None);
    }

    #[test]
    fn a_landless_cell_has_absent_terrain_and_never_builds() {
        let terrain = resolve_cell_terrain(Ok(None), 1, 2, |_| -> anyhow::Result<((), _)> {
            panic!("built without LAND")
        });
        assert!(terrain.landscape.is_none() && terrain.cpu.is_none());
        assert!(matches!(terrain.collision, TerrainCollision::Absent));
        assert_eq!(terrain.failure, None, "a landless cell is not broken");
    }

    #[test]
    fn a_land_without_heights_is_landless_and_never_builds() {
        let heightless = Landscape {
            vertex_height_map: None,
            ..landscape()
        };
        let terrain =
            resolve_cell_terrain(Ok(Some(heightless)), 1, 2, |_| -> anyhow::Result<((), _)> {
                panic!("built without heights")
            });
        assert!(terrain.landscape.is_none() && terrain.cpu.is_none());
        assert!(matches!(terrain.collision, TerrainCollision::Absent));
        assert_eq!(terrain.failure, None);
    }

    /// Diamond City ships LAND records for cells such as (9, 7) without any height data.
    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installed database"]
    fn the_heightless_diamond_city_land_of_the_installed_database_is_landless() {
        const DIAMOND_CITY: &str = "000F94:Fallout4.esm";
        let install = std::env::var(crate::assets::INSTALL_DIR_VAR).expect("OPENFO4_INSTALL_DIR");
        let root = format!("{install}/{}", crate::assets::layout::ASSETS_DIR);
        let db = DbClient::new(&format!(
            "{}/{}",
            crate::assets::layout::data_dir(&root),
            crate::assets::layout::DATABASE_FILE
        ))
        .expect("the installed database opens");

        let lookup = db.get_landscape_at(DIAMOND_CITY, 9, 7);

        let land = lookup.as_ref().expect("the lookup succeeds").as_ref();
        assert!(land.is_some_and(|land| land.vertex_height_map.is_none()));
        let terrain = resolve_cell_terrain(lookup, 9, 7, |_| -> anyhow::Result<((), _)> {
            panic!("built without heights")
        });
        assert!(matches!(terrain.collision, TerrainCollision::Absent));
        assert_eq!(terrain.failure, None);
    }

    #[test]
    fn a_failed_landscape_lookup_fails_the_terrain() {
        let terrain =
            resolve_cell_terrain(Err(anyhow::anyhow!("db down")), 1, 2, |_| Ok(present()));
        assert!(terrain.landscape.is_none() && terrain.cpu.is_none());
        assert!(matches!(terrain.collision, TerrainCollision::Failed));
        assert_eq!(
            terrain.failure.as_deref(),
            Some("the landscape lookup failed: db down")
        );
    }

    #[test]
    fn a_failed_terrain_build_fails_the_collision_but_keeps_the_landscape() {
        let terrain = resolve_cell_terrain(Ok(Some(landscape())), 1, 2, |_| {
            Err::<((), _), _>(anyhow::anyhow!("bad heightmap"))
        });
        assert!(terrain.landscape.is_some() && terrain.cpu.is_none());
        assert!(matches!(terrain.collision, TerrainCollision::Failed));
        assert_eq!(
            terrain.failure.as_deref(),
            Some("the build failed: bad heightmap")
        );
    }

    #[test]
    fn only_a_query_that_matched_no_row_counts_as_an_absent_cell() {
        assert!(is_absent_row(&anyhow::Error::from(
            rusqlite::Error::QueryReturnedNoRows
        )));
        assert!(!is_absent_row(&anyhow::Error::from(
            rusqlite::Error::InvalidQuery
        )));
        assert!(!is_absent_row(&anyhow::anyhow!("db down")));
    }

    #[test]
    fn a_missing_landscape_is_told_apart_from_a_failed_lookup() {
        assert!(matches!(terrain_landscape(Ok(None), 1, 2), Ok(None)));
        assert!(matches!(
            terrain_landscape(Err(anyhow::anyhow!("db down")), 1, 2),
            Err(LandscapeLookupFailed(reason)) if reason == "db down"
        ));
    }

    #[test]
    fn the_music_place_agrees_with_the_grid_cell_and_converts_the_point_to_bethesda_units() {
        let eye = Vec3::new(
            3.0 * CELL_SIZE_WORLD + 12.3,
            50.0,
            2.0 * CELL_SIZE_WORLD - 45.6,
        );

        let place = WorldStreamer::place_snapshot("00003C:Fallout4.esm", None, eye);

        assert_eq!(place.grid, (3, -2));
        assert!((place.point_beth.0 - (3.0 * CELL_SIZE_BETH + 123.0)).abs() < 0.01);
        assert!((place.point_beth.1 - (-2.0 * CELL_SIZE_BETH + 456.0)).abs() < 0.01);
        assert_eq!(
            (
                (place.point_beth.0 / CELL_SIZE_BETH).floor() as i32,
                (place.point_beth.1 / CELL_SIZE_BETH).floor() as i32
            ),
            place.grid
        );
        assert_eq!(place.interior_cell, None);
    }

    #[test]
    fn the_music_place_resolves_to_the_region_whose_polygon_holds_the_eye() {
        use crate::assets::db::music::{RegionArea, RegionMusic};
        use crate::audio::music_stack::PlaceSource;
        use crate::audio::place::PlaceIndex;
        use crate::audio::test_support::catalog::{music_type, world_catalog};

        const WORLDSPACE: &str = "00003C:Fallout4.esm";
        let eye = Vec3::new(
            3.0 * CELL_SIZE_WORLD + 12.3,
            50.0,
            2.0 * CELL_SIZE_WORLD - 45.6,
        );
        let (centre_x, centre_y) = (3.0 * CELL_SIZE_BETH + 123.0, -2.0 * CELL_SIZE_BETH + 456.0);
        let mut catalog = world_catalog(
            &[(WORLDSPACE, "MUSzExplore")],
            vec![
                music_type("MUSzExplore", 0, &[]),
                music_type("MUSzPublic", 0, &[]),
            ],
            vec![],
        );
        catalog.region_music.push(RegionMusic {
            region: "R1".into(),
            worldspace: Some(WORLDSPACE.into()),
            music_type: "MUSzPublic".into(),
            priority: 55,
            override_flag: false,
            record_order: 0,
        });
        catalog.region_areas.push(RegionArea {
            region: "R1".into(),
            area: 0,
            points: vec![
                (centre_x - 100.0, centre_y - 100.0),
                (centre_x + 100.0, centre_y - 100.0),
                (centre_x + 100.0, centre_y + 100.0),
                (centre_x - 100.0, centre_y + 100.0),
            ],
        });
        let index = PlaceIndex::from_catalog(&catalog).unwrap();

        let inside = index
            .resolve(&WorldStreamer::place_snapshot(WORLDSPACE, None, eye))
            .unwrap();
        let moved_eye = eye + Vec3::new(CELL_SIZE_WORLD, 0.0, 0.0);
        let outside = index
            .resolve(&WorldStreamer::place_snapshot(WORLDSPACE, None, moved_eye))
            .unwrap();

        assert_eq!(
            (inside[0].music_type.as_str(), inside[0].source),
            ("MUSzPublic", PlaceSource::Region)
        );
        assert_eq!(outside.len(), 1);
        assert_eq!(outside[0].source, PlaceSource::Worldspace);
    }

    #[test]
    fn the_music_place_of_an_interior_names_its_cell() {
        let place = WorldStreamer::place_snapshot("w", Some("0016D8:Fallout4.esm"), Vec3::ZERO);
        assert_eq!(place.interior_cell.as_deref(), Some("0016D8:Fallout4.esm"));
    }

    fn material_flags(name: &str) -> u32 {
        material_instance_flags(&SubMeshMaterial::parse(Some(name)))
    }

    #[test]
    fn plain_opaque_and_alpha_tested_materials_carry_no_blend_flags() {
        assert_eq!(
            blend_flags(&SubMeshMaterial::parse(Some("a_d.dds|a_n.dds"))),
            0
        );
        assert_eq!(
            blend_flags(&SubMeshMaterial::parse(Some("a_d.dds|a_n.dds|test:128"))),
            0
        );
    }

    #[test]
    fn alpha_and_additive_blends_route_as_plain_blend() {
        assert_eq!(
            blend_flags(&SubMeshMaterial::parse(Some("a_d.dds|a_n.dds|blend"))),
            INSTANCE_FLAGS_BLEND
        );
        assert_eq!(
            blend_flags(&SubMeshMaterial::parse(Some(
                "a_d.dds||blend|bm:add|bc:FFFFFF|bs:1"
            ))),
            INSTANCE_FLAGS_BLEND
        );
    }

    #[test]
    fn multiplicative_blend_sets_the_multiply_flag_with_blend() {
        assert_eq!(
            blend_flags(&SubMeshMaterial::parse(Some(
                "a_d.dds||blend|bm:mul|bc:FFFFFF|bs:1"
            ))),
            INSTANCE_FLAGS_BLEND | INSTANCE_FLAGS_MULTIPLY
        );
    }

    #[test]
    fn multiply_mode_without_blend_does_not_route_as_blend() {
        assert_eq!(
            blend_flags(&SubMeshMaterial::parse(Some(
                "a_d.dds||bm:mul|bc:FFFFFF|bs:1"
            ))),
            0
        );
    }

    #[test]
    fn every_effect_material_is_flagged_so_it_casts_no_shadow() {
        for name in [
            "a_d.dds||blend|fx|bc:FFFFFF|bs:1",
            "a_d.dds||blend|bm:add|bc:FFFFFF|bs:1",
            "a_d.dds||bc:FFFFFF|bs:1",
        ] {
            assert_ne!(material_flags(name) & INSTANCE_FLAGS_EFFECT, 0, "{name}");
        }
    }

    #[test]
    fn lit_materials_are_not_flagged_as_effects() {
        assert_eq!(
            material_flags("a_d.dds|a_n.dds|blend|ts") & INSTANCE_FLAGS_EFFECT,
            0
        );
        assert_eq!(material_flags("a_d.dds|a_n.dds") & INSTANCE_FLAGS_EFFECT, 0);
    }

    fn visibility_of(name: &str, placement_is_marker: bool, placement_is_fx: bool) -> u32 {
        visibility_flag(
            placement_is_marker,
            placement_is_fx,
            &SubMeshMaterial::parse(Some(name)),
        )
    }

    #[test]
    fn visibility_class_truth_table() {
        const BGEM_GLASS: &str = "||blend|0.68|fx|bc:000000|bs:1|src:materials\\g.bgem";
        const INLINE_EFFECT: &str = "a_d.dds||blend|fx|bc:FFFFFF|bs:1";
        const TEXTURELESS_INLINE_EFFECT: &str = "||blend|fx|bc:FFFFFF|bs:1";
        const LEGACY_FX: &str = "a_d.dds|a_n.dds|blend|fx";
        const WATER: &str = "w_d.dds|w_n.dds|fx|water:196:80000008:00000001:0,0:1,1";
        const LIT: &str = "a_d.dds|a_n.dds";
        const HELPER: &str = "||blend";
        let cases = [
            ("bgem effect", BGEM_GLASS, false, false, 0),
            (
                "inline effect",
                INLINE_EFFECT,
                false,
                false,
                INSTANCE_FLAGS_HIDDEN_FX,
            ),
            (
                "textureless inline effect",
                TEXTURELESS_INLINE_EFFECT,
                false,
                false,
                INSTANCE_FLAGS_HIDDEN_FX,
            ),
            (
                "legacy textured fx",
                LEGACY_FX,
                false,
                false,
                INSTANCE_FLAGS_HIDDEN_FX,
            ),
            ("water", WATER, false, false, 0),
            ("lit geometry", LIT, false, false, 0),
            (
                "fx model hides lit geometry",
                LIT,
                false,
                true,
                INSTANCE_FLAGS_HIDDEN_FX,
            ),
            (
                "fx model hides bgem effect",
                BGEM_GLASS,
                false,
                true,
                INSTANCE_FLAGS_HIDDEN_FX,
            ),
            ("helper volume", HELPER, false, false, INSTANCE_FLAGS_MARKER),
            ("marker placement", LIT, true, false, INSTANCE_FLAGS_MARKER),
            (
                "marker wins over fx",
                INLINE_EFFECT,
                true,
                true,
                INSTANCE_FLAGS_MARKER,
            ),
        ];
        for (label, name, is_marker, is_fx, expected) in cases {
            assert_eq!(visibility_of(name, is_marker, is_fx), expected, "{label}");
        }
    }

    fn cpu_mesh(material_name: &str) -> CpuMesh {
        CpuMesh {
            vertices: Vec::new(),
            topology: crate::mesh::Topology::default(),
            indices: Vec::new(),
            texture_path: Some(material_name.to_string()),
            vertex_colors: None,
            effect: None,
            refraction: None,
        }
    }

    fn refraction_extras() -> Arc<crate::assets::types::effect_material::RefractionMaterial> {
        Arc::new(
            serde_json::from_value(serde_json::json!({
                "v": 1, "strength": 1.0, "normal_a": "a.dds", "normal_b": "b.dds",
                "uv_offset": [0.0, 0.0], "uv_scale": [1.0, 1.0],
                "vertex_colors": true, "double_sided": true
            }))
            .unwrap(),
        )
    }

    const FIRE_EFFECT_NAME: &str = "a_d.dds||blend|fx|eff:0000000a";
    const LEFTOVER_INLINE_EFFECT_NAME: &str = "a_d.dds||blend|fx|bc:FFFFFF|bs:1";
    const REFRACTION_NAME: &str = "a_n.dds|a_n.dds|refr|eff:0000000b";

    #[test]
    fn a_shape_with_effect_extras_belongs_to_the_effect_stage_only() {
        let mut mesh = cpu_mesh(FIRE_EFFECT_NAME);
        mesh.effect = Some(Arc::new(
            crate::rendering::effects::test_fixtures::stub_material(),
        ));

        let prepared = prepare_submesh("fire.glb", 0, mesh, None);

        assert!(matches!(prepared.route, ShapeRoute::Effect { .. }));
    }

    #[test]
    fn a_leftover_inline_effect_shape_stays_in_the_object_path_behind_the_fx_toggle() {
        let prepared = prepare_submesh("fog.glb", 0, cpu_mesh(LEFTOVER_INLINE_EFFECT_NAME), None);

        assert!(matches!(prepared.route, ShapeRoute::Object));
        assert_eq!(
            visibility_flag(false, false, &prepared.material),
            INSTANCE_FLAGS_HIDDEN_FX
        );
    }

    #[test]
    fn a_refraction_shape_with_extras_belongs_to_the_refraction_stage() {
        let mut mesh = cpu_mesh(REFRACTION_NAME);
        mesh.refraction = Some(refraction_extras());

        let prepared = prepare_submesh("haze.glb", 0, mesh, None);

        assert!(matches!(prepared.route, ShapeRoute::Refraction { .. }));
    }

    #[test]
    fn a_refraction_shape_no_stage_draws_stays_behind_the_fx_toggle() {
        let prepared = prepare_submesh("haze.glb", 0, cpu_mesh(REFRACTION_NAME), None);

        assert!(matches!(prepared.route, ShapeRoute::Object));
        assert_eq!(
            visibility_flag(false, false, &prepared.material),
            INSTANCE_FLAGS_HIDDEN_FX
        );
    }

    #[test]
    fn an_effect_shape_on_a_skinned_model_is_drawn_by_the_object_path() {
        let mut material = SubMeshMaterial::parse(Some(LEFTOVER_INLINE_EFFECT_NAME));
        material.object_visibility = ObjectVisibility::Drawn;

        assert_eq!(visibility_flag(false, false, &material), 0);
        assert_ne!(
            material_instance_flags(&material) & INSTANCE_FLAGS_EFFECT,
            0
        );
        assert!(
            !crate::rendering::skinning::materials::PartPolicy::Prop(&[])
                .hides_part_by_default(Some(LEFTOVER_INLINE_EFFECT_NAME))
        );
        assert!(
            crate::rendering::skinning::materials::PartPolicy::Prop(&[])
                .hides_part_by_default(Some(REFRACTION_NAME))
        );
    }
    #[test]
    fn effects_models_are_fx_except_placed_decals() {
        // (path, fx_filename_rule, expected)
        let cases = [
            ("Meshes\\Effects\\Mist01.nif", false, true),
            ("meshes/effects/mist01.nif", false, true),
            ("Effects\\Mist01.nif", false, true),
            ("Meshes\\Effects\\DecalsPlaced\\Scorch01.nif", true, false),
            ("Meshes\\Props\\Crate.nif", true, false),
            ("Meshes\\Water\\FXWaterfall01.nif", true, true),
            ("Meshes\\Water\\FXWaterfall01.nif", false, false),
            ("Meshes\\fxstuff\\Crate.nif", true, false),
            ("Meshes\\Interiors\\IBeam01.nif", true, false),
        ];
        for (path, rule, expected) in cases {
            assert_eq!(is_fx_model(path, rule), expected, "{path} rule={rule}");
        }
    }

    #[test]
    fn two_sided_and_decal_materials_carry_their_flags() {
        let flags = material_flags("a_d.dds|a_n.dds|decal|ts");
        assert_eq!(flags, INSTANCE_FLAGS_DECAL | INSTANCE_FLAGS_TWO_SIDED);
    }

    fn rings(center: (i32, i32), full_radius: i32, lod_width: i32) -> Rings {
        Rings {
            center,
            full_radius,
            outer_radius: full_radius + lod_width,
        }
    }

    #[test]
    fn full_ring_is_a_chebyshev_square_including_its_edge() {
        let rings = rings((10, -4), 2, 3);
        assert!(rings.in_full((12, -6)));
        assert!(rings.in_full((8, -2)));
        assert!(!rings.in_full((13, -4)));
        assert!(!rings.in_full((10, -7)));
    }

    #[test]
    fn lod_ring_is_the_annulus_outside_the_full_ring() {
        let rings = rings((0, 0), 2, 3);
        assert!(!rings.in_lod((2, 2)));
        assert!(rings.in_lod((3, 0)));
        assert!(rings.in_lod((5, -5)));
        assert!(!rings.in_lod((6, 0)));
    }

    #[test]
    fn every_cell_is_in_at_most_one_ring() {
        let rings = rings((0, 0), 2, 3);
        let cells = (-8..=8).flat_map(|x| (-8..=8).map(move |y| (x, y)));
        for cell in cells {
            assert!(
                !(rings.in_full(cell) && rings.in_lod(cell)),
                "{cell:?} is in both rings"
            );
            assert_eq!(
                rings.in_any(cell),
                rings.in_full(cell) || rings.in_lod(cell),
                "{cell:?}"
            );
        }
    }

    #[test]
    fn full_cells_cover_exactly_the_full_square() {
        let rings = rings((3, 7), 2, 3);
        let cells = rings.full_cells();
        assert_eq!(cells.len(), 25);
        assert!(cells.iter().all(|cell| rings.in_full(*cell)));
        assert_eq!(cells.iter().collect::<HashSet<_>>().len(), 25);
    }

    #[test]
    fn lod_cells_cover_exactly_the_annulus() {
        let rings = rings((3, 7), 2, 3);
        let cells = rings.lod_cells();
        // (2*5+1)^2 - (2*2+1)^2
        assert_eq!(cells.len(), 96);
        assert!(cells.iter().all(|cell| rings.in_lod(*cell)));
        assert_eq!(cells.iter().collect::<HashSet<_>>().len(), 96);
    }

    #[test]
    fn a_zero_radius_full_ring_is_the_center_cell() {
        assert_eq!(rings((4, 4), 0, 1).full_cells(), vec![(4, 4)]);
    }

    #[test]
    fn standing_still_brings_no_cells_into_either_ring() {
        let rings = rings((0, 0), 2, 3);
        assert_eq!(rings.full_cells_entering(&rings), []);
        assert_eq!(rings.lod_cells_entering(&rings), []);
    }

    #[test]
    fn crossing_one_cell_east_brings_in_one_full_column() {
        let previous = rings((0, 0), 2, 3);
        let current = rings((1, 0), 2, 3);
        let entering: HashSet<_> = current.full_cells_entering(&previous).into_iter().collect();
        let expected: HashSet<_> = (-2..=2).map(|dy| (3, dy)).collect();
        assert_eq!(entering, expected);
    }

    #[test]
    fn crossing_one_cell_east_brings_in_the_far_lod_column_and_the_dropped_full_column() {
        let previous = rings((0, 0), 2, 3);
        let current = rings((1, 0), 2, 3);
        let entering: HashSet<_> = current.lod_cells_entering(&previous).into_iter().collect();
        let outer_column = (-5..=5).map(|dy| (6, dy));
        let dropped_full_column = (-2..=2).map(|dy| (-2, dy));
        let expected: HashSet<_> = outer_column.chain(dropped_full_column).collect();
        assert_eq!(entering, expected);
    }

    #[test]
    fn teleporting_brings_in_the_whole_full_ring() {
        let previous = rings((0, 0), 2, 3);
        let current = rings((100, 100), 2, 3);
        assert_eq!(current.full_cells_entering(&previous).len(), 25);
    }

    #[test]
    fn nearest_first_orders_by_ring_then_distance() {
        let rings = rings((10, 10), 2, 3);
        let sorted = rings.nearest_first(&[(12, 12), (11, 11), (10, 11), (10, 10), (9, 10)]);
        assert_eq!(sorted[0], (10, 10));
        assert_eq!(sorted[3], (11, 11));
        assert_eq!(sorted[4], (12, 12));
        assert_eq!(
            sorted[1..3].iter().collect::<HashSet<_>>(),
            HashSet::from([&(10, 11), &(9, 10)])
        );
    }

    #[test]
    fn nearest_first_prefers_a_closer_cell_over_a_further_one_in_the_same_ring() {
        let rings = rings((0, 0), 3, 3);
        let sorted = rings.nearest_first(&[(3, 3), (3, 0)]);
        assert_eq!(sorted, vec![(3, 0), (3, 3)]);
    }

    #[test]
    fn collision_ring_is_the_vanilla_radius_widened_by_the_physics_radius() {
        assert_eq!(collision_ring_radius(2, 0), 2);
        assert_eq!(collision_ring_radius(2, 2), 2);
        assert_eq!(collision_ring_radius(2, 5), 5);
    }

    #[test]
    fn streaming_integrates_at_least_one_cell_per_frame() {
        assert_eq!(cells_per_frame(LoadMode::Streaming, 0), 1);
        assert_eq!(cells_per_frame(LoadMode::Streaming, 3), 3);
    }

    #[test]
    fn loading_integrates_at_least_the_loading_floor() {
        assert_eq!(
            cells_per_frame(LoadMode::Loading, 1),
            LOADING_CELLS_PER_FRAME
        );
        assert_eq!(
            cells_per_frame(LoadMode::Loading, LOADING_CELLS_PER_FRAME + 8),
            LOADING_CELLS_PER_FRAME + 8
        );
    }

    fn group_with(instances: usize) -> CellObjectGroup {
        CellObjectGroup {
            mega_key: Arc::from("key"),
            instances: vec![GpuInstance::zeroed(); instances],
        }
    }

    #[test]
    fn group_base_offsets_are_running_instance_counts() {
        let groups = [group_with(3), group_with(0), group_with(5), group_with(2)];
        assert_eq!(group_base_offsets(&groups), vec![0, 3, 3, 8]);
    }

    #[test]
    fn group_base_offsets_of_no_groups_is_empty() {
        assert_eq!(group_base_offsets(&[]), Vec::<u32>::new());
    }

    #[test]
    fn world_aabb_of_a_translated_box_is_shifted() {
        let local = Aabb {
            min: Vec3::new(-1.0, -2.0, -3.0),
            max: Vec3::new(1.0, 2.0, 3.0),
        };
        let (min, max) = world_aabb(
            Some(&local),
            &Mat4::from_translation(Vec3::new(10.0, 0.0, 5.0)),
        );
        assert_eq!(min, [9.0, -2.0, 2.0]);
        assert_eq!(max, [11.0, 2.0, 8.0]);
    }

    #[test]
    fn world_aabb_rotated_a_quarter_turn_swaps_the_extents() {
        let local = Aabb {
            min: Vec3::new(-1.0, -2.0, -3.0),
            max: Vec3::new(1.0, 2.0, 3.0),
        };
        let quarter_turn_about_z = Mat4::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let (min, max) = world_aabb(Some(&local), &quarter_turn_about_z);
        let expected_min = Vec3::new(-2.0, -1.0, -3.0);
        let expected_max = Vec3::new(2.0, 1.0, 3.0);
        assert!(Vec3::from(min).abs_diff_eq(expected_min, 1e-5), "{min:?}");
        assert!(Vec3::from(max).abs_diff_eq(expected_max, 1e-5), "{max:?}");
    }

    #[test]
    fn world_aabb_without_a_mesh_box_is_a_unit_box_at_the_origin_of_the_transform() {
        let (min, max) = world_aabb(None, &Mat4::from_translation(Vec3::new(4.0, 5.0, 6.0)));
        assert_eq!(min, [3.0, 4.0, 5.0]);
        assert_eq!(max, [5.0, 6.0, 7.0]);
    }

    #[test]
    fn max_axis_scale_is_the_largest_column_length() {
        let transform = Mat4::from_scale(Vec3::new(2.0, 3.0, 4.0)).to_cols_array_2d();
        assert!((max_axis_scale(&transform) - 4.0).abs() < 1e-6);
    }

    #[test]
    fn max_axis_scale_ignores_rotation() {
        let transform = Mat4::from_rotation_y(1.0) * Mat4::from_scale(Vec3::splat(2.5));
        assert!((max_axis_scale(&transform.to_cols_array_2d()) - 2.5).abs() < 1e-5);
    }

    #[test]
    fn placements_demand_is_the_strongest_placement() {
        let view = DemandView::new(
            Some(Vec3::ZERO),
            ScreenView {
                vertical_fov: std::f32::consts::FRAC_PI_2,
                width: 1000,
                height: 1000,
            },
            0.0,
        );
        let near = ([9.0, 0.0, 0.0], [10.0, 1.0, 1.0], 1.0);
        let far = ([99.0, 0.0, 0.0], [100.0, 1.0, 1.0], 1.0);
        let demand = placements_demand(&view, 1.0, [far, near].into_iter());
        // 500 px per unit at distance 1, nearest box point at 9.
        assert!((demand - 500.0 / 9.0).abs() < 1e-3, "{demand}");
    }

    #[test]
    fn placements_demand_scales_with_the_placement_scale() {
        let view = DemandView::new(
            Some(Vec3::ZERO),
            ScreenView {
                vertical_fov: std::f32::consts::FRAC_PI_2,
                width: 1000,
                height: 1000,
            },
            0.0,
        );
        let placement = ([10.0, 0.0, 0.0], [11.0, 1.0, 1.0], 3.0);
        let demand = placements_demand(&view, 2.0, std::iter::once(placement));
        assert!((demand - 500.0 * 6.0 / 10.0).abs() < 1e-3, "{demand}");
    }

    #[test]
    fn placements_demand_without_placements_is_no_demand() {
        let view = DemandView::default();
        assert_eq!(placements_demand(&view, 1.0, std::iter::empty()), NO_DEMAND);
    }

    struct ReposedModel {
        root: tempfile::TempDir,
    }

    impl ReposedModel {
        const FILE: &'static str = "meshes/x.glb";

        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(root.path().join("meshes")).unwrap();
            std::fs::write(
                root.path().join(Self::FILE),
                r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[
                    {"name":"Root","children":[1,3]},
                    {"name":"CSight","children":[2]},
                    {"name":"Post","mesh":0},
                    {"name":"Body","mesh":0}],
                    "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
                    "buffers":[{"byteLength":36,"uri":"data:application/octet-stream;base64,AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAgD8AAAAA"}],
                    "bufferViews":[{"buffer":0,"byteLength":36}],
                    "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}]}"#,
            )
            .unwrap();
            std::fs::write(
                root.path().join("meshes/x.col.json"),
                r#"{"shapes":[
                    {"type":"sphere","radius":1.0,"center":[0,0,-4],"node":"Post"},
                    {"type":"sphere","radius":1.0,"center":[0,0,0],"node":"Body"},
                    {"type":"sphere","radius":1.0,"center":[1,2,3]}]}"#,
            )
            .unwrap();
            Self { root }
        }

        fn shapes(&self, path: &str) -> Vec<String> {
            let root = self.root.path().to_str().unwrap();
            load_collider_sidecar(root, path, &PlayerCollisionLayers::all_solid())
                .unwrap()
                .shapes
                .iter()
                .map(|part| format!("{:?}", part.shape))
                .collect()
        }
    }

    fn sight_repose(node: &str) -> Vec<NodeRepose> {
        vec![NodeRepose {
            node: node.to_owned(),
            delta: Mat4::from_translation(Vec3::new(0.0, 0.0, 2.5)),
        }]
    }

    #[test]
    fn a_path_without_reposes_loads_its_sidecar_shapes_as_the_file_has_them() {
        let model = ReposedModel::new();
        let root = model.root.path().to_str().unwrap();
        let direct = load_sidecar_file(
            &format!("{root}/meshes/x.col.json"),
            &PlayerCollisionLayers::all_solid(),
        )
        .unwrap();
        let direct: Vec<String> = direct
            .shapes
            .iter()
            .map(|part| format!("{:?}", part.shape))
            .collect();

        assert_eq!(model.shapes(ReposedModel::FILE), direct);
    }

    #[test]
    fn a_reposed_path_moves_the_shapes_under_the_node_and_no_other_shape() {
        let model = ReposedModel::new();
        let plain = model.shapes(ReposedModel::FILE);

        let reposed = model.shapes(&variant_path(ReposedModel::FILE, &sight_repose("CSight")));

        assert_eq!(reposed.len(), plain.len());
        assert_ne!(reposed[0], plain[0]);
        assert!(reposed[0].contains("-1.5"), "{}", reposed[0]);
        assert_eq!(reposed[1], plain[1]);
        assert_eq!(reposed[2], plain[2]);
    }

    fn node_positions(model: &ReposedModel, reposes: Vec<NodeRepose>) -> Vec<Vec<[f32; 3]>> {
        let root = model.root.path().to_str().unwrap();
        let path = variant_path(ReposedModel::FILE, &reposes);
        let LoadedModel::Static(meshes) =
            load_posed_model(root, ReposedModel::FILE, &path, reposes, false)
                .unwrap()
                .model
        else {
            unreachable!("the test model has no skeleton")
        };
        meshes
            .iter()
            .map(|mesh| mesh.vertices.iter().map(|vertex| vertex.position).collect())
            .collect()
    }

    #[test]
    fn a_reposed_model_moves_the_mesh_under_the_node_and_no_other_mesh() {
        let model = ReposedModel::new();
        let plain = node_positions(&model, vec![]);

        let reposed = node_positions(&model, sight_repose("CSight"));

        assert_eq!(reposed.len(), plain.len());
        assert_ne!(reposed[0], plain[0]);
        assert_eq!(reposed[1], plain[1]);
    }

    #[test]
    fn a_repose_of_a_node_the_model_lacks_leaves_mesh_and_shapes_both_where_they_were() {
        let model = ReposedModel::new();
        let path = variant_path(ReposedModel::FILE, &sight_repose("CGone"));

        assert_eq!(
            node_positions(&model, sight_repose("CGone")),
            node_positions(&model, vec![])
        );
        assert_eq!(model.shapes(&path), model.shapes(ReposedModel::FILE));
    }

    #[test]
    fn an_unreadable_model_takes_no_repose() {
        let applied = applied_reposes("no/such/root", "meshes/x.glb", sight_repose("CSight"));

        assert_eq!(applied.reposes, Vec::<NodeRepose>::new());
        assert_eq!(applied.shape_deltas, HashMap::new());
    }

    #[test]
    fn a_reposed_path_has_the_sidecar_path_of_its_file() {
        let reposed = variant_path(ReposedModel::FILE, &sight_repose("CSight"));

        assert_eq!(
            ragdoll_sidecar_path("root", &reposed),
            Some("root/meshes/x.col.json".to_owned())
        );
        assert_eq!(
            ragdoll_sidecar_path("root", &reposed),
            ragdoll_sidecar_path("root", ReposedModel::FILE)
        );
    }
    #[test]
    fn a_repose_of_a_node_the_model_lacks_leaves_every_shape_where_it_was() {
        let model = ReposedModel::new();
        let plain = model.shapes(ReposedModel::FILE);

        let reposed = model.shapes(&variant_path(ReposedModel::FILE, &sight_repose("CGone")));

        assert_eq!(reposed, plain);
    }

    /// Where the sights of the placed Hunting Rifle `1D2C50` stand in Bethesda world units, from
    /// the assembly and the REFR matrix the streamer uses.
    #[test]
    #[ignore = "needs a converted installation: set OPENFO4_INSTALL_DIR"]
    #[allow(
        clippy::unreadable_literal,
        clippy::excessive_precision,
        reason = "the reference poses are copied verbatim from the database"
    )]
    fn the_placed_hunting_rifle_shows_its_sights_in_bethesda_world_units() {
        use crate::assets::db::test_support::installed_database_path;
        use crate::assets::types::model_repose::adjustments_by_name;
        use crate::assets::types::weapon_assembly::assemble;
        use crate::assets::types::weapon_model::read_connect_info;
        use crate::assets::{AssetRootEnv, resolve_asset_root};

        let db = DbClient::new(&installed_database_path()).unwrap();
        let root = resolve_asset_root(
            &AssetRootEnv::from_process(),
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
        )
        .unwrap();
        let weapon = db.get_weapon_model("04F46A:Fallout4.esm").unwrap().unwrap();
        let mods: HashMap<String, ModRow> = db
            .get_mod_models(&weapon.default_mods)
            .unwrap()
            .unwrap_or_default()
            .into_iter()
            .map(|row| (row.form_key, row.row))
            .collect();
        let base_model = weapon.model_path.as_deref().unwrap();
        let assembly = assemble(
            base_model,
            Arc::new(read_connect_info(&root, base_model).unwrap()),
            &weapon.default_mods,
            |key| mods.get(key).cloned(),
            |path| read_connect_info(&root, path).ok().map(Arc::new),
        );

        let refs = [
            (
                "1D2C50:Fallout4.esm",
                [-94129.5234375, 11610.43359375, 6065.98974609375],
                [1.9569785594940186, 0.4081871509552002, 4.9825639724731445],
            ),
            (
                "14BFE5:Fallout4.esm",
                [5494.80712890625, 1102.7833251953125, 7050.7685546875],
                [-1.5703288316726685, -1.147631049156189, 4.712162971496582],
            ),
        ];
        for (ref_key, position, rotation) in refs {
            let mut object = PlacedObject::runtime(
                ref_key.to_owned(),
                "04F46A:Fallout4.esm".to_owned(),
                position,
                0.0,
                1,
            );
            object.rotation_x = rotation[0];
            object.rotation_y = rotation[1];
            object.rotation_z = rotation[2];
            let world = refr_world(&object);
            let at = |weapon_space: Mat4| {
                bethesda_space::position_from_engine(
                    world.transform_point3(weapon_space.transform_point3(Vec3::ZERO)),
                )
            };
            let point = |name: &str| {
                assembly
                    .parts()
                    .find_map(|part| {
                        part.connect
                            .parents
                            .iter()
                            .find(|point| point.name.eq_ignore_ascii_case(name))
                            .map(|point| part.part_to_weapon * point.node_world * point.local)
                    })
                    .unwrap_or_else(|| panic!("no point {name}"))
            };
            let front_sight = assembly
                .mods
                .iter()
                .flat_map(|part| &part.moved_nodes)
                .find(|node| node.name == "CFrontSight")
                .unwrap()
                .node_to_weapon;
            let (receiver, rear_sight, muzzle) =
                (Mat4::IDENTITY, point("P-Scope"), point("P-Muzzle"));

            let direction = (at(muzzle) - at(receiver)).normalize();
            println!("{ref_key} front sight (CFrontSight) {}", at(front_sight));
            println!("{ref_key} muzzle (P-Muzzle) {}", at(muzzle));
            println!("{ref_key} rear sight (P-Scope) {}", at(rear_sight));
            println!("{ref_key} receiver origin {}", at(receiver));
            println!("{ref_key} barrel direction receiver->muzzle {direction}");
            assert!((direction.length() - 1.0).abs() < 1e-5);

            for part in assembly
                .mods
                .iter()
                .filter(|part| !part.moved_nodes.is_empty())
            {
                let file = crate::assets::types::glb_key::glb_key(&part.model_path);
                let stem = file.strip_suffix(".glb").unwrap();
                let Some(sidecar) = crate::sim::collision::load_sidecar_file(
                    &format!("{}/{stem}.col.json", root.to_str().unwrap()),
                    &PlayerCollisionLayers::all_solid(),
                ) else {
                    continue;
                };
                let document = gltf::Gltf::open(root.join(&file)).unwrap().document;
                let reposes = part.reposes();
                let deltas = adjustments_by_name(&document, &reposes).unwrap();
                let moved = crate::sim::collision_repose::repose_shapes(&sidecar.shapes, &deltas);
                for (plain, moved) in sidecar.shapes.iter().zip(&moved) {
                    for (label, shape) in [("plain", plain), ("reposed", moved)] {
                        let crate::sim::collision::ColShape::Convex {
                            center,
                            rotation,
                            vertices,
                            ..
                        } = &shape.shape
                        else {
                            continue;
                        };
                        let corners: Vec<Vec3> = vertices
                            .iter()
                            .map(|vertex| {
                                bethesda_space::position_from_engine(
                                    world.transform_point3(
                                        part.part_to_weapon
                                            .transform_point3(*center + *rotation * *vertex),
                                    ),
                                )
                            })
                            .collect();
                        let min = corners.iter().copied().reduce(Vec3::min).unwrap();
                        let max = corners.iter().copied().reduce(Vec3::max).unwrap();
                        println!(
                            "{ref_key} {label} shape of node {:?}: world {min} .. {max}",
                            shape.node
                        );
                    }
                }
            }
        }
    }

    /// The parts of a placed weapon, taken through the streamer's own assembly and loaders, draw
    /// and collide as the plain files do: a repose never empties a part.
    #[test]
    #[ignore = "needs a converted installation: set OPENFO4_INSTALL_DIR"]
    fn every_part_of_the_placed_hunting_rifle_draws_and_collides_as_its_plain_file_does() {
        let streamer = real_install::installed_streamer();
        let shared = &streamer.worker_shared;
        let info = shared
            .base_object_lookup
            .get("04F46A:Fallout4.esm")
            .expect("the Hunting Rifle is a base object");
        let weapon = info.weapon.as_ref().expect("the Hunting Rifle is a weapon");
        let placed = shared
            .weapons
            .placed(weapon, &info.model_path, &shared.collision_manifest);
        assert_eq!(placed.skip, None);

        for part in &placed.parts {
            let plain_path = file_of(&part.mesh_path);
            let (posed, plain) = (
                parse_glb_submeshes(shared, &part.mesh_path),
                parse_glb_submeshes(shared, plain_path),
            );
            let (posed_shapes, plain_shapes) = (
                load_collision_shapes(shared, &part.mesh_path),
                load_collision_shapes(shared, plain_path),
            );
            println!(
                "{plain_path}: draw {} collision {} | submeshes {} / {} | shapes {} / {}",
                part.draw,
                part.collision.is_some(),
                posed.len(),
                plain.len(),
                posed_shapes.len(),
                plain_shapes.len()
            );
            assert_eq!(posed.len(), plain.len(), "{plain_path}: meshes");
            assert_eq!(posed.has_content(), plain.has_content(), "{plain_path}");
            assert_eq!(
                posed_shapes.len(),
                plain_shapes.len(),
                "{plain_path}: shapes"
            );
            if part.draw {
                assert!(posed.has_content(), "{plain_path} draws nothing");
            }
            if part.collision.is_some() {
                assert!(!posed_shapes.is_empty(), "{plain_path} has no collider");
            }
        }
    }

    #[test]
    #[ignore = "needs a converted installation with the oxygen tank model and the collision manifest"]
    fn real_install_a_havok_dynamic_oxygen_tank_loads_without_a_rig_so_it_runs_no_graph() {
        use crate::assets::{AssetRootEnv, resolve_asset_root};
        use crate::sim::collision::{load_manifest, manifest_key};

        const TANK: &str = r"meshes\setdressing\oxygentank\oxygentank.glb";
        let root = resolve_asset_root(
            &AssetRootEnv::from_process(),
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
        )
        .expect("set OPENFO4_INSTALL_DIR to a converted installation");
        let root = root.to_str().expect("the asset root is UTF-8");
        let manifest = load_manifest(&collision_manifest_path(root)).expect("the manifest loads");
        let dynamic = manifest
            .get(&manifest_key(TANK))
            .expect("the manifest lists the tank")
            .dynamic;

        let full_path = format!("{root}/{}", TANK.replace('\\', "/"));
        let asset = load_model(&full_path, TANK, dynamic).expect("the tank loads");

        assert!(dynamic, "the manifest marks the tank Havok-dynamic");
        assert!(
            matches!(asset.model, LoadedModel::Static(_)),
            "a Havok-dynamic model loads static, with no rig to engage a graph"
        );
    }
}
