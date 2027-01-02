//! Simulation side of the engine: physics, the player, and (eventually) all
//! gameplay state. Rules (docs/engine/README.md): the sim
//! owns its state, mutations enter only through [`SimCommand`]s, entities are
//! identified by [`EntityId`] — render code submits commands and reads poses.
//! rapier types must never leak outside this module.

pub mod bake;
mod cache_purge;
mod carry;
pub mod character_motion;
mod collider_user_data;
pub mod collision;
pub mod collision_box;
pub mod collision_repose;
mod command_budget;
pub mod commands;
pub mod container_menu;
pub mod container_overrides;
pub mod containers;
pub mod dev_equip;
mod drop_body_log;
mod dynamic_body;
mod dynamic_contact;
mod furniture_exemption;
mod furniture_motion;
pub mod furniture_state;
pub mod globals;
pub mod hud;
pub mod inventory;
mod inventory_event;
mod kinematic;
mod kinematic_carry;
pub mod limb;
pub mod menu;
mod mirror;
pub mod mouse_look;
mod mover_scene;
pub mod npc_body;
pub mod npc_capsule;
pub mod npc_follow;
mod physics;
pub mod pipboy;
mod player;
pub mod player_anim;
mod player_movement;
pub mod quantity;
pub mod quests;
pub mod quick_loot;
mod ragdoll;
mod ragdoll_pose;
pub mod ragdoll_spec;
mod ragdoll_tuning;
pub(crate) mod ready_weapon;
mod rounded_hull;
pub mod scenes;
mod sidecar_hash;
mod solid_mass;
mod sound_pose;
pub mod start_items;
mod terrain_field;
mod water_materials;
pub mod water_physics;
pub mod weather;
pub mod world_clock;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use glam::{Quat, Vec3};

use crate::footsteps::{FootstepEvent, SurfaceMaterial};
use crate::utils::warn_once;
use crate::weather::WeatherRollTable;

use character_motion::{CharacterShape, MotionLimits};
use command_budget::{Deferred, DeferredQueue};
use npc_body::{NpcBodyId, NpcBodyState, NpcOrder, PlayerContact};
use weather::{WeatherCycle, WeatherStep};

pub use carry::{CarriedInfo, GrabRefusal, ReleaseReason};
pub use commands::{
    AddedObjects, GraphEvent, KinematicPose, PlayerInput, SimCommand, look_direction,
};
pub use furniture_state::{FurniturePhase, PlayerFurniture};
pub use globals::GlobalStore;
pub use hud::{
    CompassFeed, CompassMarker, CompassMarkerKind, CrosshairState, HudSnapshot, MeterFill,
};
pub use inventory_event::{InventoryEvent, ItemGrantError};
pub use mouse_look::MouseLookSettings;
pub use physics::pick::{PickClass, PickRay};
pub use player::{CENTER_ABOVE_FEET, EyeHeights, EyeHeightsError};
pub use player_movement::{DirectionalSpeeds, MovementSpeeds, PlayerMovement};
pub use quests::{
    AliasError, AliasFillCause, AliasKey, AliasKind, AliasTarget, CreatePlacement,
    CreatedReference, DebugCommandError, DebugCommandTarget, DebugFrame, DebugQuestCommand,
    DebugQuestRunner, DeferredFill, FillFailure, FormRef, GlobalError, InstanceGlobalError,
    LocationKey, NoScriptVariables, ObjectiveError, ObjectiveFlags, OwnerLookupError, PlayerPlace,
    QuestClass, QuestCommand, QuestError, QuestEvent, QuestEventRecord, QuestKey, QuestNotice,
    QuestOverviewRow, QuestStateView, QuestTarget, RefKey, RefScriptType, RefTypes, ResetError,
    ResetOutcome, ResolveError, ScriptContext, ScriptObject, ScriptObjectEntry, ScriptRef,
    ScriptVariables, StageError, StartError, StartOutcome, StoryEvent, StoryEventCode, WorldFacts,
};
pub use ragdoll::{BodyDelta, MAX_SKINNED_RAGDOLLS, RagdollEntry, RagdollPoses};
pub use ragdoll_tuning::RagdollSettings;
pub use water_materials::{MaterialBuoyancy, WaterBodyProps};
pub use water_physics::{WaterCurrent, WaterQuery, WaterSurface};
pub use weather::{LightningStrike, WeatherSnapshot};
pub use world_clock::WorldClock;

/// The longest step the world clock takes in one frame.
const MAX_CLOCK_STEP_SECONDS: f32 = 0.25;

/// What the frame loop tells the sim about one frame, for the world clock.
#[derive(Clone, Copy, Debug)]
pub struct ClockFrame {
    /// Whether the game flow is in gameplay (not a menu, loading or the reveal).
    pub in_game: bool,
    /// The world time of the frame, from [`SimWorld::world_dt`].
    pub world_dt: f32,
}

/// Stable identity for sim entities. The player is entity 1; static world
/// collision is tracked per-cell rather than per-entity until something needs
/// to address individual statics.
#[derive(Copy, Clone, PartialEq, Eq, Hash, Debug)]
pub struct EntityId(pub u64);

pub const PLAYER_ENTITY: EntityId = EntityId(1);

/// The plugin name of references that exist only at runtime (dropped items); no plugin file can
/// carry it. The physics reserves its attribution slot before any cell loads.
pub const RUNTIME_REF_PLUGIN: &str = "*dropped";

/// Stable entity id for a placed reference, derived from its globally-unique
/// form key ("001ED5:Fallout4.esm") by FNV-1a so the sim (which keys dynamic
/// bodies) and the renderer (which keys instance rows) derive the *same* id
/// independently, with no shared registry. Values `0`/`1` are reserved (the
/// sentinel + [`PLAYER_ENTITY`]); a hash landing there is bumped to 2.
pub fn refr_entity_id(form_key: &str) -> EntityId {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in form_key.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    EntityId(if h < 2 { 2 } else { h })
}

/// Interpolated world pose of one simulated dynamic body, in glam types so no
/// rapier type leaves the sim. The render side composes this with the
/// placement's uniform scale.
pub struct DynamicPose {
    pub entity: EntityId,
    pub translation: Vec3,
    pub rotation: Quat,
}

const FOLD_DEFER_ENV: &str = "OPENFO4_SIM_FOLD_DEFER";

fn fold_deferral_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| crate::utils::env_flag(FOLD_DEFER_ENV, true))
}

/// Per-frame time the render side gives
/// [`SimWorld::drain_pending_colliders`] while collider adds are queued.
pub const COLLIDER_APPLY_BUDGET: Duration = Duration::from_millis(6);

/// Fixed sim tick: deterministic across frame rates.
pub const FIXED_DT: f32 = 1.0 / 60.0;

/// Most fixed steps one frame may run (4 steps = 15 fps floor before the sim
/// slows down). Normal frame rates never reach it, so stepping is unchanged.
const MAX_SUBSTEPS_PER_TICK: u32 = 4;

/// The most time one frame advances the world, the player's animation and the animated objects
/// by: the time of [`MAX_SUBSTEPS_PER_TICK`] fixed steps. A longer frame slows them down
/// together.
const MAX_FRAME_SECONDS: f32 = MAX_SUBSTEPS_PER_TICK as f32 * FIXED_DT;

/// The seconds a frame of `frame_dt` advances the animations that follow the world by.
pub(crate) fn capped_frame_seconds(frame_dt: f32) -> f32 {
    frame_dt.min(MAX_FRAME_SECONDS)
}

/// The two times of one frame: what the world advances by, which a menu pause sets to 0, and the
/// frame's own time. Both are seconds, so only the field names keep them apart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameTimes {
    pub world: f32,
    pub frame: f32,
}

impl FrameTimes {
    /// The same frame with the world's time capped like the player's animation.
    #[must_use]
    pub fn world_capped(self) -> Self {
        Self {
            world: capped_frame_seconds(self.world),
            frame: self.frame,
        }
    }
}

/// World-space size of one exterior cell. The streamer asserts its own
/// constant equals this one (single contract, two modules).
pub const CELL_SIZE_WORLD: f32 = 409.6;

pub type CellGrid = (i32, i32);

/// Engine-space south-west corner of an exterior cell (Bethesda +Y is engine -Z), at height 0.
pub(crate) fn grid_origin((gx, gy): CellGrid) -> Vec3 {
    Vec3::new(
        gx as f32 * CELL_SIZE_WORLD,
        0.0,
        -(gy as f32 * CELL_SIZE_WORLD),
    )
}

/// Engine-space position -> exterior cell grid coordinate. Mirrors
/// `WorldStreamer::camera_to_grid` (Bethesda +Y is engine -Z).
pub fn world_to_grid(pos: Vec3) -> CellGrid {
    (
        (pos.x / CELL_SIZE_WORLD).floor() as i32,
        (-pos.z / CELL_SIZE_WORLD).floor() as i32,
    )
}

/// The player's upright collision capsule, in engine space.
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct PlayerCapsuleSpec {
    pub center: Vec3,
    /// Half the length of the cylinder between the caps.
    pub half_cylinder: f32,
    pub radius: f32,
}

/// The spawned player's body, for what reacts to where its feet are.
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct PlayerBody {
    /// Engine-space position of the soles.
    pub feet: Vec3,
    /// Engine units from the soles to the top of the capsule.
    pub height: f32,
    /// Engine units, horizontal radius of the capsule.
    pub radius: f32,
}

/// Read-only player snapshot for the debug overlay.
pub struct PlayerDebug {
    pub pos: Vec3,
    pub grounded: bool,
    pub vertical_vel: f32,
    pub crouching: bool,
    pub spawned: bool,
    /// A spawn/teleport is pending a ground raycast (ground not ready yet).
    pub waiting_for_ground: bool,
    pub cell: CellGrid,
    pub cell_ready: bool,
}

/// What the debug aim ray hit, for the overlay readout.
pub struct RayHit {
    /// GLB mesh path, or "terrain".
    pub mesh_path: String,
    /// REFR form key ("001ED5:Fallout4.esm") — the game-wide unique
    /// placement id, distinguishing copies of the same mesh. `None` for
    /// terrain.
    pub ref_id: Option<String>,
    /// From the ray origin to the surface point hit: for an aim with a radius, to the point the
    /// ball touches.
    pub dist: f32,
}

/// Read-only physics stats for the debug overlay.
pub struct SimStats {
    pub collider_count: usize,
    pub cells_with_colliders: usize,
    pub last_step_micros: u64,
    pub steps_last_tick: u32,
    /// Dynamic bodies currently simulating (within the physics radius).
    pub active_dynamic: usize,
    /// Dynamic bodies resident (registered, active or frozen).
    pub dyn_total: usize,
}

/// A cell's collider payload waiting in the budgeted queue.
struct CellPayload {
    batch: Arc<collision::CellColliderBatch>,
    baked: Option<bake::BakedCellColliders>,
    skip: Arc<HashSet<EntityId>>,
    added: Vec<AddedObjects>,
}

impl CellPayload {
    /// A payload without edits.
    fn plain(
        batch: Arc<collision::CellColliderBatch>,
        baked: Option<bake::BakedCellColliders>,
    ) -> Self {
        Self {
            batch,
            baked,
            skip: Arc::default(),
            added: Vec::new(),
        }
    }
}

pub struct SimWorld {
    physics: physics::PhysicsContext,
    player: player::PlayerState,
    npc_bodies: npc_body::NpcBodies,
    input: commands::PlayerInput,
    accumulator: f32,
    steps_last_tick: u32,
    physics_diag_step: u64,
    warned_substep_clamp: bool,
    pipboy: pipboy::PipBoyModel,
    /// A start-up request to place the player-set marker at this Bethesda world `(x, y)`, carried
    /// out once the player stands in the world.
    pending_player_marker: Option<(f32, f32)>,
    /// How far a location marker may be to show on the compass, in game units.
    compass_location_range_units: Option<f32>,
    /// Z rotation in degrees of the `NorthMarker` of the interior the player is in; 0 without one.
    /// Read only in interior mode.
    interior_north_rotation_degrees: f32,
    world_clock: WorldClock,
    /// Until a climate is installed there is no weather.
    weather: Option<WeatherCycle>,
    /// While set, `tick` does not advance and collider adds are queued.
    fold_hold: bool,
    pending_colliders: DeferredQueue<CellPayload>,
    footsteps: Vec<FootstepEvent>,
    player_sounds: Vec<String>,
    graph_events: Vec<GraphEvent>,
    /// The annotation texts the player's animation raised while the player occupied furniture,
    /// each as a candidate graph event for that furniture.
    furniture_annotations: Vec<GraphEvent>,
    inventory_events: Vec<InventoryEvent>,
    /// Why the latest refused grab was refused, until taken.
    grab_refusal: Option<GrabRefusal>,
    /// No quest is known until `install_quests`.
    quests: quests::QuestSystem,
    /// Empty until `install_globals`.
    globals: GlobalStore,
    /// Only the player is an actor until `install_quests`.
    ref_types: RefTypes,
    /// Empty until `install_world_facts`.
    world_facts: WorldFacts,
    /// The playing scenes of the quests.
    scenes: scenes::SceneRunner,
    player_animation: Option<Box<player_anim::PlayerAnimation>>,
    containers: containers::ContainerStore,
    quick_loot: quick_loot::QuickLoot,
    container_menu: Option<container_menu::ContainerMenuSession>,
    container_menu_rules: container_menu::ContainerMenuRules,
    furniture: furniture_state::FurnitureOccupancy,
    /// What the world kept the player from following of the furniture clip's root motion since
    /// they sat down.
    furniture_drift: furniture_motion::EpisodeDrift,
}

impl SimWorld {
    pub fn new(movement: PlayerMovement, eye_heights: EyeHeights, world_clock: WorldClock) -> Self {
        let mut physics = physics::PhysicsContext::new();
        physics.set_water_query(water_physics::test_plane_from_env());
        Self {
            physics,
            player: player::PlayerState::new(movement, eye_heights),
            npc_bodies: npc_body::NpcBodies::default(),
            input: commands::PlayerInput::default(),
            accumulator: 0.0,
            steps_last_tick: 0,
            physics_diag_step: 0,
            warned_substep_clamp: false,
            pipboy: pipboy::PipBoyModel::new(Arc::default()),
            pending_player_marker: None,
            compass_location_range_units: None,
            interior_north_rotation_degrees: 0.0,
            world_clock,
            weather: None,
            fold_hold: false,
            pending_colliders: DeferredQueue::new(),
            footsteps: Vec::new(),
            player_sounds: Vec::new(),
            graph_events: Vec::new(),
            furniture_annotations: Vec::new(),
            inventory_events: Vec::new(),
            grab_refusal: None,
            quests: quests::QuestSystem::default(),
            globals: GlobalStore::default(),
            ref_types: RefTypes::default(),
            world_facts: WorldFacts::default(),
            scenes: scenes::SceneRunner::default(),
            player_animation: None,
            containers: containers::ContainerStore::default(),
            quick_loot: quick_loot::QuickLoot::default(),
            container_menu: None,
            container_menu_rules: container_menu::ContainerMenuRules::default(),
            furniture: furniture_state::FurnitureOccupancy::default(),
            furniture_drift: furniture_motion::EpisodeDrift::default(),
        }
    }

    /// Footstep events since the last drain, in the order they happened.
    pub fn drain_footsteps(&mut self) -> Vec<FootstepEvent> {
        std::mem::take(&mut self.footsteps)
    }

    /// The sounds the player's animation played since the last drain, by the editor id of the
    /// sound descriptor, in the order they happened.
    pub fn drain_player_sounds(&mut self) -> Vec<String> {
        std::mem::take(&mut self.player_sounds)
    }

    /// Sends `event` to the behavior graph of a placed reference. The sim holds no animated
    /// objects, so the renderer delivers it, at the start of its next object tick.
    pub fn send_graph_event(&mut self, event: GraphEvent) {
        self.graph_events.push(event);
    }

    /// The graph events sent since the last drain, in the order they were sent.
    pub fn drain_graph_events(&mut self) -> Vec<GraphEvent> {
        std::mem::take(&mut self.graph_events)
    }

