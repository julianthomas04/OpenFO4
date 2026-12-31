//! Command and input types: pure data (glam only — no rapier, no winit),
//! with one deliberate exception: `AddCellColliders` carries an opaque
//! sim-owned shape bake (`sim::bake::BakedCellColliders`) next to its
//! pure-data batch. The batch stays the source of truth — collider
//! registration is a deterministic derivation from the content DB, not a
//! gameplay mutation, so the bake is just an accelerator.
//! Everything that mutates the sim flows through [`SimCommand`].

use std::collections::HashSet;
use std::sync::Arc;

use glam::{Quat, Vec2, Vec3};

use super::bake::BakedCellColliders;
use super::collision::CellColliderBatch;
use super::pipboy::PipBoyAction;
use super::quests::QuestCommand;
use super::ragdoll_tuning::RagdollSettings;
use super::{CellGrid, EntityId};
use crate::weather::WeatherId;

/// The colliders of objects added to a cell after its authored content.
#[derive(Clone)]
pub struct AddedObjects {
    pub batch: Arc<CellColliderBatch>,
    pub baked: Option<BakedCellColliders>,
}

pub enum SimCommand {
    /// Register a streamed cell's static colliders (terrain + objects). The
    /// batch is built on the streaming worker thread; the sim turns it into
    /// rapier colliders on the main thread, preferring the worker's
    /// pre-baked shapes (`baked`) and only building on a cache+bake miss.
    /// While the sim holds its fold (`SimWorld::set_fold_hold`) the add is
    /// queued and inserted by `SimWorld::drain_pending_colliders`.
    AddCellColliders {
        grid: CellGrid,
        batch: Arc<CellColliderBatch>,
        baked: Option<BakedCellColliders>,
    },
    /// [`AddCellColliders`](Self::AddCellColliders) for a cell with edits: placements whose
    /// `ref_key` maps (`refr_entity_id`) to an entity in `skip` are not built at all (no body, no
    /// collider, no shape-cache count). One command is one deferred queue entry, so there is
    /// never a frame in which a skipped body exists.
    AddCellCollidersSkipping {
        grid: CellGrid,
        batch: Arc<CellColliderBatch>,
        baked: Option<BakedCellColliders>,
        skip: Arc<HashSet<EntityId>>,
        /// Items dropped into the cell, built after the authored objects with the same skip set.
        added: Vec<AddedObjects>,
    },
    /// Registers more colliders in an already registered cell (a dropped item). Takes the same
    /// defer branch as `AddCellColliders`, so it never overtakes the registration it follows.
    AddWorldObjects {
        grid: CellGrid,
        batch: Arc<CellColliderBatch>,
        baked: Option<BakedCellColliders>,
    },
    /// Take every body and collider of one placed reference out of its registered cell (a script
    /// disabled it). Takes the same defer branch as the adds, so it never overtakes the
    /// registration that built them.
    RemoveRefColliders { grid: CellGrid, ref_key: String },
    /// Drop every collider a cell registered (unload or LOD demotion). Also
    /// despawns any dynamic rigid bodies the cell owned.
    RemoveCellColliders { grid: CellGrid },
    /// Move the dynamic-physics simulation center/radius (the streamer pushes
    /// this every frame from the player's cell + debug-menu radius). Bodies
    /// within `radius` (Chebyshev cells) simulate; the rest freeze.
    SetPhysicsCenter { grid: CellGrid, radius: i32 },
    /// Spawn the player into freshly-streamed content once its collision is
    /// resident. In a worldspace the sim snaps onto the first surface below
    /// `pos`; in an interior it places the player at `pos` and lets gravity
    /// settle the capsule onto the floor (no snap).
    SpawnPlayer { pos: Vec3 },
    /// Reposition the player (freecam fly->walk handoff): snap straight down
    /// onto the first collider of any group below `pos`.
    TeleportPlayer { pos: Vec3 },
    /// Latest input snapshot, consumed by each fixed step until replaced.
    SetPlayerInput(PlayerInput),
    /// Enter/leave interior mode. Interiors have no LAND terrain — only object-
    /// mesh floors — so while enabled the spawn readiness gate is "the
    /// interior's collision is installed" instead of the per-grid ground-ready
    /// gate (the whole interior loads as one resident cell), and entry places
    /// the player without a ground-snap (gravity settles them onto the floor).
    /// Set by the debug interior view around its teleport; cleared on any
    /// worldspace switch.
    SetInteriorMode(bool),
    /// The Z rotation, in degrees, of the `NorthMarker` of the interior being entered (0 when it
    /// has none). In an interior the compass heading is the facing angle minus it. Sent with
    /// every interior entry; has no effect outside interior mode.
    SetInteriorNorthRotation { degrees: f32 },
    /// The renderer dropped these animated objects: forget their remembered poses.
    ReleaseKinematicPoses(Vec<EntityId>),
    /// The renderer dropped every animated object.
    ReleaseAllKinematicPoses,
    /// New ragdoll sleep tuning, applied to live and future ragdolls.
    SetRagdollSettings(RagdollSettings),
    /// An action from the Pip-Boy screen; a rejection is recorded on the model, never dropped.
    PipBoy(PipBoyAction),
    /// Takes the equipped weapon in hand (`true`) or puts it away; the player's animation plays
    /// the draw or sheathe.
    SetWeaponDrawn(bool),
    /// The Ready/Reload key went down or up: a tap draws a holstered weapon at its release, a hold
    /// holsters a drawn one.
    ReadyWeapon { pressed: bool },
    /// The Ready/Reload key's press no longer counts: it neither draws nor holsters, at its
    /// release or by its hold. Sent when the key's release can no longer be seen (the window lost
    /// the focus) or when it now belongs to a carried body.
    CancelReadyWeapon,
    /// A change to the world clock; the sim rejects an invalid value with a warning and leaves
    /// the clock as it was.
    SetWorldClock(ClockEdit),
    /// A change to the weather cycle; the sim rejects an invalid one with a warning and leaves
    /// the cycle as it was.
    SetWeather(WeatherEdit),
    /// A change to a quest; the sim logs a refusal and leaves the quests as they were.
    Quest(QuestCommand),
    /// Start carrying this loose body in front of the camera. A refusal is kept for
    /// `SimWorld::take_grab_refusal`.
    GrabBody { entity: EntityId },
    /// Let go of the carried body, keeping its velocity.
    DropCarried,
    /// Throw the carried body along the view, at the speed of a throw charged this long.
    ThrowCarried { charge_secs: f32 },
    /// The player sits in the furniture `reference`; refused with a warning while they occupy
    /// furniture.
    SitInFurniture { reference: String },
    /// The seated player starts to leave the furniture; refused with a warning in any other
    /// phase.
    BeginFurnitureExit,
    /// The player is free of the furniture they occupied; a warning when they occupied none.
    LeaveFurniture,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClockEdit {
    /// The hour of the day, `0..=24`; the date and the days passed stay.
    SetHour(f32),
    SetPaused(bool),
    /// Game minutes per real minute.
    SetTimeScale(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WeatherEdit {
    /// Switches to the weather at once, ending any transition.
    Force(WeatherId),
    /// Starts the transition to the weather, as a roll would.
    Transition(WeatherId),
    /// How far the running transition has come, `0..=1`.
    SetProgress(f32),
    /// A strike of the current weather on the next frame, whether or not it has thunder.
    TriggerLightning,
}

/// World pose for the kinematic body of one animated joint of a placed
/// reference. Poses carry no scale (shapes are baked at the REFR's scale).
#[derive(Clone, Copy, Debug)]
pub struct KinematicPose {
    pub entity: EntityId,
    pub joint: u16,
    pub translation: Vec3,
    pub rotation: Quat,
}

/// A graph event the player's animation sends to the behavior graph of a placed reference, by
/// the reference's form key; the renderer delivers it in the next frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphEvent {
    pub reference: String,
    pub name: String,
}

/// Unit look direction of a camera at `yaw` and `pitch` in radians, the convention of
/// [`PlayerInput::yaw`] and [`PlayerInput::pitch`].
pub fn look_direction(yaw: f32, pitch: f32) -> Vec3 {
    Vec3::new(
        yaw.cos() * pitch.cos(),
        pitch.sin(),
        yaw.sin() * pitch.cos(),
    )
}

#[derive(Clone, Copy, Default, Debug)]
pub struct PlayerInput {
    /// x = strafe right, y = forward; unit length or zero, player-local.
    pub move_dir: Vec2,
    /// Camera yaw in radians, `CameraController` convention: yaw of -PI/2
    /// faces -Z, forward on the XZ plane = (cos yaw, sin yaw).
    pub yaw: f32,
    /// Camera pitch in radians, `CameraController` convention: positive looks
    /// up (see [`look_direction`]).
    pub pitch: f32,
    /// Held spin of the carried body: +1 left mouse button, -1 right, 0 none.
    pub spin: i8,
    /// Held (Godot semantics: held while grounded triggers the jump).
    pub jump: bool,
    /// Desired states, NOT raw key holds: the input layer resolves the FO4
    /// toggle semantics (Shift arms sprint only while W alone is down and
    /// drops it on Shift/W-release/strafe/sneak; Ctrl toggles crouch, cleared
    /// by sprint start, untouched by jumping). The sim treats these as
    /// intent — `sprint` only applies once not crouching.
    pub sprint: bool,
    pub crouch: bool,
}

impl PlayerInput {
    /// A view and nothing else: no movement, spin or stance. For the modes where the camera is
    /// not the player's body (fly, frozen camera) but the view direction still feeds the compass
    /// and the Pip-Boy arrow.
    #[must_use]
    pub fn looking(yaw: f32, pitch: f32) -> Self {
        Self {
            yaw,
            pitch,
            ..Self::default()
        }
    }

    /// The same camera view and stance, with every movement and spin intent released.
    #[must_use]
    pub fn without_movement(self) -> Self {
        Self {
            move_dir: Vec2::ZERO,
            jump: false,
            sprint: false,
            spin: 0,
            ..self
        }
    }
}