    /// The annotation texts the player's animation raised since the last drain while the player
    /// occupied furniture, in the order they were raised, each as a candidate graph event for
    /// that furniture. The sim knows no graphs: the renderer decides which of them one takes.
    pub fn drain_furniture_annotations(&mut self) -> Vec<GraphEvent> {
        std::mem::take(&mut self.furniture_annotations)
    }

    /// Inventory events since the last drain, in the order they happened.
    pub fn drain_inventory_events(&mut self) -> Vec<InventoryEvent> {
        std::mem::take(&mut self.inventory_events)
    }

    /// Holds (or releases) the physics step and the player step. While held,
    /// `tick` runs nothing and `AddCellColliders` are queued for
    /// [`drain_pending_colliders`](Self::drain_pending_colliders) instead of
    /// inserted at once, so a bulk load pays no broad-phase fold per cell and
    /// no insert burst in one frame. Releasing lets the next `tick` fold every
    /// insert in one pass before any player query; the player spawn resumes
    /// from there, still gated on its cell's collision being installed.
    pub fn set_fold_hold(&mut self, hold: bool) {
        self.fold_hold = hold;
    }

    pub fn world_clock(&self) -> &WorldClock {
        &self.world_clock
    }

    /// Starts the weather of a climate on the world clock, replacing any weather before. The
    /// seed fixes the weathers that the climate brings and their order, however the frames are
    /// paced and whether or not it storms: the rolls and the lightning draw from streams of their
    /// own.
    pub fn install_weather(&mut self, table: WeatherRollTable, seed: u64) {
        self.weather = Some(WeatherCycle::seeded(
            table,
            seed,
            self.world_clock.total_hours(),
        ));
    }

    /// The weather as of the last [`advance_world_clock`](Self::advance_world_clock); `None`
    /// until a climate is installed.
    pub fn weather_snapshot(&self) -> Option<WeatherSnapshot<'_>> {
        self.weather.as_ref().map(WeatherCycle::snapshot)
    }

    /// The menu open over the world, if any.
    pub fn open_menu(&self) -> Option<menu::Menu> {
        if self.pipboy.open {
            Some(menu::Menu::PipBoy)
        } else {
            self.container_menu.as_ref().map(|_| menu::Menu::Container)
        }
    }

    /// The player lets go of a carried body while a menu is open. `pipboy_holds_player` suppresses
    /// movement input, but furniture root motion can still move the player while the Pip-Boy is open.
    fn hold_for_open_menu(&mut self) {
        if self.open_menu().is_some() {
            self.physics.release(ReleaseReason::MenuOpened);
        }
    }

    /// Whether the open menu stops the world.
    pub fn paused_by_menu(&self) -> bool {
        self.open_menu().is_some_and(menu::Menu::pauses_world)
    }

    /// The seconds of world time a frame of `dt` seconds carries: none while a menu pauses the
    /// world.
    pub fn world_dt(&self, dt: f32) -> f32 {
        if self.paused_by_menu() { 0.0 } else { dt }
    }

    /// Advances the world clock and the weather for one frame. The clock runs only in gameplay
    /// and not while a load holds the simulation; the step is bounded so a hitch cannot jump the
    /// day, and a negative or NaN step is no step. The weather follows the clock and its
    /// lightning takes the seconds of the step, so a storm is no faster at a fast clock. Call it
    /// once a frame, also outside gameplay: the strikes of the weather last one call.
    #[allow(
        clippy::manual_clamp,
        reason = "f32::clamp passes NaN through, max/min turn a NaN frame time into no progress"
    )]
    pub fn advance_world_clock(&mut self, frame: ClockFrame) {
        let seconds = if frame.in_game && !self.fold_hold {
            let seconds = frame.world_dt.max(0.0).min(MAX_CLOCK_STEP_SECONDS);
            self.world_clock.advance(seconds);
            seconds
        } else {
            0.0
        };
        if let Some(weather) = &mut self.weather {
            weather.advance(WeatherStep {
                clock_hours: self.world_clock.total_hours(),
                world_seconds: seconds,
            });
        }
    }

    /// Inserts queued collider work in FIFO order until `budget` is spent, at
    /// least one entry per call. The time of an insert includes any fallback
    /// shape build it has to do, so that cost is bounded by the same budget.
    pub fn drain_pending_colliders(&mut self, budget: Duration) {
        if self.pending_colliders.is_empty() {
            return;
        }
        let span = tracing::info_span!(
            "sim_drain_colliders",
            queued = self.pending_colliders.len(),
            applied = tracing::field::Empty
        )
        .entered();
        let started = Instant::now();
        let applied = self.pending_colliders.drain_within(
            budget,
            || started.elapsed(),
            |entry| apply_collider_work(&mut self.physics, entry),
        );
        span.record("applied", applied);
    }

    /// Drops every queued collider add and physics-centre move. A teleport
    /// into another worldspace calls this after its teardown removes, which
    /// already cover every registered grid: the queued work belongs to the
    /// world being left, and a stale centre move must not apply in the new one.
    pub fn discard_pending_colliders(&mut self) {
        self.pending_colliders.clear();
    }

    /// Whether collider work is still waiting in the queue.
    pub fn has_pending_colliders(&self) -> bool {
        !self.pending_colliders.is_empty()
    }

    /// Adds go to the queue while held, and while the queue still holds work:
    /// an add must not overtake the entries ahead of it.
    fn defers_colliders(&self) -> bool {
        self.fold_hold || !self.pending_colliders.is_empty()
    }

    /// Installs (or clears) the water source the clutter bodies react to.
    pub fn set_water_query(&mut self, query: Option<WaterQuery>) {
        self.physics.set_water_query(query);
    }

    /// Installs the MATT buoyancy table (by material hash) that dynamic bodies
    /// and ragdoll bones resolve their materials against. Call it before the
    /// first cell is added; without a table every body has buoyancy 1.0.
    pub fn set_material_buoyancy_table(&mut self, table: Arc<MaterialBuoyancy>) {
        self.physics.set_material_buoyancy_table(table);
    }

    /// Fixes the mean MATT `BNAM` buoyancy of a spawned dynamic body,
    /// overriding what its materials resolve to.
    pub fn set_material_buoyancy(&mut self, entity: EntityId, buoyancy: f32) {
        self.physics.set_material_buoyancy(entity, buoyancy);
    }

    /// Aims the kinematic bodies of animated parts at their latest world
    /// poses. Takes a slice instead of a command so the renderer's per-frame
    /// output reuses one buffer.
    pub fn set_kinematic_poses(&mut self, poses: &[KinematicPose]) {
        self.physics.set_kinematic_poses(poses);
    }

    /// Mutation entry point for sim commands.
    pub fn apply(&mut self, cmd: SimCommand) {
        match cmd {
            SimCommand::AddCellColliders { grid, batch, baked } => {
                self.add_cell_payload(grid, CellPayload::plain(batch, baked));
            }
            SimCommand::AddCellCollidersSkipping {
                grid,
                batch,
                baked,
                skip,
                added,
            } => self.add_cell_payload(
                grid,
                CellPayload {
                    skip,
                    added,
                    ..CellPayload::plain(batch, baked)
                },
            ),
            SimCommand::AddWorldObjects { grid, batch, baked } => {
                let payload = CellPayload::plain(batch, baked);
                if self.defers_colliders() {
                    self.pending_colliders.push_add_objects(grid, payload);
                } else {
                    apply_collider_work(&mut self.physics, Deferred::AddObjects { grid, payload });
                }
            }
            SimCommand::RemoveRefColliders { grid, ref_key } => {
                if self.defers_colliders() {
                    self.pending_colliders.push_remove_ref(grid, ref_key);
                } else {
                    apply_collider_work(&mut self.physics, Deferred::RemoveRef { grid, ref_key });
                }
            }
            SimCommand::RemoveCellColliders { grid } => {
                self.pending_colliders.cancel_add(grid);
                let _span =
                    tracing::trace_span!("sim_remove_cell", gx = grid.0, gy = grid.1).entered();
                self.physics.remove_cell(grid);
            }
            SimCommand::SetPhysicsCenter { grid, radius } => {
                if self.pending_colliders.is_empty() {
                    apply_collider_work(
                        &mut self.physics,
                        Deferred::PhysicsCenter { grid, radius },
                    );
                } else {
                    self.pending_colliders.push_physics_center(grid, radius);
                }
            }
            SimCommand::SpawnPlayer { pos } => {
                // Worldspace content grounds onto the first surface below the
                // start; an interior is placed at its authored start and settles
                // onto the object-mesh floor under gravity (no snap).
                let snap = if self.physics.interior_mode() {
                    player::SpawnSnap::Settle
                } else {
                    player::SpawnSnap::Down
                };
                self.physics.release(ReleaseReason::Teleported);
                self.player.request_spawn(pos, snap);
            }
            SimCommand::TeleportPlayer { pos } => {
                self.physics.release(ReleaseReason::Teleported);
                self.player.request_spawn(pos, player::SpawnSnap::Down);
            }
            SimCommand::SetPlayerInput(input) => self.input = input,
            SimCommand::SetInteriorMode(enabled) => self.physics.set_interior_mode(enabled),
            SimCommand::SetInteriorNorthRotation { degrees } => {
                self.interior_north_rotation_degrees = degrees;
            }
            SimCommand::ReleaseKinematicPoses(entities) => {
                self.physics.release_kinematic_poses(&entities);
            }
            SimCommand::ReleaseAllKinematicPoses => self.physics.release_all_kinematic_poses(),
            SimCommand::SetRagdollSettings(settings) => self.physics.set_ragdoll_settings(settings),
            SimCommand::PipBoy(action) => self.apply_pipboy(action),
            SimCommand::SetWeaponDrawn(drawn) => self.set_weapon_drawn(drawn),
            SimCommand::ReadyWeapon { pressed } => self.ready_weapon_key(pressed),
            SimCommand::CancelReadyWeapon => self.cancel_ready_weapon_key(),
            SimCommand::SetWorldClock(edit) => self.apply_clock_edit(edit),
            SimCommand::SetWeather(edit) => self.apply_weather_edit(edit),
            SimCommand::Quest(command) => self.apply_quest(&command),
            SimCommand::GrabBody { entity } => self.grab_body(entity),
            SimCommand::DropCarried => {
                if !self.physics.release(ReleaseReason::Dropped) {
                    tracing::debug!("sim: drop ignored, nothing is carried");
                }
            }
            SimCommand::ThrowCarried { charge_secs } => {
                let velocity = self.view().forward() * carry::throw_speed(charge_secs);
                if !self.physics.throw_carried(velocity) {
                    tracing::debug!("sim: throw ignored, nothing is carried");
                }
            }
            SimCommand::SitInFurniture { reference } => {
                if self.furniture.sit(reference) {
                    self.furniture_drift = furniture_motion::EpisodeDrift::default();
                    self.player.place_pending_spawn_on_its_point();
                }
            }
            SimCommand::BeginFurnitureExit => self.furniture.begin_exit(self.input.yaw),
            SimCommand::LeaveFurniture => self.furniture.leave(),
        }
    }

    fn add_cell_payload(&mut self, grid: CellGrid, payload: CellPayload) {
        if self.defers_colliders() {
            self.pending_colliders.push_add(grid, payload);
        } else {
            apply_collider_work(&mut self.physics, Deferred::AddCell { grid, payload });
        }
    }

    fn grab_body(&mut self, entity: EntityId) {
        let placed = self.player.spawned && self.player.pending_spawn.is_none();
        let grabbed = if self.paused_by_menu() || self.fold_hold {
            Err(GrabRefusal::SimulationPaused)
        } else if placed {
            self.physics.grab(entity, self.player.eye(), self.view())
        } else {
            Err(GrabRefusal::PlayerNotPlaced)
        };
        if let Err(refusal) = grabbed {
            self.grab_refusal = Some(refusal);
        }
    }

    /// The camera view of the latest player input.
    fn view(&self) -> carry::View {
        carry::View {
            yaw: self.input.yaw,
            pitch: self.input.pitch,
        }
    }

    /// The body the player carries, if any.
    pub fn carried(&self) -> Option<CarriedInfo> {
        self.physics.carried()
    }

    /// Why the body carried last was let go, once per release.
    pub fn take_release(&mut self) -> Option<ReleaseReason> {
        self.physics.take_release()
    }

    /// Why the latest refused [`SimCommand::GrabBody`] was refused, once per refusal.
    pub fn take_grab_refusal(&mut self) -> Option<GrabRefusal> {
        self.grab_refusal.take()
    }

    /// Whether `entity` is a loose body that [`SimCommand::GrabBody`] may pick up, mass aside.
    pub fn is_grabbable(&self, entity: EntityId) -> bool {
        self.physics.is_grabbable(entity)
    }

    /// [`is_grabbable`](Self::is_grabbable) and the body's mass is within what a grab lifts.
    pub fn can_carry(&self, entity: EntityId) -> bool {
        self.physics.can_carry(entity)
    }

    /// The player takes a placed item: `count` units of `form_key` join the inventory and the
    /// body of `entity` leaves the physics world. On `Err` nothing changed: the units are added
    /// first (the only step that can fail), the body removal cannot fail, the event comes last.
    /// A method and not a command, so the caller commits its own edit only after `Ok`.
    pub fn pick_up_item(
        &mut self,
        entity: EntityId,
        form_key: &str,
        count: u32,
    ) -> Result<(), ItemGrantError> {
        self.grant_units(form_key, count)?;
        if self.physics.remove_ref(entity).is_none() {
            warn_once("sim: pickup without body", || {
                format!(
                    "sim: picked up {form_key} (entity {entity:?}) which has no physics body; \
                     only the inventory changed"
                )
            });
        }
        self.record_inventory_event(InventoryEvent::Added {
            form_key: form_key.to_owned(),
            count,
        });
        Ok(())
    }

    /// Puts units back that the world did not take (a failed drop). No body, no event; on `Err`
    /// nothing changed.
    pub fn restore_units(&mut self, form_key: &str, count: u32) -> Result<(), ItemGrantError> {
        self.grant_units(form_key, count)
    }

    /// Installs the container records and the store their contents are kept in.
    pub fn install_containers(&mut self, store: containers::ContainerStore) {
        self.containers = store;
    }

    /// Adds `count` units of `form_key` to what the player holds: bottle caps to the caps the
    /// Pip-Boy counts, anything else to the inventory. On `Err` nothing changed.
    fn grant_units(&mut self, form_key: &str, count: u32) -> Result<(), ItemGrantError> {
        if form_key == pipboy::CAPS_FORM_KEY {
            self.pipboy.caps =
                self.pipboy
                    .caps
                    .checked_add(count)
                    .ok_or(ItemGrantError::CapsOverflow {
                        held: self.pipboy.caps,
                        count,
                    })?;
            return Ok(());
        }
        let definition =
            self.pipboy
                .catalog
                .item(form_key)
                .ok_or_else(|| ItemGrantError::UnknownItem {
                    form_key: form_key.to_owned(),
                })?;
        self.pipboy.inventory.add_units(definition, count)?;
        Ok(())
    }

    /// Adds `count` units moved out of another inventory's `stack` to what the player holds:
    /// bottle caps to the caps the Pip-Boy counts, anything else of a record the catalog knows
    /// with the stack's own data (see [`inventory::Inventory::add_moved`]). On `Err` nothing
    /// changed.
    fn grant_moved(
        &mut self,
        stack: &inventory::InventoryItem,
        count: u32,
    ) -> Result<(), ItemGrantError> {
        let form_key = stack.form_key.as_deref().unwrap_or_default();
        if form_key == pipboy::CAPS_FORM_KEY {
            return self.grant_units(form_key, count);
        }
        if self.pipboy.catalog.item(form_key).is_none() {
            return Err(ItemGrantError::UnknownItem {
                form_key: form_key.to_owned(),
            });
        }
        self.pipboy.inventory.add_moved(stack, count)?;
        Ok(())
    }

    fn apply_clock_edit(&mut self, edit: commands::ClockEdit) {
        let result = match edit {
            commands::ClockEdit::SetHour(hour) => self.world_clock.set_hour(hour),
            commands::ClockEdit::SetPaused(paused) => {
                self.world_clock.set_paused(paused);
                Ok(())
            }
            commands::ClockEdit::SetTimeScale(scale) => self.world_clock.set_time_scale(scale),
        };
        if let Err(error) = result {
            tracing::warn!("sim: world clock edit {edit:?} rejected: {error}");
        }
    }

    fn apply_weather_edit(&mut self, edit: commands::WeatherEdit) {
        let Some(weather) = &mut self.weather else {
            tracing::warn!("sim: weather edit {edit:?} dropped: no weather is installed");
            return;
        };
        if let Err(error) = weather.apply(edit) {
            tracing::warn!("sim: weather edit {edit:?} rejected: {error}");
        }
    }

    fn apply_pipboy(&mut self, action: pipboy::PipBoyAction) {
        if action == pipboy::PipBoyAction::Open && self.container_menu.is_some() {
            tracing::warn!("sim: the Pip-Boy does not open over the container screen");
            return;
        }
        let open_or_close = matches!(
            action,
            pipboy::PipBoyAction::Open | pipboy::PipBoyAction::Close
        );
        if self.ignores_pipboy_press(&action) {
            tracing::info!(
                "sim: Pip-Boy {action:?} ignored: the arm is {:?}",
                self.pipboy_presence()
            );
            return;
        }
        if open_or_close {
            tracing::info!(
                "sim: Pip-Boy {action:?} accepted, the arm is {:?}",
                self.pipboy_presence()
            );
        }
        if matches!(action, pipboy::PipBoyAction::Drop { .. }) && !self.player.footing.grounded {
            self.pipboy.reject(pipboy::PipBoyActionError::Airborne);
            return;
        }
        if matches!(action, pipboy::PipBoyAction::Open) {
            self.refresh_pipboy_quests();
        }
        let toggled_quest = match &action {
            pipboy::PipBoyAction::ToggleQuestTracked(id) => Some(id.clone()),
            _ => None,
        };
        let mut effects = self.pipboy.submit(action);
        if let Some(id) = toggled_quest {
            self.route_pipboy_tracking(&id);
        }
        self.player.heal(effects.heal_hp);
        if let Some(stack) = effects.dropped.take() {
            self.record_inventory_event(InventoryEvent::Dropped {
                form_key: stack.form_key,
                count: stack.count,
            });
        }
        self.hold_for_open_menu();
    }

    /// The latest player input as the player acts on it: the keys the player holds stay in
    /// `input` through the Pip-Boy, but the player stands still while the Pip-Boy holds them (see
    /// [`Self::pipboy_holds_player`]) and walks on if the key is still held by then.
    fn walking_input(&self) -> commands::PlayerInput {
        if self.pipboy_holds_player() {
            self.input.without_movement()
        } else {
            self.input
        }
    }

    /// Whether the player runs forward with the sprint toggle on, as the player acts on the input:
    /// not while the Pip-Boy is open or its arm is not down, however the keys are held.
    pub fn player_sprints_forward(&self) -> bool {
        let input = self.walking_input();
        input.sprint && input.move_dir.y > 0.0
    }

    /// Whether `action`, an open or close made while the arm raises or lowers the Pip-Boy, is
    /// dropped without queueing it, as vanilla does with a tap inside the motion. The question is
    /// asked when the action is made, the release of Tab; see [`pipboy::PipBoyPresence::is_moving`]
    /// for the unmeasured case of a press that began during the motion.
    pub fn ignores_pipboy_press(&self, action: &pipboy::PipBoyAction) -> bool {
        matches!(
            action,
            pipboy::PipBoyAction::Open | pipboy::PipBoyAction::Close
        ) && self.pipboy_presence().is_moving()
    }

    /// Fixed-step accumulator loop. While the fold is held it does nothing and
    /// leaves the accumulator as it was, so held frames neither add time that
    /// would be caught up after the release nor disturb the interpolation
    /// state. Capped at [`MAX_SUBSTEPS_PER_TICK`] steps
    /// worth of time so a slow frame never spirals into ever more catch-up
    /// steps (each step makes the next frame slower); beyond the cap the sim
    /// runs in slow motion rather than stalling the frame. The player's
    /// animation steps once per call, after the fixed steps, by `frame_dt` capped like the
    /// steps, so animation and movement slow down together below 15 fps. The per-substep and
    /// per-command spans are `trace` level: see them with
    /// `RUST_LOG=openfo4=trace OPENFO4_LOG_SPANS=1`.
    pub fn tick(&mut self, frame_dt: f32) {
        self.place_pending_player_marker();
        if let Some(animation) = self.player_animation.as_deref_mut() {
            animation.observe_look(self.input.yaw, self.input.pitch, frame_dt);
        }
        if self.world_paused() {
            self.steps_last_tick = 0;
            self.animate_player_while_paused(frame_dt);
            return;
        }
        if self.fold_hold {
            self.steps_last_tick = 0;
            return;
        }
        let wanted = self.accumulator + frame_dt.max(0.0);
        let dropped = wanted - MAX_FRAME_SECONDS;
        if dropped > f32::EPSILON && !self.warned_substep_clamp {
            self.warned_substep_clamp = true;
            tracing::warn!(
                "sim: frame took {:.1} ms; clamping to {MAX_SUBSTEPS_PER_TICK} fixed steps per frame (physics slows down while frames are this slow; logged once)",
                frame_dt * 1000.0
            );
        }
        self.accumulator = wanted.min(MAX_FRAME_SECONDS);
        let substeps_span =
            tracing::info_span!("sim_substeps", steps = tracing::field::Empty).entered();
        let mut steps = 0u32;
        let mut launched = false;
        while self.accumulator >= FIXED_DT {
            self.accumulator -= FIXED_DT;
            self.physics_diag_step = self.physics_diag_step.wrapping_add(1);
            // Fold collider changes into the broad-phase BVH before the
            // character controller queries. Clean ticks skip the pipeline
            // entirely — with a static-only world there is nothing to
            // simulate, and stepping 200k+ static colliders per tick was a
            // frame killer (the broad phase re-optimizes its tree per step).
            let input = self.walking_input();
            self.physics.update_water(self.player.pos);
            self.physics.drive_carried(
                self.player.eye_after_next_step(FIXED_DT),
                self.view(),
                input.spin,
                FIXED_DT,
            );
            let needs_step = {
                let _span = tracing::trace_span!("sim_needs_step").entered();
                self.physics.needs_step()
            };
            if needs_step {
                self.physics.step();
            }
            let hinge_lines = crate::diag::enabled(crate::diag::Channel::PhysicsContact)
                .then(|| self.physics.hinge_diagnostic_lines(self.physics_diag_step));
            let mut contact_trace = hinge_lines
                .as_ref()
                .map(|_| dynamic_contact::ContactTrace::new(self.physics_diag_step));
            {
                let _span = tracing::trace_span!("sim_player_step").entered();
                self.player
                    .occupy_furniture(self.furniture.reference().map(|reference| {
                        character_motion::OccupiedFurniture {
                            colliders: self.physics.packed_ref_key(reference),
                        }
                    }));
                player::step_player(
                    &mut self.player,
                    &input,
                    &mut self.physics,
                    FIXED_DT,
                    contact_trace.as_mut(),
                );
            }
            if let Some(hinge_lines) = hinge_lines {
                use crate::diag::{Channel, emit_event, physics_contact::player_line};
                emit_event(
                    Channel::PhysicsContact,
                    &player_line(self.physics_diag_step, player::soles_below(self.player.pos)),
                );
                for line in hinge_lines {
                    emit_event(Channel::PhysicsContact, &line);
                }
                if let Some(trace) = contact_trace {
                    for line in trace.lines {
                        emit_event(Channel::PhysicsContact, &line);
                    }
                }
            }
            launched |= self.player.launched;
            {
                let _span = tracing::trace_span!("sim_npc_step").entered();
                self.npc_bodies.step(&mut self.physics, FIXED_DT);
            }
            steps += 1;
        }
        substeps_span.record("steps", steps);
        self.steps_last_tick = steps;
        drop(substeps_span);
        self.step_player_animation(frame_dt, launched);
    }

    /// Adds the capsule body of an AI actor, to stand with its soles on the ground below `feet`
    /// once the collision of its cell is resident. It holds until ordered.
    pub fn spawn_npc_body(
        &mut self,
        id: NpcBodyId,
        feet: Vec3,
        yaw: f32,
        shape: CharacterShape,
        limits: MotionLimits,
    ) {
        self.npc_bodies
            .spawn(id, feet, yaw, shape, limits, &mut self.physics);
    }

    /// Removes a body; returns whether there was one.
    pub fn remove_npc_body(&mut self, id: NpcBodyId) -> bool {
        self.npc_bodies.remove(id, &mut self.physics)
    }

    /// Whether the bodies of NPCs are solid for the player: the colliders of those that stand or
    /// step aside stop it. Off, the player walks through every body.
    pub fn set_solid_npc_bodies(&mut self, solid: bool) {
        self.physics.set_solid_npc_bodies(solid);
        self.npc_bodies.resync_colliders(&mut self.physics);
    }

    /// The bodies the player ran into since the last call, each once, with where the player stood
    /// and was heading. A body removed since is not among them.
    pub fn drain_player_contacts(&mut self) -> Vec<PlayerContact> {
        let player_feet = player::soles_below(self.player.pos);
        let player_velocity = self.player.horizontal_vel;
        self.player
            .take_npc_body_contacts()
            .into_iter()
            .filter_map(|handle| self.npc_bodies.owner_of(handle))
            .map(|body| PlayerContact {
                body,
                player_feet,
                player_velocity,
            })
            .collect()
    }

    /// Sets what a body does from its next step on; returns whether there is such a body.
    pub fn set_npc_order(&mut self, id: NpcBodyId, order: NpcOrder) -> bool {
        self.npc_bodies.set_order(id, order)
    }

    pub fn npc_body_state(&self, id: NpcBodyId) -> Option<NpcBodyState> {
        self.npc_bodies.state(id, &self.physics)
    }

    /// Whether the collision of the cell around `position` is installed, so that a body asked to
    /// stand there is placed in the next step.
    pub fn collision_resident_at(&self, position: Vec3) -> bool {
        self.physics.spawn_ready(world_to_grid(position))
    }

    /// The limits every NPC body moves by.
    pub const fn npc_motion_limits() -> MotionLimits {
        player::WALKING_LIMITS
    }

    pub fn npc_body_count(&self) -> usize {
        self.npc_bodies.len()
    }

    /// How many bodies a tick steps: those that are not asleep.
    pub fn npc_awake_count(&self) -> usize {
        self.npc_bodies.awake_count()
    }

    /// What the soles stand on, sampled once per call.
    fn surface_under_feet(
        player: &player::PlayerState,
        physics: &physics::PhysicsContext,
    ) -> SurfaceMaterial {
        let (origin, reach) = player.sole_probe();
        physics.ground_surface(origin, reach)
    }

    /// First-person eye position, interpolated between the last two fixed
    /// steps. `None` until the player has spawned onto the ground, and again
    /// while a teleport waits for its destination collision: returning the
    /// stale pre-teleport position would snap the camera (and with it the
    /// streamer) back to the old cell, unloading the very colliders the
    /// pending ground-snap is waiting on.
    pub fn player_eye(&self) -> Option<Vec3> {
        self.player_placed()
            .then(|| self.player.eye_between_steps(self.interp_alpha()))
    }

    /// How far the player's stance puts the eye below the standing height, in engine units: zero
    /// standing, the sneak shift sneaking. The first-person camera bone moves by it as well.
    pub fn player_eye_drop(&self) -> f32 {
        self.player.eye_drop()
    }

    /// The interpolated body of the player; `None` under the same conditions as
    /// [`player_eye`](Self::player_eye).
    pub fn player_body(&self) -> Option<PlayerBody> {
        let center = self.interpolated_player_center()?;
        Some(PlayerBody {
            feet: player::soles_below(center),
            height: player::TOP_ABOVE_FEET,
            radius: player::RADIUS,
        })
    }

    /// The player's collision capsule after fixed steps and any clip movement (not interpolated);
    /// `None` under the same conditions as [`player_eye`](Self::player_eye).
    pub fn player_capsule(&self) -> Option<PlayerCapsuleSpec> {
        if !self.player_is_placed() {
            return None;
        }
        Some(PlayerCapsuleSpec {
            center: self.player.pos,
            half_cylinder: player::HALF_CYLINDER,
            radius: player::RADIUS,
        })
    }

    /// The furniture the player is in, as the last `SitInFurniture` or `LeaveFurniture` left it.
    pub fn player_furniture(&self) -> Option<PlayerFurniture> {
        self.furniture.current()
    }

    /// Spawned onto the ground and not waiting for a teleport's destination collision.
    fn player_is_placed(&self) -> bool {
        self.player.spawned && self.player.pending_spawn.is_none()
    }

    /// The capsule centre interpolated between the last two fixed-step positions, both shifted by
    /// clip movement; `None` under the same conditions as [`player_eye`](Self::player_eye).
    fn interpolated_player_center(&self) -> Option<Vec3> {
        self.player_placed().then(|| {
            self.player
                .prev_pos
                .lerp(self.player.pos, self.interp_alpha())
        })
    }

    /// Whether the player stands in the world: spawned, and no teleport waits for its ground.
    fn player_placed(&self) -> bool {
        self.player.spawned && self.player.pending_spawn.is_none()
    }

    /// Moves the bodies' water entries since the last call into `out`
    /// (engine-space body origins).
    pub fn drain_water_entries(&mut self, out: &mut Vec<Vec3>) {
        self.physics.drain_water_entries(out);
    }

    /// Render-frame interpolation factor between the last two fixed steps
    /// (render outruns the 60 Hz tick). Shared by the player eye and the
    /// dynamic-body pose readback so both interpolate identically.
    fn interp_alpha(&self) -> f32 {
        (self.accumulator / FIXED_DT).clamp(0.0, 1.0)
    }

    /// Interpolated poses of every simulating dynamic body, for the renderer to
    /// write into the instance buffer. Read-only (`&self`), glam-typed — it must
    /// never feed back into the sim. Empty when nothing is simulating.
    pub fn dynamic_poses(&self, out: &mut Vec<DynamicPose>) {
        out.clear();
        self.physics.dynamic_poses(self.interp_alpha(), out);
    }

    pub fn ragdoll_settings(&self) -> RagdollSettings {
        self.physics.ragdoll_settings()
    }

    /// Body motions of the ragdolls whose pose changed since the last call.
    pub fn ragdoll_poses(&mut self, out: &mut RagdollPoses) {
        self.physics.ragdoll_poses(out);
    }

    /// Publishes a ragdoll's pose again on the next
    /// [`ragdoll_poses`](Self::ragdoll_poses) when it is not at rest (moved, or
    /// authored by the REFR): for a consumer that learned of the placement after
    /// the sim first published it. No-op for any other entity.
    pub fn republish_ragdoll(&mut self, entity: EntityId) {
        self.physics.republish_ragdoll(entity);
    }

    /// Whether the sim publishes a pose for this entity instead of leaving it at
    /// rest: the REFR's authored pose, or where its ragdoll last came to rest
    /// (it respawns there when its cell returns).
    pub fn ragdoll_has_pose(&self, entity: EntityId) -> bool {
        self.physics.ragdoll_has_pose(entity)
    }

    /// The renderer cannot skin `model_path` (the `ObjectColliderGroup::path` of
    /// the placements): they all revert to static collision and the model is
    /// never a ragdoll again this session.
    pub fn disable_ragdoll_model(&mut self, model_path: &str) {
        self.physics.disable_ragdoll_model(model_path);
    }

    pub fn player_debug(&self) -> PlayerDebug {
        let cell = world_to_grid(self.player.pos);
        PlayerDebug {
            pos: self.player.pos,
            grounded: self.player.footing.grounded,
            vertical_vel: self.player.footing.vertical_vel,
            crouching: self.player.crouching,
            spawned: self.player.spawned,
            waiting_for_ground: self.player.pending_spawn.is_some(),
            cell,
            cell_ready: self.physics.spawn_ready(cell),
        }
    }

    #[cfg(test)]
    pub(crate) fn furniture_clip_probe(
        &self,
        asked_step: Option<(Vec3, Vec3)>,
    ) -> (Option<bool>, Option<f32>) {
        self.player.furniture_clip_probe(&self.physics, asked_step)
    }

    #[cfg(test)]
    pub(crate) const fn furniture_clip_contact_offset() -> f32 {
        player::OFFSET
    }

    /// The player body's engine-space velocity: the horizontal velocity of the last fixed step
    /// and the vertical one. The vertical velocity is the one at the end of that step; the capsule
    /// moved by the mean of its start and end velocities.
    pub fn player_velocity(&self) -> Vec3 {
        let horizontal = self.player.horizontal_vel;
        Vec3::new(horizontal.x, self.player.footing.vertical_vel, horizontal.y)
    }

    /// Read-only HUD feed for the native overlay (HP/AP/crosshair/compass). Mirrors
    /// [`player_debug`](Self::player_debug): gameplay values are derived here,
    /// the render layer reads only final numbers. The crosshair carries the
    /// movement-bloom radius; the render layer may override the state to
    /// `Activate` from the door-aim ray (the sim is camera-agnostic).
    pub fn hud_snapshot(&self) -> HudSnapshot {
        let (hp, hp_max) = self.player.health();
        let (ap, ap_max) = self.player.action_points();
        // Unarmed (there is no weapon system yet) → FO4's small Dot reticle.
        // The Standard 4-tick spread reticle is the armed state and returns when
        // weapons land; the render layer overrides this to Activate on door-aim.
        let crosshair = if self.player.spawned {
            CrosshairState::Dot
        } else {
            CrosshairState::Hidden
        };
        HudSnapshot {
            visible: self.player.spawned,
            hp: MeterFill::new(hp, hp_max),
            ap: MeterFill::new(ap, ap_max),
            crosshair,
            compass: CompassFeed {
                heading_deg: self.compass_heading_degrees(),
                markers: self.exterior_position().map_or_else(Vec::new, |origin| {
                    hud::compass_markers(origin, self.compass_location_range_units, &self.pipboy)
                }),
            },
        }
    }

    /// The compass heading, unrounded: the camera's, turned by the north of the interior in an
    /// interior. The Pip-Boy map arrow keeps the raw yaw, as it points on the exterior world map.
    fn compass_heading_degrees(&self) -> f32 {
        let yaw = self.input.yaw;
        if self.physics.interior_mode() {
            crate::bethesda_space::interior_compass_heading_degrees(
                yaw,
                self.interior_north_rotation_degrees,
            )
        } else {
            crate::bethesda_space::exact_compass_heading_degrees(yaw)
        }
    }

    /// Installs the Pip-Boy definitions loaded at startup and builds the model over them, with
    /// the map markers known as `discovery` says.
    pub fn set_pipboy_catalog(
        &mut self,
        catalog: Arc<pipboy::PipBoyCatalog>,
        discovery: pipboy::MarkerDiscoveryStart,
    ) {
        self.pipboy = pipboy::PipBoyModel::with_marker_discovery(catalog, discovery);
    }

    /// Asks for the player-set marker to be placed at the Bethesda world position `(x, y)` (game
    /// units) as soon as the player has spawned, through the action the Pip-Boy map places it with.
    /// Like the map, the marker takes the player's height at that moment.
    pub fn set_start_player_marker(&mut self, x: f32, y: f32) {
        self.pending_player_marker = Some((x, y));
    }

    fn place_pending_player_marker(&mut self) {
        let Some((x, y)) = self.pending_player_marker else {
            return;
        };
        let Some(body) = self.player_body() else {
            return;
        };
        self.pending_player_marker = None;
        let ground = crate::bethesda_space::position_to_engine(x, y, 0.0);
        self.apply_pipboy(pipboy::PipBoyAction::PlaceCustomMarker(Vec3::new(
            ground.x,
            body.feet.y,
            ground.z,
        )));
    }

    /// Installs the distance, in game units, within which location markers show on the compass.
    pub fn set_compass_location_range(&mut self, units: f32) {
        self.compass_location_range_units = Some(units);
    }

    /// Where the player is for the Pip-Boy arrow and the compass markers: the feet, in an
    /// exterior only. In fly mode, a development mode without a counterpart in the original, the
    /// markers are placed from the parked body while the heading follows the camera, so they do
    /// not follow the camera's position. A screenshot freezes the camera at the body's position
    /// and is not affected.
    fn exterior_position(&self) -> Option<Vec3> {
        if self.physics.interior_mode() {
            None
        } else {
            self.player_body().map(|body| body.feet)
        }
    }

    /// Read-only Pip-Boy feed for the render layer, valid for this frame.
    pub fn pipboy_snapshot(&self) -> pipboy::PipBoySnapshot<'_> {
        let (hp, hp_max) = self.player.health();
        let (ap, ap_max) = self.player.action_points();
        let position = self.exterior_position();
        pipboy::PipBoySnapshot {
            model: &self.pipboy,
            clock: self.world_clock.date(),
            vitals: pipboy::PlayerVitals {
                hp,
                hp_max,
                ap,
                ap_max,
                position,
                heading_yaw: self.input.yaw,
            },
        }
    }

    pub fn stats(&self) -> SimStats {
        SimStats {
            collider_count: self.physics.collider_count(),
            cells_with_colliders: self.physics.cell_count(),
            last_step_micros: self.physics.last_step_micros,
            steps_last_tick: self.steps_last_tick,
            active_dynamic: self.physics.active_dynamic_count(),
            dyn_total: self.physics.dynamic_body_count(),
        }
    }

    /// Generation of the queryable collider set: moves when a physics step
    /// folds collider changes into the broad phase. The debug wireframe
    /// rebuilds when this differs from its cached value.
    pub fn collider_generation(&self) -> u64 {
        self.physics.collider_generation()
    }

    /// The per-frame fold after streamer commands. With
    /// deferral (the default; `OPENFO4_SIM_FOLD_DEFER=0` opts out) it is skipped:
    /// the collider set stays dirty and the next fixed `tick` refreshes the
    /// broad phase inside its regular step (`needs_step` is true while dirty)
    /// before any player query, so several frames of streamed cells share one
    /// refresh. Only the debug wireframe and the aim rays (door activation,
    /// debug readout) lag, by at most one tick. They stay correct: a ray
    /// resolves the hit leaf's handle to the collider currently in that slot
    /// and tests its real shape, so a stale leaf over a reused slot can at
    /// worst miss a just-streamed collider for a tick, never report a wrong one.
    pub fn flush_colliders_per_frame(&mut self) {
        if fold_deferral_enabled() {
            return;
        }
        self.flush_colliders();
    }

    /// Fold pending collider changes into the broad phase without running a
    /// fixed tick. The render side calls this every frame after applying
    /// streamer commands: a frame that accumulates less than one fixed
    /// step runs no substep and folds nothing, and without the fold AABB
    /// queries (the collision wireframe) read a frozen BVH — streamed cells
    /// never appear, and stale leaves can alias reused collider slots. A clean
    /// frame is a no-op. While the fold is held this does nothing at all, even
    /// for an explicit teleport fold: the next unheld `tick` folds every
    /// pending change in one pass before the first player query.
    pub fn flush_colliders(&mut self) {
        if self.fold_hold {
            return;
        }
        // Fold pending collider changes into the broad phase WITHOUT advancing
        // dynamics — the fixed `tick` owns time advancement. A full `step()`
        // here would double-step awake clutter on every streaming frame; the
        // zero-dt `fold` refreshes the BVH only.
        self.physics.fold();
    }

    /// World-space line segments (consecutive point pairs) outlining every
    /// collider within `half_extent` of `center` — the collision wireframe
    /// overlay's geometry source. The bool is true when the output was
    /// truncated at the segment cap.
    pub fn debug_wireframe(&self, center: Vec3, half_extent: f32) -> (Vec<Vec3>, bool) {
        self.physics.wireframe_lines(center, half_extent)
    }

    /// What the ray from `origin` along `dir` hits first: mesh path (or
    /// "terrain"), REFR form key, and distance. Debug-UI aim attribution —
    /// turns "stuck on nothing" into a mesh name.
    pub fn debug_ray_hit(&self, origin: Vec3, dir: Vec3, max_dist: f32) -> Option<RayHit> {
        self.physics.ray_attribution(origin, dir, max_dist)
    }

    /// How far the ray from `origin` along `dir` runs within `max_dist` before it meets the static
    /// world; dynamic bodies and the player are passed through.
    pub fn static_ray_distance(&self, origin: Vec3, dir: Vec3, max_dist: f32) -> Option<f32> {
        self.physics.static_ray_distance(origin, dir, max_dist)
    }

    /// The centre of the world bounds of the colliders of the reference `ref_id`, `None` when it
    /// has none.
    #[cfg(test)]
    pub(crate) fn ref_collider_centre(&self, ref_id: &str) -> Option<Vec3> {
        self.physics
            .ref_bounds(ref_id)
            .map(|bounds| bounds.center())
    }

    /// Where the tracked body of `entity` is, `None` without one.
    #[cfg(test)]
    pub(crate) fn body_translation(&self, entity: EntityId) -> Option<Vec3> {
        self.physics
            .body_summary(entity)
            .map(|(_, translation)| translation)
    }

    /// Whether the player's eye sees the centre of the reference `ref_key` (see
    /// `PhysicsContext::sees_reference`); `None` without an eye or without a loaded collider of
    /// the reference.
    pub fn player_sees_reference(&self, ref_key: &str) -> Option<bool> {
        self.physics.sees_reference(self.player_eye()?, ref_key)
    }

    /// The first-person eye heights the player was built with.
    pub fn eye_heights(&self) -> EyeHeights {
        self.player.eye_heights()
    }

    /// What the player aims at: the exact ray, or the ball swept along it for items and activators
    /// (see `PhysicsContext::pick_attribution`). `classify` tells items from activators and solids.
    pub fn pick_hit(&self, aim: PickRay, classify: impl Fn(&str) -> PickClass) -> Option<RayHit> {
        self.physics.pick_attribution(aim, classify)
    }

    /// The first surface straight below `origin` within `max_dist`.
    pub fn ground_point_below(&self, origin: Vec3, max_dist: f32) -> Option<Vec3> {
        let hit = self.debug_ray_hit(origin, Vec3::NEG_Y, max_dist)?;
        Some(origin - Vec3::Y * hit.dist)
    }
}

fn apply_collider_work(physics: &mut physics::PhysicsContext, work: Deferred<CellPayload>) {
    match work {
        Deferred::AddCell {
            grid,
            payload:
                CellPayload {
                    batch,
                    baked,
                    skip,
                    added,
                },
        } => {
            let _span = tracing::trace_span!("sim_add_cell", gx = grid.0, gy = grid.1).entered();
            physics.add_cell_skipping(grid, &batch, baked.as_ref(), &skip);
            for objects in &added {
                add_objects_reporting(physics, grid, &objects.batch, objects.baked.as_ref(), &skip);
            }
        }
        Deferred::AddObjects {
            grid,
            payload: CellPayload {
                batch, baked, skip, ..
            },
        } => {
            let _span = tracing::trace_span!("sim_add_objects", gx = grid.0, gy = grid.1).entered();
            add_objects_reporting(physics, grid, &batch, baked.as_ref(), &skip);
        }
        Deferred::PhysicsCenter { grid, radius } => {
            let _span = tracing::trace_span!("sim_set_physics_center").entered();
            physics.set_physics_center(grid, radius);
        }
        Deferred::RemoveRef { grid, ref_key } => {
            if !physics.remove_ref_colliders(grid, &ref_key) {
                tracing::debug!(
                    "sim: {ref_key} has no body or collider in cell {grid:?} to remove"
                );
            }
        }
    }
}

/// A drop into a cell that has no colliders yields a drawn item without a body: reported, not fatal.
fn add_objects_reporting(
    physics: &mut physics::PhysicsContext,
    grid: CellGrid,
    batch: &collision::CellColliderBatch,
    baked: Option<&bake::BakedCellColliders>,
    skip: &HashSet<EntityId>,
) {
    if let Err(error) = physics.add_objects(grid, batch, baked, skip) {
        tracing::warn!("sim: dropped item has no body: {error}");
        return;
    }
    trace_dropped_bodies(physics, batch);
}

fn trace_dropped_bodies(physics: &physics::PhysicsContext, batch: &collision::CellColliderBatch) {
    if !tracing::enabled!(target: drop_body_log::DROP_BODY_TRACE_TARGET, tracing::Level::TRACE) {
        return;
    }
    let ref_keys = batch
        .objects
        .iter()
        .flat_map(|group| &group.placements)
        .filter_map(|placement| placement.ref_key.as_deref());
    for ref_key in ref_keys {
        let line = match physics.body_summary(refr_entity_id(ref_key)) {
            Some((colliders, position)) => {
                drop_body_log::dropped_body_line(ref_key, colliders, position)
            }
            None => drop_body_log::dropped_without_body_line(ref_key),
        };
        tracing::trace!(target: drop_body_log::DROP_BODY_TRACE_TARGET, "{line}");
    }
}

#[cfg(test)]
mod carry_tests;
#[cfg(test)]
mod furniture_collision_tests;
#[cfg(test)]
mod furniture_sweep_tests;
#[cfg(test)]
mod interior_spawn_real_install_tests;
#[cfg(test)]
mod mover_scene_ragdoll_legacy_tests;
#[cfg(test)]
mod npc_solid_tests;
#[cfg(test)]
mod physics_diagnostics_tests;
#[cfg(test)]
mod plain_hinge_real_install_tests;
#[cfg(test)]
mod platform_carry_tests;
#[cfg(test)]
pub(crate) mod primitive_collision_real_install_tests;
#[cfg(test)]
mod spawn_real_install_tests;
#[cfg(test)]
pub(crate) mod test_world;

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    reason = "fixture values are exactly representable in f32"
)]
mod tests {
    use glam::Vec2;

    use super::*;

    #[test]
    fn entity_ids_are_the_fnv1a_64_hash_of_the_form_key() {
        // Reference vectors of FNV-1a 64: the empty string is the offset basis, "a" is 0xaf63dc4c8601ec8c.
        assert_eq!(refr_entity_id("a"), EntityId(0xaf63_dc4c_8601_ec8c));
        assert_eq!(refr_entity_id(""), EntityId(0xcbf2_9ce4_8422_2325));
    }

    #[test]
    fn entity_ids_differ_per_form_key_and_never_hit_the_reserved_values() {
        let keys = [
            "001ED5:Fallout4.esm",
            "001ED6:Fallout4.esm",
            "001ED5:DLCRobot.esm",
        ];
        let ids: Vec<EntityId> = keys.iter().map(|k| refr_entity_id(k)).collect();
        assert_ne!(ids[0], ids[1]);
        assert_ne!(ids[0], ids[2]);
        assert!(ids.iter().all(|id| id.0 >= 2 && *id != PLAYER_ENTITY));
    }

    #[test]
    fn world_to_grid_floors_towards_negative_infinity() {
        assert_eq!(world_to_grid(Vec3::new(0.0, 5.0, 0.0)), (0, 0));
        assert_eq!(
            world_to_grid(Vec3::new(
                CELL_SIZE_WORLD - 0.1,
                0.0,
                -(CELL_SIZE_WORLD - 0.1)
            )),
            (0, 0)
        );
        assert_eq!(
            world_to_grid(Vec3::new(CELL_SIZE_WORLD, 0.0, -CELL_SIZE_WORLD)),
            (1, 1)
        );
        assert_eq!(world_to_grid(Vec3::new(-0.1, 0.0, 0.0)), (-1, 0));
    }

    #[test]
    fn engine_minus_z_is_the_positive_grid_y_axis() {
        assert_eq!(world_to_grid(Vec3::new(0.0, 0.0, 10.0)).1, -1);
        assert_eq!(world_to_grid(Vec3::new(0.0, 0.0, -10.0)).1, 0);
    }

    #[test]
    fn the_player_velocity_is_engine_space_with_the_vertical_speed_in_y() {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        sim.player.horizontal_vel = Vec2::new(1.5, -2.0);
        sim.player.footing.vertical_vel = 3.0;
        assert_eq!(sim.player_velocity(), Vec3::new(1.5, 3.0, -2.0));
    }

    #[test]
    fn graph_events_are_drained_once_in_the_order_they_were_sent() {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        let event = |reference: &str, name: &str| GraphEvent {
            reference: reference.to_owned(),
            name: name.to_owned(),
        };
        sim.send_graph_event(event("075039:Fallout4.esm", "Off"));
        sim.send_graph_event(event("04A011:Fallout4.esm", "standStart"));

        assert_eq!(
            sim.drain_graph_events(),
            [
                event("075039:Fallout4.esm", "Off"),
                event("04A011:Fallout4.esm", "standStart")
            ]
        );
        assert_eq!(sim.drain_graph_events(), []);
    }

    #[test]
    fn one_fixed_step_of_time_runs_exactly_one_step() {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        sim.tick(FIXED_DT);
        assert_eq!(sim.stats().steps_last_tick, 1);
    }

    #[test]
    fn partial_steps_accumulate_across_ticks() {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        sim.tick(FIXED_DT * 0.6);
        assert_eq!(sim.stats().steps_last_tick, 0);
        sim.tick(FIXED_DT * 0.6);
        assert_eq!(sim.stats().steps_last_tick, 1);
    }

    #[test]
    fn a_long_frame_is_clamped_to_the_substep_cap() {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        sim.tick(10.0);
        assert_eq!(sim.stats().steps_last_tick, MAX_SUBSTEPS_PER_TICK);
        sim.tick(0.0);
        assert_eq!(
            sim.stats().steps_last_tick,
            0,
            "the dropped time is not caught up later"
        );
    }

    #[test]
    fn negative_frame_time_runs_no_steps() {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        sim.tick(-1.0);
        assert_eq!(sim.stats().steps_last_tick, 0);
    }

    fn pipboy(sim: &mut SimWorld, action: pipboy::PipBoyAction) {
        sim.apply(SimCommand::PipBoy(action));
    }

    /// Without an animated player there is no raise to wait for: the Pip-Boy pauses the world as
    /// soon as it opens. The animated player's timing is tested in `player_anim`.
    #[test]
    fn without_an_animated_player_no_steps_run_while_the_pipboy_is_open() {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        pipboy(&mut sim, pipboy::PipBoyAction::Open);
        sim.tick(FIXED_DT * 3.0);
        assert_eq!(sim.stats().steps_last_tick, 0);
    }

    #[test]
    fn without_an_animated_player_closing_the_pipboy_resumes_stepping_without_a_catch_up_burst() {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        pipboy(&mut sim, pipboy::PipBoyAction::Open);
        sim.tick(5.0);
        pipboy(&mut sim, pipboy::PipBoyAction::Close);
        sim.tick(FIXED_DT);
        assert_eq!(sim.stats().steps_last_tick, 1);
    }

    #[test]
    fn the_player_acts_on_no_movement_once_the_pipboy_opened_but_keeps_the_heading() {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        sim.apply(SimCommand::SetPlayerInput(PlayerInput {
            move_dir: Vec2::Y,
            jump: true,
            sprint: true,
            yaw: 1.5,
            ..PlayerInput::default()
        }));
        pipboy(&mut sim, pipboy::PipBoyAction::Open);
        let walking = sim.walking_input();
        assert_eq!(walking.move_dir, Vec2::ZERO);
        assert!(!walking.jump && !walking.sprint);
        assert_eq!(walking.yaw, 1.5, "the camera heading is kept");
    }

    #[test]
    fn a_rejected_pipboy_action_is_recorded_on_the_snapshot_model() {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        pipboy(&mut sim, pipboy::PipBoyAction::UseFirstStimpak);
        assert_eq!(
            sim.pipboy_snapshot().model.last_rejection,
            Some(pipboy::PipBoyActionError::NoneLeft)
        );
    }

    #[test]
    fn the_snapshot_reports_full_vitals_the_heading_and_no_position_before_spawn() {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        sim.apply(SimCommand::SetPlayerInput(PlayerInput {
            yaw: 0.75,
            ..PlayerInput::default()
        }));
        let vitals = sim.pipboy_snapshot().vitals;
        assert!(vitals.position.is_none());
        assert_eq!(vitals.hp, vitals.hp_max);
        assert_eq!(vitals.ap, vitals.ap_max);
        assert_eq!(vitals.heading_yaw, 0.75);
    }

    fn sim_with_stimpaks(heal: f32, count: u32) -> SimWorld {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        let mut model = pipboy::PipBoyModel::new(Arc::default());
        model.inventory.insert(inventory::InventoryItem {
            id: inventory::ItemId(0),
            form_key: Some(pipboy::actions::STIMPAK_FORM_KEY.to_owned()),
            name: "Stimpak".to_owned(),
            category: inventory::InventoryCategory::Aid,
            count,
            weight: 0.5,
            value: 48,
            equipped: false,
            favourite: None,
            legendary: false,
            details: inventory::ItemDetails::Aid(vec![inventory::AidEffect {
                description: format!("Restores {heal} hit points"),
                restores_hp: heal,
                duration_seconds: None,
            }]),
        });
        sim.pipboy = model;
        sim
    }

    #[test]
    fn using_a_healing_item_restores_the_wounded_players_hit_points() {
        let mut sim = sim_with_stimpaks(40.0, 2);
        let hp_max = sim.player.health().1;
        sim.player.set_health(hp_max - 100.0);
        pipboy(&mut sim, pipboy::PipBoyAction::UseFirstStimpak);
        assert_eq!(sim.pipboy_snapshot().vitals.hp, hp_max - 60.0);
        assert_eq!(sim.pipboy.inventory.items[0].count, 1);
    }

    #[test]
    fn healing_items_never_push_hit_points_past_the_maximum() {
        let mut sim = sim_with_stimpaks(60.0, 1);
        let hp_max = sim.player.health().1;
        sim.player.set_health(hp_max - 25.0);
        pipboy(&mut sim, pipboy::PipBoyAction::UseFirstStimpak);
        assert_eq!(sim.pipboy_snapshot().vitals.hp, hp_max);
        assert_eq!(sim.pipboy.inventory.items, []);
    }

    #[test]
    fn a_rejected_use_heals_nothing() {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        let hp_max = sim.player.health().1;
        sim.player.set_health(hp_max - 50.0);
        pipboy(&mut sim, pipboy::PipBoyAction::UseFirstStimpak);
        assert_eq!(sim.pipboy_snapshot().vitals.hp, hp_max - 50.0);
    }

    #[test]
    fn player_input_sent_while_the_pipboy_is_open_keeps_the_heading_but_not_the_movement() {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        pipboy(&mut sim, pipboy::PipBoyAction::Open);
        sim.apply(SimCommand::SetPlayerInput(PlayerInput {
            move_dir: Vec2::Y,
            jump: true,
            sprint: true,
            yaw: 2.0,
            ..PlayerInput::default()
        }));
        let walking = sim.walking_input();
        assert_eq!(walking.move_dir, Vec2::ZERO);
        assert!(!walking.jump && !walking.sprint);
        assert_eq!(walking.yaw, 2.0);
    }

    #[test]
    fn player_input_is_applied_again_once_the_pipboy_closed() {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        pipboy(&mut sim, pipboy::PipBoyAction::Open);
        pipboy(&mut sim, pipboy::PipBoyAction::Close);
        sim.apply(SimCommand::SetPlayerInput(PlayerInput {
            move_dir: Vec2::Y,
            ..PlayerInput::default()
        }));
        assert_eq!(sim.walking_input().move_dir, Vec2::Y);
    }

    #[test]
    fn movement_input_given_before_the_pipboy_opened_is_acted_on_again_once_it_closed() {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        sim.apply(SimCommand::SetPlayerInput(PlayerInput {
            move_dir: Vec2::Y,
            ..PlayerInput::default()
        }));
        pipboy(&mut sim, pipboy::PipBoyAction::Open);
        assert_eq!(sim.walking_input().move_dir, Vec2::ZERO);
        pipboy(&mut sim, pipboy::PipBoyAction::Close);
        assert_eq!(sim.walking_input().move_dir, Vec2::Y);
    }

    mod collider_queue {
        use super::*;
        use crate::sim::collision::{CellColliderBatch, PartShape};
        use crate::sim::physics::test_support::{
            bake, box_shape, ground_batch, object_group, placement,
        };

        const SPAWN_AT: Vec3 = Vec3::new(200.0, 3.0, -100.0);
        const SPAWN_GRID: CellGrid = (0, 0);

        fn add_ground(sim: &mut SimWorld, grid: CellGrid) {
            sim.apply(SimCommand::AddCellColliders {
                grid,
                batch: Arc::new(ground_batch()),
                baked: None,
            });
        }

        fn held_sim() -> SimWorld {
            let mut sim = SimWorld::new(
                PlayerMovement::default(),
                EyeHeights::default(),
                WorldClock::fixture(),
            );
            sim.set_fold_hold(true);
            sim
        }

        fn inserted_cells(sim: &SimWorld) -> usize {
            sim.stats().cells_with_colliders
        }

        #[test]
        fn without_a_hold_and_with_an_empty_queue_an_add_is_inserted_at_once() {
            let mut sim = SimWorld::new(
                PlayerMovement::default(),
                EyeHeights::default(),
                WorldClock::fixture(),
            );
            add_ground(&mut sim, SPAWN_GRID);
            assert_eq!(inserted_cells(&sim), 1);
            assert!(!sim.has_pending_colliders());
        }

        #[test]
        fn while_held_an_add_is_queued_until_drained() {
            let mut sim = held_sim();
            add_ground(&mut sim, SPAWN_GRID);
            assert!(sim.has_pending_colliders());
            assert_eq!(inserted_cells(&sim), 0);
            sim.drain_pending_colliders(COLLIDER_APPLY_BUDGET);
            assert_eq!(inserted_cells(&sim), 1);
            assert!(!sim.has_pending_colliders());
        }

        #[test]
        fn a_drain_inserts_at_least_one_cell_per_call_in_queue_order() {
            let mut sim = held_sim();
            for grid in [(0, 0), (1, 0), (2, 0)] {
                add_ground(&mut sim, grid);
            }
            sim.drain_pending_colliders(Duration::ZERO);
            assert_eq!(inserted_cells(&sim), 1);
            assert!(sim.physics.spawn_ready((0, 0)) && !sim.physics.spawn_ready((1, 0)));
            sim.drain_pending_colliders(Duration::ZERO);
            assert!(sim.physics.spawn_ready((1, 0)) && !sim.physics.spawn_ready((2, 0)));
            sim.drain_pending_colliders(Duration::MAX);
            assert_eq!(inserted_cells(&sim), 3);
            assert!(!sim.has_pending_colliders());
        }

        #[test]
        fn removing_a_queued_cell_cancels_its_insert() {
            let mut sim = held_sim();
            add_ground(&mut sim, (0, 0));
            add_ground(&mut sim, (1, 0));
            sim.apply(SimCommand::RemoveCellColliders { grid: (0, 0) });
            sim.drain_pending_colliders(Duration::MAX);
            assert!(!sim.physics.spawn_ready((0, 0)));
            assert!(sim.physics.spawn_ready((1, 0)));
        }

        #[test]
        fn removing_a_resident_cell_still_removes_it_while_held() {
            let mut sim = SimWorld::new(
                PlayerMovement::default(),
                EyeHeights::default(),
                WorldClock::fixture(),
            );
            add_ground(&mut sim, (0, 0));
            sim.set_fold_hold(true);
            sim.apply(SimCommand::RemoveCellColliders { grid: (0, 0) });
            assert_eq!(inserted_cells(&sim), 0);
        }

        #[test]
        fn an_add_never_overtakes_work_still_queued_after_the_hold_is_released() {
            let mut sim = held_sim();
            add_ground(&mut sim, (0, 0));
            add_ground(&mut sim, (1, 0));
            sim.drain_pending_colliders(Duration::ZERO);
            sim.set_fold_hold(false);
            add_ground(&mut sim, (2, 0));
            assert_eq!(
                inserted_cells(&sim),
                1,
                "the new add waits behind the queued one"
            );
            sim.drain_pending_colliders(Duration::MAX);
            assert_eq!(inserted_cells(&sim), 3);
        }

        #[test]
        fn a_physics_centre_move_runs_after_the_adds_queued_before_it() {
            let mut batch: CellColliderBatch = ground_batch();
            batch.objects.push(object_group(
                "meshes\\crate.glb",
                vec![placement(
                    "0A0000:Fallout4.esm",
                    Vec3::new(200.0, 1.0, -100.0),
                )],
                true,
                Some(10.0),
            ));
            let shapes: Vec<(&str, Vec<PartShape>)> =
                vec![("meshes\\crate.glb", vec![box_shape(0.5)])];
            let baked = bake(&batch, &shapes);
            let mut sim = held_sim();
            sim.apply(SimCommand::AddCellColliders {
                grid: (0, 0),
                batch: Arc::new(batch),
                baked: Some(baked),
            });
            sim.apply(SimCommand::SetPhysicsCenter {
                grid: (0, 0),
                radius: 2,
            });
            assert_eq!(sim.stats().active_dynamic, 0);
            sim.drain_pending_colliders(Duration::MAX);
            assert_eq!(sim.stats().dyn_total, 1);
            assert_eq!(
                sim.stats().active_dynamic,
                1,
                "the centre reconcile saw the body its add created"
            );
        }

        #[test]
        fn a_hold_stops_the_fixed_steps_and_release_resumes_them() {
            let mut sim = held_sim();
            sim.tick(FIXED_DT);
            assert_eq!(sim.stats().steps_last_tick, 0);
            sim.set_fold_hold(false);
            sim.tick(FIXED_DT);
            assert_eq!(sim.stats().steps_last_tick, 1);
        }

        #[test]
        fn time_that_passes_during_a_hold_is_not_caught_up_after_release() {
            let mut sim = held_sim();
            sim.tick(1.0);
            sim.set_fold_hold(false);
            sim.tick(0.0);
            assert_eq!(sim.stats().steps_last_tick, 0);
        }

        #[test]
        fn a_held_tick_leaves_the_sub_step_remainder_untouched() {
            let mut sim = SimWorld::new(
                PlayerMovement::default(),
                EyeHeights::default(),
                WorldClock::fixture(),
            );
            sim.tick(FIXED_DT * 0.5);
            let before = sim.interp_alpha();
            assert!((before - 0.5).abs() < 1e-4, "{before}");
            sim.set_fold_hold(true);
            sim.tick(FIXED_DT * 3.0);
            sim.set_fold_hold(false);
            assert_eq!(sim.interp_alpha(), before);
            sim.tick(FIXED_DT * 0.5);
            assert_eq!(
                sim.stats().steps_last_tick,
                1,
                "the remainder completes a step"
            );
        }

        #[test]
        fn discarding_drops_queued_adds_and_centre_moves_of_the_world_being_left() {
            let mut sim = held_sim();
            add_ground(&mut sim, (0, 0));
            sim.apply(SimCommand::SetPhysicsCenter {
                grid: (0, 0),
                radius: 2,
            });
            sim.discard_pending_colliders();
            assert!(!sim.has_pending_colliders());
            sim.drain_pending_colliders(Duration::MAX);
            assert_eq!(inserted_cells(&sim), 0);
        }

        #[test]
        fn after_a_discard_and_a_release_adds_are_inserted_at_once_again() {
            let mut sim = held_sim();
            add_ground(&mut sim, (0, 0));
            sim.discard_pending_colliders();
            sim.set_fold_hold(false);
            add_ground(&mut sim, (7, 7));
            assert_eq!(inserted_cells(&sim), 1);
            assert!(!sim.has_pending_colliders());
        }

        #[test]
        fn a_hold_defers_the_broad_phase_fold_to_the_first_tick_after_release() {
            let mut sim = held_sim();
            add_ground(&mut sim, SPAWN_GRID);
            sim.drain_pending_colliders(Duration::MAX);
            let before = sim.collider_generation();
            sim.tick(FIXED_DT);
            sim.flush_colliders();
            assert_eq!(
                sim.collider_generation(),
                before,
                "nothing folded while held"
            );
            sim.set_fold_hold(false);
            sim.tick(FIXED_DT);
            assert_ne!(
                sim.collider_generation(),
                before,
                "release folds in one pass"
            );
        }

        #[test]
        fn the_player_spawns_only_after_the_hold_is_released_and_the_collision_is_installed() {
            let mut sim = held_sim();
            sim.apply(SimCommand::SpawnPlayer { pos: SPAWN_AT });
            add_ground(&mut sim, SPAWN_GRID);
            sim.drain_pending_colliders(Duration::MAX);
            for _ in 0..5 {
                sim.tick(FIXED_DT);
            }
            assert!(
                !sim.player_debug().spawned,
                "held: collision installed but no step"
            );
            assert!(sim.player_eye().is_none());
            sim.set_fold_hold(false);
            sim.tick(FIXED_DT);
            sim.tick(FIXED_DT);
            let player = sim.player_debug();
            assert!(player.spawned && player.grounded);
            assert!(player.pos.y > 0.0, "stands on the ground: {}", player.pos.y);
        }

        #[test]
        fn a_release_with_collision_still_queued_keeps_the_player_waiting_instead_of_falling() {
            let mut sim = held_sim();
            sim.apply(SimCommand::SpawnPlayer { pos: SPAWN_AT });
            add_ground(&mut sim, SPAWN_GRID);
            sim.set_fold_hold(false);
            for _ in 0..5 {
                sim.tick(FIXED_DT);
            }
            let waiting = sim.player_debug();
            assert!(!waiting.spawned && waiting.waiting_for_ground);
            sim.drain_pending_colliders(Duration::MAX);
            sim.tick(FIXED_DT);
            sim.tick(FIXED_DT);
            assert!(sim.player_debug().spawned);
        }
    }

    #[test]
    fn there_is_no_eye_and_no_hud_before_the_player_spawns() {
        let sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        assert!(sim.player_eye().is_none());
        let hud = sim.hud_snapshot();
        assert!(!hud.visible);
        assert_eq!(hud.crosshair, CrosshairState::Hidden);
    }

    #[test]
    fn the_compass_faces_where_the_camera_looks() {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        for (yaw, heading) in [
            (-std::f32::consts::FRAC_PI_2, 0.0),
            (0.0, 90.0),
            (std::f32::consts::PI, 270.0),
        ] {
            sim.apply(SimCommand::SetPlayerInput(PlayerInput {
                yaw,
                ..PlayerInput::default()
            }));
            let read = sim.hud_snapshot().compass.heading_deg;
            assert!((read - heading).abs() < 1e-3, "yaw {yaw}: {read}");
        }
    }

    #[test]
    fn a_view_only_input_turns_the_compass_and_not_the_player() {
        const YAW: f32 = 0.75;
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        sim.apply(SimCommand::SetPlayerInput(PlayerInput::looking(YAW, 0.3)));
        let heading = crate::bethesda_space::exact_compass_heading_degrees(YAW);
        assert!((sim.hud_snapshot().compass.heading_deg - heading).abs() < 1e-3);
        assert_ne!(heading, 90.0, "the default yaw would pass as well");
        assert_eq!(sim.pipboy_snapshot().vitals.heading_yaw, YAW);
        assert_eq!(sim.input.pitch, 0.3);
        assert_eq!(sim.input.move_dir, Vec2::ZERO);
        assert!(!sim.input.jump && !sim.input.sprint && !sim.input.crouch);
        assert_eq!(sim.input.spin, 0);
    }

    mod world_clock_commands {
        use super::*;
        use commands::ClockEdit;

        fn edit(sim: &mut SimWorld, edit: ClockEdit) {
            sim.apply(SimCommand::SetWorldClock(edit));
        }

        fn frame(sim: &mut SimWorld, in_game: bool, dt: f32) {
            let world_dt = sim.world_dt(dt);
            sim.advance_world_clock(ClockFrame { in_game, world_dt });
        }

        /// Whole quarter-second in-game frames, as exact in f32 as the step itself.
        fn run_seconds(sim: &mut SimWorld, seconds: f32) {
            for _ in 0..(seconds / 0.25) as u32 {
                frame(sim, true, 0.25);
            }
        }

        fn minutes_advanced_by(sim: &mut SimWorld, step: impl FnOnce(&mut SimWorld)) -> f64 {
            let before = sim.world_clock().minute_of_day();
            step(sim);
            sim.world_clock().minute_of_day() - before
        }

        #[test]
        fn one_in_game_frame_advances_the_clock_exactly_once() {
            let mut sim = SimWorld::new(
                PlayerMovement::default(),
                EyeHeights::default(),
                WorldClock::fixture(),
            );
            let advanced = minutes_advanced_by(&mut sim, |sim| frame(sim, true, 0.15));
            assert!((advanced - 0.15 * 20.0 / 60.0).abs() < 1e-6, "{advanced}");
        }

        #[test]
        fn a_five_second_hitch_advances_a_quarter_second_of_game_time_at_scale_20() {
            let mut sim = SimWorld::new(
                PlayerMovement::default(),
                EyeHeights::default(),
                WorldClock::fixture(),
            );
            let advanced = minutes_advanced_by(&mut sim, |sim| frame(sim, true, 5.0));
            let quarter_second = 0.25 * 20.0 / 60.0;
            assert!((advanced - quarter_second).abs() < 1e-6, "{advanced}");
            assert!(advanced < 5.0 * 20.0 / 60.0 / 10.0);
        }

        #[test]
        fn outside_gameplay_the_clock_stands_still() {
            let mut sim = SimWorld::new(
                PlayerMovement::default(),
                EyeHeights::default(),
                WorldClock::fixture(),
            );
            assert_eq!(
                minutes_advanced_by(&mut sim, |sim| frame(sim, false, 0.1)),
                0.0
            );
        }

        #[test]
        fn a_held_load_stops_the_clock_until_released() {
            let mut sim = SimWorld::new(
                PlayerMovement::default(),
                EyeHeights::default(),
                WorldClock::fixture(),
            );
            sim.set_fold_hold(true);
            assert_eq!(
                minutes_advanced_by(&mut sim, |sim| frame(sim, true, 0.1)),
                0.0
            );
            sim.set_fold_hold(false);
            assert!(minutes_advanced_by(&mut sim, |sim| frame(sim, true, 0.1)) > 0.0);
        }

        #[test]
        fn without_an_animated_player_an_open_pipboy_stops_the_clock_and_the_world_time() {
            let mut sim = SimWorld::new(
                PlayerMovement::default(),
                EyeHeights::default(),
                WorldClock::fixture(),
            );
            pipboy(&mut sim, pipboy::PipBoyAction::Open);
            assert_eq!(sim.world_dt(0.1), 0.0);
            assert_eq!(
                minutes_advanced_by(&mut sim, |sim| frame(sim, true, 0.1)),
                0.0
            );
            pipboy(&mut sim, pipboy::PipBoyAction::Close);
            assert_eq!(sim.world_dt(0.1), 0.1);
            assert!(minutes_advanced_by(&mut sim, |sim| frame(sim, true, 0.1)) > 0.0);
        }

        #[test]
        fn a_negative_or_nan_frame_time_does_not_move_the_clock() {
            let mut sim = SimWorld::new(
                PlayerMovement::default(),
                EyeHeights::default(),
                WorldClock::fixture(),
            );
            for dt in [-1.0, f32::NAN] {
                assert_eq!(
                    minutes_advanced_by(&mut sim, |sim| frame(sim, true, dt)),
                    0.0
                );
            }
        }

        #[test]
        fn setting_the_hour_moves_the_clock_the_pipboy_shows() {
            let mut sim = SimWorld::new(
                PlayerMovement::default(),
                EyeHeights::default(),
                WorldClock::fixture(),
            );
            edit(&mut sim, ClockEdit::SetHour(3.5));
            assert_eq!(sim.world_clock().hour(), 3.5);
            assert_eq!(sim.pipboy_snapshot().clock.minute_of_day, 3 * 60 + 30);
        }

        #[test]
        fn an_invalid_hour_is_rejected_and_the_clock_stays() {
            let mut sim = SimWorld::new(
                PlayerMovement::default(),
                EyeHeights::default(),
                WorldClock::fixture(),
            );
            let before = sim.world_clock().clone();
            edit(&mut sim, ClockEdit::SetHour(f32::NAN));
            edit(&mut sim, ClockEdit::SetHour(30.0));
            assert_eq!(*sim.world_clock(), before);
        }

        #[test]
        fn pausing_stops_the_advance_and_resuming_restarts_it() {
            let mut sim = SimWorld::new(
                PlayerMovement::default(),
                EyeHeights::default(),
                WorldClock::fixture(),
            );
            let start = sim.world_clock().minute_of_day();
            edit(&mut sim, ClockEdit::SetPaused(true));
            run_seconds(&mut sim, 60.0);
            assert_eq!(sim.world_clock().minute_of_day(), start);
            edit(&mut sim, ClockEdit::SetPaused(false));
            run_seconds(&mut sim, 60.0);
            assert!((sim.world_clock().minute_of_day() - (start + 20.0)).abs() < 1e-6);
        }

        #[test]
        fn a_time_scale_edit_changes_the_rate_and_an_invalid_one_keeps_it() {
            let mut sim = SimWorld::new(
                PlayerMovement::default(),
                EyeHeights::default(),
                WorldClock::fixture(),
            );
            let start = sim.world_clock().minute_of_day();
            edit(&mut sim, ClockEdit::SetTimeScale(60.0));
            edit(&mut sim, ClockEdit::SetTimeScale(-1.0));
            run_seconds(&mut sim, 60.0);
            assert_eq!(sim.world_clock().minute_of_day(), start + 60.0);
        }

        #[test]
        fn the_sim_runs_the_clock_it_was_given() {
            let clock = world_clock::WorldClock::new(world_clock::ClockStart {
                hour: 6.0,
                ..world_clock::ClockStart::fixture()
            })
            .unwrap();
            let sim = SimWorld::new(PlayerMovement::default(), EyeHeights::default(), clock);
            assert_eq!(sim.world_clock().hour(), 6.0);
        }
    }

    mod weather_cycle {
        use super::*;
        use crate::sim::weather::test_support::{A, B, busy_climate, calm, stormy, table};
        use crate::weather::WeatherId;
        use commands::{ClockEdit, WeatherEdit};

        /// Two calm weathers in a climate without volatility that always rolls the second: the
        /// first roll comes 8 game hours after the start, which is 1440 s at the time scale 20.
        fn calm_climate() -> WeatherRollTable {
            table(0, vec![calm(); 2], &[0, 1])
        }

        /// A single storm that rolls itself again and again.
        fn storm_climate() -> WeatherRollTable {
            table(0, vec![stormy()], &[1])
        }

        fn sim_with(table: WeatherRollTable) -> SimWorld {
            let mut sim = SimWorld::new(
                PlayerMovement::default(),
                EyeHeights::default(),
                WorldClock::fixture(),
            );
            sim.install_weather(table, 7);
            sim
        }

        /// A way to stop time in the sim: frames out of gameplay, or a setup that holds the clock.
        struct Stop {
            name: &'static str,
            in_game: bool,
            setup: fn(&mut SimWorld),
            /// Whether the seconds of world time stop too, and with them the lightning.
            stops_world_time: bool,
        }

        const STOPS: [Stop; 4] = [
            Stop {
                name: "the clock is paused",
                in_game: true,
                setup: |sim| sim.apply(SimCommand::SetWorldClock(ClockEdit::SetPaused(true))),
                stops_world_time: false,
            },
            Stop {
                name: "the Pip-Boy is open",
                in_game: true,
                setup: |sim| sim.apply(SimCommand::PipBoy(pipboy::PipBoyAction::Open)),
                stops_world_time: true,
            },
            Stop {
                name: "a load holds the sim",
                in_game: true,
                setup: |sim| sim.set_fold_hold(true),
                stops_world_time: true,
            },
            Stop {
                name: "the game is not running",
                in_game: false,
                setup: |_| {},
                stops_world_time: true,
            },
        ];

        fn frame(sim: &mut SimWorld, in_game: bool, dt: f32) {
            let world_dt = sim.world_dt(dt);
            sim.advance_world_clock(ClockFrame { in_game, world_dt });
        }

        /// Whole quarter-second frames, as exact in f32 as the step itself.
        fn run_seconds(sim: &mut SimWorld, in_game: bool, seconds: f32) {
            for _ in 0..(seconds / 0.25) as u32 {
                frame(sim, in_game, 0.25);
            }
        }

        fn edit(sim: &mut SimWorld, edit: WeatherEdit) {
            sim.apply(SimCommand::SetWeather(edit));
        }

        fn hours_to_next_roll(sim: &SimWorld) -> f32 {
            sim.weather_snapshot().unwrap().hours_to_next_roll
        }

        fn strikes_in(sim: &mut SimWorld, in_game: bool, seconds: f32) -> usize {
            let mut strikes = 0;
            for _ in 0..(seconds / 0.25) as u32 {
                frame(sim, in_game, 0.25);
                strikes += sim.weather_snapshot().unwrap().strikes.len();
            }
            strikes
        }

        fn assert_close(actual: f32, expected: f32, tolerance: f32) {
            assert!(
                (actual - expected).abs() < tolerance,
                "{actual} is not {expected}"
            );
        }

        #[test]
        fn a_sim_without_a_climate_has_no_weather_and_ignores_weather_edits() {
            let mut sim = SimWorld::new(
                PlayerMovement::default(),
                EyeHeights::default(),
                WorldClock::fixture(),
            );
            edit(&mut sim, WeatherEdit::Force(B));
            frame(&mut sim, true, 0.25);
            assert!(sim.weather_snapshot().is_none());
        }

        #[test]
        fn an_installed_climate_starts_settled_on_its_initial_weather() {
            let sim = sim_with(calm_climate());
            let weather = sim.weather_snapshot().unwrap();
            assert_eq!((weather.current, weather.previous), (A, None));
            assert_eq!(weather.progress, 1.0);
            assert_eq!(weather.hours_to_next_roll, 8.0);
        }

        #[test]
        fn the_first_roll_counts_from_the_hour_the_climate_was_installed_at() {
            let mut sim = SimWorld::new(
                PlayerMovement::default(),
                EyeHeights::default(),
                WorldClock::fixture(),
            );
            run_seconds(&mut sim, true, 1500.0);
            sim.install_weather(calm_climate(), 7);
            frame(&mut sim, true, 0.0);
            let weather = sim.weather_snapshot().unwrap();
            assert_eq!((weather.current, weather.previous), (A, None));
            assert_eq!(weather.hours_to_next_roll, 8.0);
        }

        #[test]
        fn the_weather_rolls_and_transitions_with_the_game_hours_of_the_clock() {
            let mut sim = sim_with(calm_climate());
            run_seconds(&mut sim, true, 1000.0);
            assert_close(hours_to_next_roll(&sim), 8.0 - 1000.0 * 20.0 / 3600.0, 1e-3);
            run_seconds(&mut sim, true, 500.0);
            let weather = sim.weather_snapshot().unwrap();
            assert_eq!((weather.current, weather.previous), (B, Some(A)));
            let hours_into_transition = 1500.0 * 20.0 / 3600.0 - 8.0;
            assert_close(weather.progress, hours_into_transition, 1e-3);
        }

        #[test]
        fn the_weather_waits_while_the_clock_does() {
            for stop in STOPS {
                let mut sim = sim_with(calm_climate());
                (stop.setup)(&mut sim);
                run_seconds(&mut sim, stop.in_game, 1500.0);
                let weather = sim.weather_snapshot().unwrap();
                assert_eq!(
                    (
                        weather.current,
                        weather.previous,
                        weather.hours_to_next_roll
                    ),
                    (A, None, 8.0),
                    "{}",
                    stop.name
                );
            }
        }

        #[test]
        fn setting_the_hour_back_does_not_rewind_the_weather() {
            let mut sim = sim_with(calm_climate());
            run_seconds(&mut sim, true, 1000.0);
            let before = hours_to_next_roll(&sim);
            sim.apply(SimCommand::SetWorldClock(ClockEdit::SetHour(3.5)));
            frame(&mut sim, true, 0.0);
            assert_eq!(hours_to_next_roll(&sim), before);
            run_seconds(&mut sim, true, 60.0);
            assert_close(
                hours_to_next_roll(&sim),
                before - 60.0 * 20.0 / 3600.0,
                1e-3,
            );
        }

        #[test]
        fn setting_the_hour_ahead_counts_as_time_that_passed() {
            let mut sim = sim_with(calm_climate());
            sim.apply(SimCommand::SetWorldClock(ClockEdit::SetHour(14.0)));
            frame(&mut sim, true, 0.0);
            assert_close(hours_to_next_roll(&sim), 5.0, 1e-4);
        }

        #[test]
        fn weather_edits_reach_the_cycle_and_an_invalid_one_leaves_it_as_it_was() {
            let mut sim = sim_with(calm_climate());
            edit(&mut sim, WeatherEdit::Force(B));
            assert_eq!(sim.weather_snapshot().unwrap().current, B);
            edit(&mut sim, WeatherEdit::Transition(A));
            edit(&mut sim, WeatherEdit::SetProgress(0.5));
            edit(&mut sim, WeatherEdit::SetProgress(2.0));
            edit(&mut sim, WeatherEdit::Force(WeatherId::new(99)));
            let weather = sim.weather_snapshot().unwrap();
            assert_eq!((weather.current, weather.previous), (A, Some(B)));
            assert_eq!(weather.progress, 0.5);
        }

        #[test]
        fn a_strike_lasts_one_frame() {
            let mut sim = sim_with(calm_climate());
            edit(&mut sim, WeatherEdit::TriggerLightning);
            frame(&mut sim, true, 0.25);
            assert_eq!(sim.weather_snapshot().unwrap().strikes.len(), 1);
            frame(&mut sim, true, 0.25);
            assert_eq!(sim.weather_snapshot().unwrap().strikes, []);
        }

        #[test]
        fn frames_outside_gameplay_do_not_repeat_a_strike() {
            let mut sim = sim_with(calm_climate());
            edit(&mut sim, WeatherEdit::TriggerLightning);
            frame(&mut sim, true, 0.25);
            frame(&mut sim, false, 0.25);
            assert_eq!(sim.weather_snapshot().unwrap().strikes, []);
        }

        /// The weathers that the busy climate brings in 1000 s of world time at the time scale
        /// 360, in frames of `dt` seconds, each counted as it comes in.
        fn weathers_in_frames_of(dt: f32) -> Vec<WeatherId> {
            let mut sim = sim_with(busy_climate());
            sim.apply(SimCommand::SetWorldClock(ClockEdit::SetTimeScale(360.0)));
            let mut weathers = vec![sim.weather_snapshot().unwrap().current];
            for _ in 0..(1000.0 / dt) as u32 {
                frame(&mut sim, true, dt);
                let current = sim.weather_snapshot().unwrap().current;
                if weathers.last() != Some(&current) {
                    weathers.push(current);
                }
            }
            weathers
        }

        #[test]
        fn the_weathers_of_a_seed_do_not_depend_on_the_pacing_of_the_frames() {
            let weathers = weathers_in_frames_of(0.25);
            assert!(weathers.len() > 10, "{weathers:?}");
            assert_eq!(weathers_in_frames_of(0.125), weathers);
            assert_eq!(weathers_in_frames_of(0.0625), weathers);
        }

        #[test]
        fn a_storm_strikes_by_the_seconds_of_the_world_whatever_the_time_scale() {
            // The most frequent lightning strikes every 5 s on average: about 200 in 1000 s.
            let mut slow = sim_with(storm_climate());
            let mut fast = sim_with(storm_climate());
            fast.apply(SimCommand::SetWorldClock(ClockEdit::SetTimeScale(
                world_clock::MAX_TIME_SCALE,
            )));
            for strikes in [
                strikes_in(&mut slow, true, 1000.0),
                strikes_in(&mut fast, true, 1000.0),
            ] {
                assert!((150..250).contains(&strikes), "{strikes}");
            }
        }

        #[test]
        fn a_storm_is_quiet_while_the_world_time_stands_still_and_not_while_only_the_clock_does() {
            for stop in STOPS {
                let mut sim = sim_with(storm_climate());
                (stop.setup)(&mut sim);
                let strikes = strikes_in(&mut sim, stop.in_game, 1000.0);
                if stop.stops_world_time {
                    assert_eq!(strikes, 0, "{}", stop.name);
                } else {
                    assert!((150..250).contains(&strikes), "{}: {strikes}", stop.name);
                }
            }
        }
    }
}

#[cfg(test)]
mod static_ray_tests {
    use super::test_world::{crate_prop, prop_box, tick, world_with};
    use super::*;

    #[test]
    fn the_static_ray_meets_static_props_and_passes_dynamic_bodies() {
        let mut sim = world_with(&[
            prop_box("meshes\\wall.glb", Vec3::new(100.0, 1.0, -50.0), Vec3::ONE),
            crate_prop(Vec3::new(120.0, 0.5, -50.0), 2.0),
        ]);
        tick(&mut sim, 1);
        let distance = sim.static_ray_distance(Vec3::new(90.0, 0.5, -50.0), Vec3::X, 20.0);
        assert!(
            distance.is_some_and(|d| (d - 9.0).abs() < 1e-3),
            "{distance:?}"
        );
        assert_eq!(
            sim.static_ray_distance(Vec3::new(110.0, 0.5, -50.0), Vec3::X, 20.0),
            None
        );
        assert!(
            sim.debug_ray_hit(Vec3::new(110.0, 0.5, -50.0), Vec3::X, 20.0)
                .is_some(),
            "the crate stands in the ray"
        );
    }
}

#[cfg(test)]
mod item_pickup_tests {
    use super::inventory::{InventoryCategory, InventoryError};
    use super::inventory::{ItemDefinition, ItemKind};
    use super::pipboy::PipBoyCatalog;
    use super::test_world::{
        SPAWN_AT, pinned_prop, prop_box, prop_entity, spawned_at, tick, world_with,
    };
    use super::*;
    use crate::sim::collision::{CellColliderBatch, ColShape, PartShape};
    use crate::sim::physics::test_support::{
        bake, box_shape, ground_batch, object_group, pinned_group, placement,
    };

    const WIDGET_KEY: &str = "0F3B01:Test.esm";
    const WIDGET_NAME: &str = "Brass Widget";
    const UNLISTED_KEY: &str = "0F3BFF:Test.esm";
    const QUEUED_PATH: &str = "meshes\\queued.glb";

    fn definition() -> ItemDefinition {
        ItemDefinition {
            form_key: WIDGET_KEY.to_owned(),
            kind: ItemKind::Misc,
            editor_id: None,
            name: WIDGET_NAME.to_owned(),
            category: InventoryCategory::Misc,
            weight: 3.5,
            value: 41,
            details: inventory::ItemDetails::Misc,
        }
    }

    fn sim_with_item_on_the_ground() -> SimWorld {
        let mut sim = world_with(&[pinned_prop(SPAWN_AT + Vec3::new(5.0, -2.5, 0.0))]);
        sim.set_pipboy_catalog(
            Arc::new(PipBoyCatalog {
                items: vec![definition()],
                ..PipBoyCatalog::default()
            }),
            pipboy::MarkerDiscoveryStart::All,
        );
        sim
    }

    fn stacks(sim: &SimWorld) -> Vec<(String, u32)> {
        sim.pipboy_snapshot()
            .model
            .inventory
            .items
            .iter()
            .map(|item| (item.name.clone(), item.count))
            .collect()
    }

    fn body_count(sim: &SimWorld) -> usize {
        sim.physics.tracked_body_count()
    }

    #[test]
    fn granted_bottle_caps_raise_the_caps_held_and_never_become_a_stack() {
        let mut sim = sim_with_item_on_the_ground();

        assert_eq!(sim.grant_units(pipboy::CAPS_FORM_KEY, 25), Ok(()));
        assert_eq!(sim.grant_units(pipboy::CAPS_FORM_KEY, 5), Ok(()));

        assert_eq!(sim.pipboy_snapshot().model.caps, 30);
        assert_eq!(stacks(&sim), []);
    }

    #[test]
    fn caps_that_would_overflow_are_refused_and_change_nothing() {
        let mut sim = sim_with_item_on_the_ground();
        sim.grant_units(pipboy::CAPS_FORM_KEY, u32::MAX - 1)
            .unwrap();

        assert_eq!(
            sim.grant_units(pipboy::CAPS_FORM_KEY, 2),
            Err(ItemGrantError::CapsOverflow {
                held: u32::MAX - 1,
                count: 2
            })
        );

        assert_eq!(sim.pipboy_snapshot().model.caps, u32::MAX - 1);
    }

    #[test]
    fn picking_up_adds_the_units_removes_the_body_and_emits_one_added_event() {
        let mut sim = sim_with_item_on_the_ground();
        assert_eq!(body_count(&sim), 1);

        assert_eq!(sim.pick_up_item(prop_entity(0), WIDGET_KEY, 3), Ok(()));

        assert_eq!(stacks(&sim), vec![(WIDGET_NAME.to_owned(), 3)]);
        assert_eq!(body_count(&sim), 0);
        assert_eq!(
            sim.drain_inventory_events(),
            vec![InventoryEvent::Added {
                form_key: WIDGET_KEY.to_owned(),
                count: 3
            }]
        );
        assert_eq!(sim.drain_inventory_events(), []);
    }

    #[test]
    fn picking_up_more_of_the_same_item_merges_into_its_stack() {
        let mut sim = sim_with_item_on_the_ground();
        sim.pick_up_item(prop_entity(0), WIDGET_KEY, 3).unwrap();
        sim.pick_up_item(EntityId(0xDEAD), WIDGET_KEY, 2).unwrap();
        assert_eq!(stacks(&sim), vec![(WIDGET_NAME.to_owned(), 5)]);
        assert_eq!(sim.drain_inventory_events().len(), 2);
    }

    #[test]
    fn picking_up_an_item_without_a_catalog_entry_changes_nothing() {
        let mut sim = sim_with_item_on_the_ground();

        assert_eq!(
            sim.pick_up_item(prop_entity(0), UNLISTED_KEY, 1),
            Err(ItemGrantError::UnknownItem {
                form_key: UNLISTED_KEY.to_owned()
            })
        );

        assert_eq!(stacks(&sim), []);
        assert_eq!(body_count(&sim), 1);
        assert_eq!(sim.drain_inventory_events(), []);
    }

    #[test]
    fn units_the_inventory_refuses_leave_the_body_and_the_events_alone() {
        let mut sim = sim_with_item_on_the_ground();
        sim.pipboy
            .inventory
            .add_units(&definition(), u32::MAX)
            .unwrap();

        let zero = sim.pick_up_item(prop_entity(0), WIDGET_KEY, 0);
        let overflow = sim.pick_up_item(prop_entity(0), WIDGET_KEY, 1);

        assert_eq!(
            zero,
            Err(ItemGrantError::Inventory(InventoryError::ZeroUnits {
                form_key: WIDGET_KEY.to_owned()
            }))
        );
        assert_eq!(
            overflow,
            Err(ItemGrantError::Inventory(InventoryError::CountOverflow {
                form_key: WIDGET_KEY.to_owned(),
                max: u32::MAX
            }))
        );
        assert_eq!(stacks(&sim), vec![(WIDGET_NAME.to_owned(), u32::MAX)]);
        assert_eq!(body_count(&sim), 1);
        assert_eq!(sim.drain_inventory_events(), []);
    }

    #[test]
    fn an_item_without_a_body_still_joins_the_inventory() {
        let mut sim = sim_with_item_on_the_ground();
        assert_eq!(sim.pick_up_item(EntityId(0xBEEF), WIDGET_KEY, 1), Ok(()));
        assert_eq!(stacks(&sim), vec![(WIDGET_NAME.to_owned(), 1)]);
        assert_eq!(body_count(&sim), 1);
        assert_eq!(sim.drain_inventory_events().len(), 1);
    }

    fn pinned_pair(refs: [&str; 2]) -> CellColliderBatch {
        let mut batch = ground_batch();
        batch.objects.push(pinned_group(
            QUEUED_PATH,
            refs.iter()
                .zip([50.0, 90.0])
                .map(|(key, x)| placement(key, Vec3::new(x, 0.5, -50.0)))
                .collect(),
        ));
        batch
    }

    fn plain_cell() -> CellColliderBatch {
        let mut batch = CellColliderBatch::default();
        batch.objects.push(object_group(
            QUEUED_PATH,
            vec![placement("0F3C09:Test.esm", Vec3::new(500.0, 0.5, -50.0))],
            false,
            None,
        ));
        batch
    }

    #[test]
    fn a_skipping_registration_split_from_the_next_command_by_the_budget_never_shows_the_body() {
        let picked = "0F3C01:Test.esm";
        let kept = "0F3C02:Test.esm";
        let batch = pinned_pair([picked, kept]);
        let shapes = [(QUEUED_PATH, vec![box_shape(0.5)])];
        let baked = bake(&batch, &shapes);
        let neighbour = plain_cell();
        let neighbour_baked = bake(&neighbour, &shapes);

        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        sim.set_fold_hold(true);
        sim.apply(SimCommand::AddCellCollidersSkipping {
            grid: (0, 0),
            batch: Arc::new(batch),
            baked: Some(baked),
            skip: Arc::new(HashSet::from([refr_entity_id(picked)])),
            added: Vec::new(),
        });
        sim.apply(SimCommand::AddCellColliders {
            grid: (1, 0),
            batch: Arc::new(neighbour),
            baked: Some(neighbour_baked),
        });
        assert_eq!(body_count(&sim), 0);

        sim.drain_pending_colliders(Duration::ZERO);
        assert!(sim.has_pending_colliders(), "the second command waits");
        sim.set_fold_hold(false);
        sim.tick(FIXED_DT);

        assert_eq!(body_count(&sim), 1);
        assert!(!sim.physics.is_grabbable(refr_entity_id(picked)));
        assert!(sim.physics.remove_ref(refr_entity_id(picked)).is_none());
        sim.drain_pending_colliders(Duration::ZERO);
        assert!(!sim.has_pending_colliders());
        assert_eq!(body_count(&sim), 1);
        assert!(sim.physics.remove_ref(refr_entity_id(kept)).is_some());
    }

    #[test]
    fn re_registering_an_edited_cell_through_the_commands_keeps_the_picked_up_item_gone() {
        let picked = "0F3C01:Test.esm";
        let kept = "0F3C02:Test.esm";
        let batch = Arc::new(pinned_pair([picked, kept]));
        let baked = bake(&batch, &[(QUEUED_PATH, vec![box_shape(0.5)])]);
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        let register = |sim: &mut SimWorld| {
            sim.apply(SimCommand::AddCellCollidersSkipping {
                grid: (0, 0),
                batch: Arc::clone(&batch),
                baked: Some(baked.clone()),
                skip: Arc::new(HashSet::from([refr_entity_id(picked)])),
                added: Vec::new(),
            });
        };
        register(&mut sim);
        sim.apply(SimCommand::RemoveCellColliders { grid: (0, 0) });
        register(&mut sim);

        assert_eq!(body_count(&sim), 1);
        assert!(sim.physics.remove_ref(refr_entity_id(kept)).is_some());
    }

    #[test]
    fn the_event_queue_keeps_the_order_things_happened_in() {
        let mut sim = sim_with_item_on_the_ground();
        sim.pick_up_item(prop_entity(0), WIDGET_KEY, 1).unwrap();
        sim.inventory_events.push(InventoryEvent::Dropped {
            form_key: WIDGET_KEY.to_owned(),
            count: 1,
        });
        sim.pick_up_item(EntityId(0xBEEF), WIDGET_KEY, 2).unwrap();
        let counts: Vec<u32> = sim
            .drain_inventory_events()
            .iter()
            .map(|event| match event {
                InventoryEvent::Added { count, .. }
                | InventoryEvent::TakenAll { count, .. }
                | InventoryEvent::Dropped { count, .. }
                | InventoryEvent::Stored { count, .. } => *count,
            })
            .collect();
        assert_eq!(counts, [1, 1, 2]);
    }

    const STOCK: u32 = 5;
    const DROPPED_UNITS: u32 = 2;

    /// A grounded player holding `STOCK` units of the widget.
    fn sim_with_stock() -> (SimWorld, inventory::ItemId) {
        let mut sim = world_with(&[]);
        sim.set_pipboy_catalog(
            Arc::new(PipBoyCatalog {
                items: vec![definition()],
                ..PipBoyCatalog::default()
            }),
            pipboy::MarkerDiscoveryStart::All,
        );
        let stack = sim
            .pipboy
            .inventory
            .add_units(&definition(), STOCK)
            .unwrap();
        let mut sim = spawned_at(sim, SPAWN_AT);
        tick(&mut sim, 30);
        assert!(
            sim.player.footing.grounded,
            "the fixture player stands on the ground"
        );
        (sim, stack)
    }

    fn drop_action(stack: inventory::ItemId, count: u32) -> SimCommand {
        SimCommand::PipBoy(pipboy::PipBoyAction::Drop { item: stack, count })
    }

    #[test]
    fn a_grounded_drop_takes_the_units_and_emits_exactly_one_dropped_event() {
        let (mut sim, stack) = sim_with_stock();

        sim.apply(drop_action(stack, DROPPED_UNITS));

        assert_eq!(
            stacks(&sim),
            vec![(WIDGET_NAME.to_owned(), STOCK - DROPPED_UNITS)]
        );
        assert_eq!(
            sim.drain_inventory_events(),
            vec![InventoryEvent::Dropped {
                form_key: WIDGET_KEY.to_owned(),
                count: DROPPED_UNITS
            }]
        );
        assert_eq!(sim.pipboy.last_rejection, None);
    }

    #[test]
    fn an_airborne_drop_changes_nothing_and_reports_the_refusal() {
        let (mut sim, stack) = sim_with_stock();
        sim.player.footing.grounded = false;

        sim.apply(drop_action(stack, DROPPED_UNITS));

        assert_eq!(stacks(&sim), vec![(WIDGET_NAME.to_owned(), STOCK)]);
        assert_eq!(sim.drain_inventory_events(), []);
        assert_eq!(
            sim.pipboy.last_rejection,
            Some(pipboy::PipBoyActionError::Airborne)
        );
    }

    #[test]
    fn only_a_drop_is_refused_while_airborne() {
        let (mut sim, _) = sim_with_stock();
        sim.player.footing.grounded = false;

        sim.apply(SimCommand::PipBoy(pipboy::PipBoyAction::Open));

        assert!(sim.pipboy.open);
        assert_eq!(sim.pipboy.last_rejection, None);
    }

    #[test]
    fn a_refused_drop_emits_no_event() {
        let (mut sim, stack) = sim_with_stock();
        sim.apply(drop_action(stack, STOCK + 1));
        assert_eq!(stacks(&sim), vec![(WIDGET_NAME.to_owned(), STOCK)]);
        assert_eq!(sim.drain_inventory_events(), []);
        assert!(sim.pipboy.last_rejection.is_some());
    }

    #[test]
    fn restoring_returns_exactly_what_a_failed_drop_took_without_an_event() {
        let (mut sim, stack) = sim_with_stock();
        sim.apply(drop_action(stack, DROPPED_UNITS));
        sim.drain_inventory_events();

        assert_eq!(sim.restore_units(WIDGET_KEY, DROPPED_UNITS), Ok(()));

        assert_eq!(stacks(&sim), vec![(WIDGET_NAME.to_owned(), STOCK)]);
        assert_eq!(sim.drain_inventory_events(), []);
    }

    #[test]
    fn restoring_an_unknown_item_or_zero_units_changes_nothing() {
        let (mut sim, _) = sim_with_stock();
        assert_eq!(
            sim.restore_units(UNLISTED_KEY, 1),
            Err(ItemGrantError::UnknownItem {
                form_key: UNLISTED_KEY.to_owned()
            })
        );
        assert_eq!(
            sim.restore_units(WIDGET_KEY, 0),
            Err(ItemGrantError::Inventory(InventoryError::ZeroUnits {
                form_key: WIDGET_KEY.to_owned()
            }))
        );
        assert_eq!(stacks(&sim), vec![(WIDGET_NAME.to_owned(), STOCK)]);
    }

    const DROPPED_REF: &str = "00000A:*dropped";

    fn dropped_objects() -> (Arc<CellColliderBatch>, Option<bake::BakedCellColliders>) {
        let batch = CellColliderBatch {
            objects: vec![object_group(
                QUEUED_PATH,
                vec![placement(DROPPED_REF, Vec3::new(120.0, 20.0, -50.0))],
                true,
                Some(4.0),
            )],
            ..CellColliderBatch::default()
        };
        let baked = bake(&batch, &[(QUEUED_PATH, vec![box_shape(0.5)])]);
        (Arc::new(batch), Some(baked))
    }

    #[test]
    fn a_world_object_added_to_a_registered_cell_falls() {
        let mut sim = world_with(&[]);
        let (batch, baked) = dropped_objects();

        sim.apply(SimCommand::AddWorldObjects {
            grid: (0, 0),
            batch,
            baked,
        });
        let start = physics::test_support::body_probe(&sim.physics, refr_entity_id(DROPPED_REF));
        tick(&mut sim, 20);
        let later = physics::test_support::body_probe(&sim.physics, refr_entity_id(DROPPED_REF));

        assert!(!start.sleeping);
        assert!(later.translation.y < start.translation.y - 1.0);
    }

    /// The tall single-round capsule and the small hull of the 10mm ammo model: a body that
    /// cannot rest upright and tilts where it lands.
    fn tipping_item_shapes() -> Vec<PartShape> {
        use glam::Quat;
        let capsule = ColShape::Capsule {
            center: Vec3::new(0.0, 0.16, 0.0),
            rotation: Quat::IDENTITY,
            radius: 0.06,
            height: 0.4,
        };
        let hull = ColShape::Box {
            center: Vec3::new(0.0, 0.2, 0.0),
            rotation: Quat::IDENTITY,
            half_extents: Vec3::new(0.06, 0.04, 0.05),
        };
        [capsule, hull]
            .into_iter()
            .map(|shape| PartShape {
                shape,
                node: None,
                joint: None,
                material: 0,
            })
            .collect()
    }

    const SHELF_TOP: f32 = 1.0;

    fn tick_until_asleep(sim: &mut SimWorld, entity: EntityId) {
        for _ in 0..600 {
            if physics::test_support::body_probe(&sim.physics, entity).sleeping {
                return;
            }
            tick(sim, 1);
        }
        panic!("the dropped body never fell asleep");
    }

    #[test]
    fn a_world_object_that_starts_inside_a_shelf_comes_to_rest_on_it_and_is_the_first_thing_aimed_at()
     {
        let shelf_half_thickness = 0.2;
        let shelf = || {
            prop_box(
                "meshes_shelf.glb",
                Vec3::new(150.0, SHELF_TOP - shelf_half_thickness, -50.0),
                Vec3::new(5.0, shelf_half_thickness, 5.0),
            )
        };
        for sunk in [0.0, 0.05, 0.15] {
            let mut sim = world_with(&[shelf()]);
            let batch = CellColliderBatch {
                objects: vec![object_group(
                    QUEUED_PATH,
                    vec![placement(
                        DROPPED_REF,
                        Vec3::new(150.0, SHELF_TOP - sunk, -50.0),
                    )],
                    true,
                    Some(0.01),
                )],
                ..CellColliderBatch::default()
            };
            let baked = bake(&batch, &[(QUEUED_PATH, tipping_item_shapes())]);
            sim.apply(SimCommand::AddWorldObjects {
                grid: (0, 0),
                batch: Arc::new(batch),
                baked: Some(baked),
            });
            let entity = refr_entity_id(DROPPED_REF);

            tick_until_asleep(&mut sim, entity);

            let rest = physics::test_support::body_probe(&sim.physics, entity);
            assert!(
                rest.translation.y > SHELF_TOP - 0.01,
                "sunk {sunk}: rests at {:?}",
                rest.translation
            );
            let above = rest.translation + Vec3::new(-2.0, 2.2, 0.0);
            let hit = sim
                .debug_ray_hit(
                    above,
                    (rest.translation + Vec3::Y * 0.2 - above).normalize(),
                    15.0,
                )
                .expect("the ray reaches the shelf area");
            assert_eq!(hit.ref_id.as_deref(), Some(DROPPED_REF), "sunk {sunk}");
        }
    }

    #[test]
    fn world_objects_wait_behind_a_held_fold_and_go_with_their_cell() {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        sim.set_fold_hold(true);
        sim.apply(SimCommand::AddCellColliders {
            grid: (0, 0),
            batch: Arc::new(ground_batch()),
            baked: None,
        });
        let (batch, baked) = dropped_objects();
        sim.apply(SimCommand::AddWorldObjects {
            grid: (0, 0),
            batch: Arc::clone(&batch),
            baked: baked.clone(),
        });
        assert_eq!(body_count(&sim), 0);

        sim.drain_pending_colliders(Duration::MAX);
        assert_eq!(body_count(&sim), 1);

        sim.apply(SimCommand::RemoveCellColliders { grid: (0, 0) });
        sim.apply(SimCommand::AddCellColliders {
            grid: (0, 0),
            batch: Arc::new(ground_batch()),
            baked: None,
        });
        sim.apply(SimCommand::AddWorldObjects {
            grid: (0, 0),
            batch,
            baked,
        });
        sim.apply(SimCommand::RemoveCellColliders { grid: (0, 0) });
        sim.drain_pending_colliders(Duration::MAX);
        assert_eq!(body_count(&sim), 0);
        assert!(!sim.has_pending_colliders());
    }

    #[test]
    fn a_registration_builds_its_dropped_items_but_not_the_picked_up_ones() {
        let picked_again = "00000B:*dropped";
        let (batch, baked) = dropped_objects();
        let (second, second_baked) = {
            let batch = CellColliderBatch {
                objects: vec![object_group(
                    QUEUED_PATH,
                    vec![placement(picked_again, Vec3::new(130.0, 20.0, -50.0))],
                    true,
                    Some(4.0),
                )],
                ..CellColliderBatch::default()
            };
            let baked = bake(&batch, &[(QUEUED_PATH, vec![box_shape(0.5)])]);
            (Arc::new(batch), Some(baked))
        };
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );

        sim.apply(SimCommand::AddCellCollidersSkipping {
            grid: (0, 0),
            batch: Arc::new(ground_batch()),
            baked: None,
            skip: Arc::new(HashSet::from([refr_entity_id(picked_again)])),
            added: vec![
                AddedObjects { batch, baked },
                AddedObjects {
                    batch: second,
                    baked: second_baked,
                },
            ],
        });

        assert_eq!(body_count(&sim), 1);
        assert!(
            sim.physics
                .remove_ref(refr_entity_id(DROPPED_REF))
                .is_some()
        );
    }
}

#[cfg(test)]
mod compass_marker_tests {
    use super::pipboy::{MapMarker, MarkerDiscoveryStart, PipBoyCatalog, WorldMap};
    use super::test_world::{SPAWN_AT, spawned_at, tick, world_in, world_with};
    use super::*;
    use crate::bethesda_space::position_to_engine;
    use crate::sim::collision::{CellColliderBatch, TerrainColliderSpec, TerrainCollision};

    /// The terrain height the start-up marker test stands the player at, so the marker's height is
    /// not the zero a missing height would also give.
    const PLATEAU_HEIGHT: f32 = 40.0;

    const RANGE_UNITS: f32 = 5000.0;

    fn sim_with_a_marker_north_of_the_spawn() -> SimWorld {
        let mut sim = spawned_at(world_with(&[]), SPAWN_AT);
        let feet = sim.player_body().unwrap().feet;
        let map = WorldMap {
            worldspace: "ws".to_owned(),
            texture_key: String::new(),
            projection: pipboy::WorldMapProjection::COMMONWEALTH,
            markers: vec![MapMarker {
                id: pipboy::MapMarkerId("north".to_owned()),
                name: "north".to_owned(),
                marker_type: 4,
                flags: 0,
                position: feet + position_to_engine(0.0, 1000.0, 0.0),
                discovered: false,
                can_fast_travel: false,
            }],
        };
        sim.set_pipboy_catalog(
            Arc::new(PipBoyCatalog {
                world_map: Some(map),
                ..PipBoyCatalog::default()
            }),
            MarkerDiscoveryStart::Authored,
        );
        sim.set_compass_location_range(RANGE_UNITS);
        sim
    }

    #[test]
    fn an_exterior_feed_lists_the_marker_with_the_model_s_discovery_state() {
        let sim = sim_with_a_marker_north_of_the_spawn();
        let markers = sim.hud_snapshot().compass.markers;
        assert_eq!(markers.len(), 1);
        assert!(markers[0].bearing_deg.abs() < 1e-3);
        assert!((markers[0].distance_units - 1000.0).abs() < 1e-2);
        assert_eq!(
            markers[0].kind,
            CompassMarkerKind::Location {
                marker_type: 4,
                discovered: false
            }
        );
    }

    #[test]
    fn a_start_up_player_marker_is_placed_once_the_player_stands_and_shows_on_the_compass() {
        let plateau = CellColliderBatch {
            terrain: TerrainCollision::Present(TerrainColliderSpec::flat(PLATEAU_HEIGHT)),
            objects: vec![],
            primitives: Vec::new(),
        };
        let mut sim = world_in(plateau, &[]);
        sim.set_start_player_marker(0.0, 3000.0);
        sim.tick(0.0);
        assert_eq!(sim.hud_snapshot().compass.markers, Vec::new());
        sim.apply(SimCommand::SpawnPlayer {
            pos: SPAWN_AT + Vec3::Y * PLATEAU_HEIGHT,
        });
        tick(&mut sim, 2);
        sim.tick(0.0);
        let feet = sim.player_body().unwrap().feet;
        assert!(
            feet.y > PLATEAU_HEIGHT / 2.0,
            "the player stands on the plateau: {feet:?}"
        );
        let target = position_to_engine(0.0, 3000.0, 0.0);
        assert_eq!(
            sim.pipboy.custom_marker,
            Some(Vec3::new(target.x, feet.y, target.z))
        );
        let markers = sim.hud_snapshot().compass.markers;
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0].kind, CompassMarkerKind::PlayerSet);
    }

    #[test]
    fn an_interior_feed_has_no_markers_not_even_the_player_set_one() {
        let mut sim = sim_with_a_marker_north_of_the_spawn();
        sim.pipboy.custom_marker = Some(Vec3::ZERO);
        assert_eq!(sim.hud_snapshot().compass.markers.len(), 2);
        sim.apply(SimCommand::SetInteriorMode(true));
        assert_eq!(sim.hud_snapshot().compass.markers, Vec::new());
    }

    fn heading_facing(sim: &mut SimWorld, angle_degrees: f32) -> f32 {
        let yaw = crate::bethesda_space::yaw_from_rotation_z(angle_degrees.to_radians());
        sim.apply(SimCommand::SetPlayerInput(PlayerInput::looking(yaw, 0.0)));
        sim.hud_snapshot().compass.heading_deg
    }

    fn assert_heading(read: f32, expected: f32) {
        assert!(
            (read - expected).abs() < 1e-2,
            "read {read}, expected {expected}"
        );
    }

    #[test]
    fn an_interior_heading_is_the_angle_minus_the_cell_s_north_marker_rotation() {
        let mut sim = spawned_at(world_with(&[]), SPAWN_AT);
        sim.apply(SimCommand::SetInteriorMode(true));
        sim.apply(SimCommand::SetInteriorNorthRotation { degrees: 300.0 });
        for (angle, expected) in [(0.0, 60.0), (90.0, 150.0), (205.0, 265.0)] {
            assert_heading(heading_facing(&mut sim, angle), expected);
        }
    }

    #[test]
    fn an_interior_without_a_north_marker_reads_the_angle() {
        let mut sim = spawned_at(world_with(&[]), SPAWN_AT);
        sim.apply(SimCommand::SetInteriorMode(true));
        sim.apply(SimCommand::SetInteriorNorthRotation { degrees: 0.0 });
        assert_heading(heading_facing(&mut sim, 205.0), 205.0);
    }

    #[test]
    fn an_exterior_heading_ignores_a_north_rotation_left_from_an_interior() {
        let mut sim = spawned_at(world_with(&[]), SPAWN_AT);
        sim.apply(SimCommand::SetInteriorMode(true));
        sim.apply(SimCommand::SetInteriorNorthRotation { degrees: 300.0 });
        sim.apply(SimCommand::SetInteriorMode(false));
        assert_heading(heading_facing(&mut sim, 205.0), 205.0);
    }

    #[test]
    fn there_are_no_markers_before_the_player_has_spawned() {
        let mut sim = world_with(&[]);
        sim.pipboy.custom_marker = Some(Vec3::ZERO);
        assert_eq!(sim.hud_snapshot().compass.markers, Vec::new());
    }
}
