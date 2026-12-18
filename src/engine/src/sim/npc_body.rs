//! Capsule bodies of the AI-driven actors: each stands on the static scene, falls when the ground
//! is gone and walks where its order sends it, through the same collide-and-slide and ground
//! glue as the player ([`CharacterMotion`], [`Footing`]). A body knows nothing of the player:
//! it is not shoved by dynamic bodies, does not stand on them, and neither blocks nor wakes them.
//! It is a wall to the player alone, through a collider of its own that it keeps where it stands
//! while its order is a solid one (see [`NpcOrder::is_solid`]).
//! A body that holds and has come to rest sleeps, which costs one comparison per step; it wakes on
//! an order that differs from the one it has and when the static scene changes under it (the
//! generation of the queryable colliders, `PhysicsContext::collider_generation`, moves exactly
//! when a query starts to see a different scene).

use std::collections::HashMap;

use glam::{Vec2, Vec3};
use rapier3d::prelude::ColliderHandle;

use super::character_motion::{CharacterMotion, CharacterShape, Footing, MotionLimits};
use super::physics::PhysicsContext;
use super::player::SPAWN_RAY_MAX;
use super::world_to_grid;
use crate::bethesda_space::{turn_yaw_towards, yaw_difference};

/// INFERRED: steps in a row a holding body must stand still before it sleeps; half a second. No
/// game data has a value for it: it only has to outlast the controller's settling after a stop.
const SLEEP_AFTER_TICKS: u32 = 30;
/// INFERRED: how little a holding body moves in one step to count as standing still, engine units
/// (a seventh of a millimetre).
const SLEEP_MOTION_EPSILON: f32 = 1.0e-3;
/// INFERRED: how little a body turns in one step to count as standing still, radians.
const SLEEP_TURN_EPSILON: f32 = 1.0e-4;

/// Names a body: the number of the actor that owns it, so its owner finds the body without a
/// table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NpcBodyId(pub u32);

/// What a body does until its next order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NpcOrder {
    /// Stand where it is, facing the way it faces; gravity still holds it to the ground.
    Hold,
    /// Walk at `velocity` (world x and z, units per second) and face `yaw`: radians about the
    /// vertical axis, 0 facing engine -Z, the same as the AI's yaw. A body on its own path is not
    /// `solid`: the player passes through it, as it would a body it cannot see coming; one that
    /// steps out of the player's way is.
    Move {
        velocity: Vec2,
        yaw: f32,
        solid: bool,
    },
    /// Stand where it is and turn towards `yaw` by the shorter way, at most `turning_speed`
    /// radians per second; once there it faces `yaw` and, like a hold, sleeps.
    Face { yaw: f32, turning_speed: f32 },
}

impl NpcOrder {
    /// Whether the order keeps the body where it is, so that a body that has come to rest under
    /// it can sleep. A move never does, whatever its velocity: it is the order of a body on its
    /// way.
    fn stands_in_place(self) -> bool {
        matches!(self, Self::Hold | Self::Face { .. })
    }

    /// Whether the player is stopped by a body that follows the order: one that stands or turns
    /// in place is, and so is a step out of the way; a walk along a path is not.
    pub fn is_solid(self) -> bool {
        match self {
            Self::Hold | Self::Face { .. } => true,
            Self::Move { solid, .. } => solid,
        }
    }

    /// The same order, solid if it is a move.
    #[must_use]
    pub fn solid(self) -> Self {
        match self {
            Self::Move { velocity, yaw, .. } => Self::Move {
                velocity,
                yaw,
                solid: true,
            },
            other => other,
        }
    }
}

/// `yaw` turned towards `target` by at most `most`, and exactly on it once within reach. A target
/// or a rate that is not a number leaves the yaw as it is.
fn turned_towards(yaw: f32, target: f32, most: f32) -> f32 {
    if !(target.is_finite() && most.is_finite()) {
        return yaw;
    }
    if yaw_difference(yaw, target).abs() <= most {
        target
    } else {
        turn_yaw_towards(yaw, target, most)
    }
}

/// A body the player ran into, and where the player stood and was heading when the frame ended.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerContact {
    pub body: NpcBodyId,
    pub player_feet: Vec3,
    /// Horizontal velocity, x and z, that the player's input asks for: the body that holds the
    /// player does not slow it.
    pub player_velocity: Vec2,
}

/// A body as the rest of the game reads it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NpcBodyState {
    /// Soles of the capsule; where it was asked to stand until the ground is ready.
    pub feet: Vec3,
    /// Radians about the vertical axis, 0 facing engine -Z, the same as the AI's yaw.
    pub yaw: f32,
    pub grounded: bool,
    /// Whether the body has been placed on the scene yet: its cell's collision may still stream in.
    pub placed: bool,
    /// Horizontal reach of the capsule: how close to a wall its body position comes.
    pub footprint: f32,
    /// Whether the collision of the cell the body stands in is installed. A body outside it does
    /// not move, and neither falls nor walks.
    pub resident: bool,
}

/// Whether a body is stepped. A body that holds and has stopped moving falls asleep and stays so
/// until it is ordered something else or the static scene changes under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rest {
    /// Stepped every tick; `still_ticks` counts the steps in a row that held it still.
    Awake { still_ticks: u32 },
    /// Not stepped, as long as the static scene is the one of this generation.
    Asleep { scene: u64 },
}

struct NpcBody {
    id: NpcBodyId,
    motion: CharacterMotion,
    /// Body position (the frame of the capsule) once placed.
    pos: Vec3,
    /// The point to stand on, until the cell's collision is resident and the body is placed.
    pending_feet: Option<Vec3>,
    yaw: f32,
    order: NpcOrder,
    footing: Footing,
    rest: Rest,
    collider: ColliderHandle,
    /// Where and facing which way the collider stands in the world; `None` while it is switched
    /// off.
    collider_at: Option<(Vec3, f32)>,
}

impl NpcBody {
    fn feet(&self) -> Vec3 {
        self.pending_feet
            .unwrap_or_else(|| self.motion.soles_below(self.pos))
    }

    /// Stands the capsule's soles on the surface below the requested point, or leaves it airborne
    /// there when there is none. The ray starts a step height above the point: a position taken
    /// from a coarse height (a navmesh) may lie a little below the ground it stands on.
    fn place(&mut self, physics: &PhysicsContext, feet: Vec3) {
        let origin = feet + Vec3::Y * self.motion.limits().step_up;
        let ground = physics.raycast_down(origin, SPAWN_RAY_MAX);
        let soles = ground.unwrap_or(feet.y);
        self.pos = Vec3::new(feet.x, soles, feet.z) + Vec3::Y * self.motion.origin_above_feet();
        self.footing = Footing {
            grounded: ground.is_some(),
            height: soles,
            ..Footing::airborne()
        };
        self.pending_feet = None;
    }

    fn wake(&mut self) {
        self.rest = Rest::Awake { still_ticks: 0 };
    }

    fn is_awake(&self) -> bool {
        matches!(self.rest, Rest::Awake { .. })
    }

    /// Puts the collider where the body stands, or switches it off, as the order and the setting
    /// of the world want; touches the world only when that is not where it is already.
    fn sync_collider(&mut self, physics: &mut PhysicsContext) {
        let solid =
            self.pending_feet.is_none() && self.order.is_solid() && physics.solid_npc_bodies();
        let wanted = solid.then_some((self.pos, self.yaw));
        if wanted == self.collider_at {
            return;
        }
        physics.place_npc_body_collider(
            self.collider,
            wanted.map(|(position, _)| self.motion.pose(position)),
        );
        self.collider_at = wanted;
    }

    fn face(&mut self, yaw: f32) {
        self.yaw = yaw;
        self.motion.face(yaw);
    }

    /// One fixed step. A body that sleeps does nothing until the scene it rests on changes.
    fn step(&mut self, physics: &PhysicsContext, dt: f32) {
        let scene = physics.collider_generation();
        if self.rest == (Rest::Asleep { scene }) {
            return;
        }
        let (position_before, yaw_before) = (self.pos, self.yaw);
        let stepped = self.advance(physics, dt);
        let resting = stepped
            && self.order.stands_in_place()
            && self.footing.grounded
            && self.pos.distance(position_before) < SLEEP_MOTION_EPSILON
            && yaw_difference(yaw_before, self.yaw).abs() < SLEEP_TURN_EPSILON;
        let still_ticks = match self.rest {
            Rest::Awake { still_ticks } if resting => still_ticks + 1,
            _ => 0,
        };
        self.rest = if still_ticks >= SLEEP_AFTER_TICKS {
            Rest::Asleep { scene }
        } else {
            Rest::Awake { still_ticks }
        };
    }

    /// Places the body or moves it by one step; whether the step was a full one: a body waiting
    /// for the collision of its cell has not moved.
    fn advance(&mut self, physics: &PhysicsContext, dt: f32) -> bool {
        if let Some(feet) = self.pending_feet {
            if physics.spawn_ready(world_to_grid(feet)) {
                self.place(physics, feet);
            }
            return false;
        }
        if !physics.spawn_ready(world_to_grid(self.pos)) {
            self.footing.vertical_vel = 0.0;
            return false;
        }
        let horizontal = match self.order {
            NpcOrder::Hold => Vec2::ZERO,
            NpcOrder::Move { velocity, yaw, .. } => {
                self.face(yaw);
                velocity
            }
            NpcOrder::Face { yaw, turning_speed } => {
                self.face(turned_towards(self.yaw, yaw, turning_speed * dt));
                Vec2::ZERO
            }
        };
        let vertical_at_start = self.footing.fall(dt);
        let desired = Vec3::new(
            horizontal.x,
            f32::midpoint(vertical_at_start, self.footing.vertical_vel),
            horizontal.y,
        ) * dt;
        let was_grounded = self.footing.grounded;
        let movement = self
            .motion
            .move_within_step_limit(
                physics,
                self.pos,
                desired,
                dt,
                was_grounded,
                self.footing.height,
            )
            .effective;
        self.pos += movement.translation;
        self.footing.grounded = movement.grounded;
        self.footing.settle(
            &self.motion,
            physics,
            &mut self.pos,
            was_grounded,
            movement.translation.y,
            None,
            dt,
        );
        true
    }
}

/// Every NPC body of the world. Bodies are stepped in a dense list, so a step costs nothing but
/// the bodies themselves.
#[derive(Default)]
pub struct NpcBodies {
    bodies: Vec<NpcBody>,
    index: HashMap<NpcBodyId, usize>,
    /// Whose collider is whose, for what the player ran into.
    owners: HashMap<ColliderHandle, NpcBodyId>,
}

impl NpcBodies {
    /// Adds a body that will stand with its soles on the ground below `feet`, holding. Replaces
    /// the body of the same id, if any.
    pub(super) fn spawn(
        &mut self,
        id: NpcBodyId,
        feet: Vec3,
        yaw: f32,
        shape: CharacterShape,
        limits: MotionLimits,
        physics: &mut PhysicsContext,
    ) {
        self.remove(id, physics);
        self.index.insert(id, self.bodies.len());
        let mut motion = CharacterMotion::new(shape, limits);
        motion.face(yaw);
        let collider = physics.insert_npc_body_collider(motion.capsule());
        self.owners.insert(collider, id);
        self.bodies.push(NpcBody {
            id,
            motion,
            pos: Vec3::ZERO,
            pending_feet: Some(feet),
            yaw,
            order: NpcOrder::Hold,
            footing: Footing::airborne(),
            rest: Rest::Awake { still_ticks: 0 },
            collider,
            collider_at: None,
        });
    }

    /// Removes a body and its collider; returns whether there was one.
    pub(super) fn remove(&mut self, id: NpcBodyId, physics: &mut PhysicsContext) -> bool {
        let Some(slot) = self.index.remove(&id) else {
            return false;
        };
        let removed = self.bodies.swap_remove(slot);
        self.owners.remove(&removed.collider);
        physics.remove_npc_body_collider(removed.collider);
        if let Some(moved) = self.bodies.get(slot) {
            self.index.insert(moved.id, slot);
        }
        true
    }

    /// Sets what a body does from its next step on, waking it when that is not what it does
    /// already; returns whether there is such a body.
    pub fn set_order(&mut self, id: NpcBodyId, order: NpcOrder) -> bool {
        let Some(&slot) = self.index.get(&id) else {
            return false;
        };
        let body = &mut self.bodies[slot];
        if body.order != order {
            body.order = order;
            body.wake();
        }
        true
    }

    /// How many bodies a step visits: those that are not asleep.
    pub fn awake_count(&self) -> usize {
        self.bodies
            .iter()
            .filter(|body| matches!(body.rest, Rest::Awake { .. }))
            .count()
    }

    pub(super) fn state(&self, id: NpcBodyId, physics: &PhysicsContext) -> Option<NpcBodyState> {
        let body = &self.bodies[*self.index.get(&id)?];
        let feet = body.feet();
        Some(NpcBodyState {
            feet,
            yaw: body.yaw,
            grounded: body.footing.grounded,
            placed: body.pending_feet.is_none(),
            footprint: body.motion.footprint(),
            resident: physics.spawn_ready(world_to_grid(feet)),
        })
    }

    pub fn len(&self) -> usize {
        self.bodies.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bodies.is_empty()
    }

    /// The body whose collider `handle` is, if it still has one.
    pub(super) fn owner_of(&self, handle: ColliderHandle) -> Option<NpcBodyId> {
        self.owners.get(&handle).copied()
    }

    /// Steps every body over the static scene by one fixed step, and moves the collider of each
    /// that was awake to where it ended.
    pub(super) fn step(&mut self, physics: &mut PhysicsContext, dt: f32) {
        for body in &mut self.bodies {
            let was_awake = body.is_awake();
            body.step(physics, dt);
            if was_awake {
                body.sync_collider(physics);
            }
        }
    }

    /// Brings every collider in line with the setting of the world, which a sleeping body would
    /// not notice by itself.
    pub(super) fn resync_colliders(&mut self, physics: &mut PhysicsContext) {
        for body in &mut self.bodies {
            body.sync_collider(physics);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::sim::collision::CellColliderBatch;
    use crate::sim::commands::SimCommand;
    use crate::sim::physics::test_support::ground_batch;
    use crate::sim::player::{PLAYER_SHAPE, WALKING_LIMITS};
    use crate::sim::player_movement::PlayerMovement;
    use crate::sim::test_world::{flat_world, prop_box, prop_entity, tick, world_in, world_with};
    use crate::sim::{EyeHeights, KinematicPose, SimWorld, WorldClock};
    use glam::Quat;

    const A: NpcBodyId = NpcBodyId(7);
    const B: NpcBodyId = NpcBodyId(8);
    const FACE_X: f32 = 300.0;

    fn spawn(sim: &mut SimWorld, id: NpcBodyId, feet: Vec3, shape: CharacterShape) {
        sim.spawn_npc_body(id, feet, 0.0, shape, WALKING_LIMITS);
    }

    fn walk_east(speed: f32) -> NpcOrder {
        NpcOrder::Move {
            velocity: Vec2::new(speed, 0.0),
            yaw: 0.0,
            solid: false,
        }
    }

    #[test]
    fn a_body_spawned_above_the_ground_ends_standing_on_it() {
        let mut sim = flat_world();
        spawn(&mut sim, A, Vec3::new(200.0, 40.0, -100.0), PLAYER_SHAPE);
        tick(&mut sim, 30);
        let body = sim.npc_body_state(A).unwrap();
        assert!(body.placed && body.grounded);
        assert!(body.feet.y.abs() < 0.1, "feet at {}", body.feet);
    }

    #[test]
    fn a_body_asked_to_stand_a_little_below_the_ground_is_lifted_onto_it() {
        let mut sim = flat_world();
        let below = WALKING_LIMITS.step_up * 0.5;
        spawn(&mut sim, A, Vec3::new(200.0, -below, -100.0), PLAYER_SHAPE);
        tick(&mut sim, 1);
        let body = sim.npc_body_state(A).unwrap();
        assert!(body.placed && body.grounded, "{body:?}");
        assert!(body.feet.y.abs() < 0.1, "feet at {}", body.feet);
    }

    #[test]
    fn a_body_is_placed_airborne_where_there_is_no_ground() {
        let mut sim = world_in(CellColliderBatch::default(), &[]);
        spawn(&mut sim, A, Vec3::new(200.0, 40.0, -100.0), PLAYER_SHAPE);
        tick(&mut sim, 1);
        let body = sim.npc_body_state(A).unwrap();
        assert!(body.placed && !body.grounded, "{body:?}");
        assert_eq!(body.feet.y, 40.0);
    }

    #[test]
    fn a_body_over_nothing_falls() {
        let mut sim = world_in(CellColliderBatch::default(), &[]);
        spawn(&mut sim, A, Vec3::new(200.0, 40.0, -100.0), PLAYER_SHAPE);
        tick(&mut sim, 2);
        let early = sim.npc_body_state(A).unwrap();
        tick(&mut sim, 30);
        let later = sim.npc_body_state(A).unwrap();
        assert!(!later.grounded);
        assert!(later.feet.y < early.feet.y - 5.0, "{early:?} -> {later:?}");
    }

    #[test]
    fn a_body_waits_for_the_collision_of_its_cell() {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        spawn(&mut sim, A, Vec3::new(200.0, 40.0, -100.0), PLAYER_SHAPE);
        tick(&mut sim, 5);
        assert!(!sim.npc_body_state(A).unwrap().placed);
        sim.apply(SimCommand::AddCellColliders {
            grid: (0, 0),
            batch: Arc::new(ground_batch()),
            baked: None,
        });
        tick(&mut sim, 5);
        let body = sim.npc_body_state(A).unwrap();
        assert!(body.placed && body.grounded);
        assert!(body.feet.y.abs() < 0.1, "feet at {}", body.feet);
    }

    #[test]
    fn a_body_that_holds_stays_where_it_stands() {
        let mut sim = flat_world();
        let feet = Vec3::new(200.0, 0.0, -100.0);
        spawn(&mut sim, A, feet, PLAYER_SHAPE);
        tick(&mut sim, 10);
        let settled = sim.npc_body_state(A).unwrap();
        tick(&mut sim, 120);
        let held = sim.npc_body_state(A).unwrap();
        assert!(held.grounded);
        assert!(
            held.feet.distance(settled.feet) < 0.01,
            "{settled:?} -> {held:?}"
        );
        assert_eq!((held.feet.x, held.feet.z), (feet.x, feet.z));
    }

    #[test]
    fn a_body_keeps_the_way_it_faces_while_it_holds() {
        let mut sim = flat_world();
        sim.spawn_npc_body(
            A,
            Vec3::new(100.0, 0.0, -100.0),
            0.7,
            PLAYER_SHAPE,
            WALKING_LIMITS,
        );
        tick(&mut sim, 10);
        assert_eq!(sim.npc_body_state(A).unwrap().yaw, 0.7);

        sim.set_npc_order(
            A,
            NpcOrder::Move {
                velocity: Vec2::new(30.0, 0.0),
                yaw: 1.5,
                solid: false,
            },
        );
        tick(&mut sim, 5);
        sim.set_npc_order(A, NpcOrder::Hold);
        tick(&mut sim, 5);
        assert_eq!(sim.npc_body_state(A).unwrap().yaw, 1.5);
    }

    #[test]
    fn a_body_walks_at_the_ordered_velocity_and_faces_the_ordered_way() {
        let mut sim = flat_world();
        spawn(&mut sim, A, Vec3::new(100.0, 0.0, -100.0), PLAYER_SHAPE);
        tick(&mut sim, 10);
        let start = sim.npc_body_state(A).unwrap();
        sim.set_npc_order(
            A,
            NpcOrder::Move {
                velocity: Vec2::new(30.0, 0.0),
                yaw: 1.5,
                solid: false,
            },
        );
        tick(&mut sim, 60);
        let end = sim.npc_body_state(A).unwrap();
        assert!(
            (end.feet.x - start.feet.x - 30.0).abs() < 1.0,
            "{start:?} -> {end:?}"
        );
        assert!((end.feet.z - start.feet.z).abs() < 0.01);
        assert_eq!(end.yaw, 1.5);
    }

    #[test]
    fn bodies_of_different_shapes_step_independently() {
        let wall = prop_box(
            "meshes\\wall.glb",
            Vec3::new(FACE_X + 10.0, 10.0, -100.0),
            Vec3::new(10.0, 10.0, 60.0),
        );
        let mut sim = world_with(&[wall]);
        let slim = CharacterShape::upright(6.0, 1.0);
        let wide = CharacterShape::upright(20.0, 4.0);
        spawn(&mut sim, A, Vec3::new(200.0, 0.0, -130.0), slim);
        spawn(&mut sim, B, Vec3::new(200.0, 0.0, -70.0), wide);
        sim.set_npc_order(A, walk_east(60.0));
        tick(&mut sim, 120);
        let slim_at = sim.npc_body_state(A).unwrap().feet;
        let wide_at = sim.npc_body_state(B).unwrap().feet;
        assert!((slim_at.x - (FACE_X - 1.0)).abs() < 0.3, "{slim_at}");
        assert_eq!(wide_at.x, 200.0, "the body that was not ordered moved");

        sim.set_npc_order(B, walk_east(60.0));
        tick(&mut sim, 120);
        let wide_at = sim.npc_body_state(B).unwrap().feet;
        assert!((wide_at.x - (FACE_X - 4.0)).abs() < 0.3, "{wide_at}");
    }

    #[test]
    fn a_body_with_a_lying_capsule_turns_the_capsule_with_the_way_it_faces() {
        let wall = prop_box(
            "meshes\\wall.glb",
            Vec3::new(FACE_X + 10.0, 10.0, -100.0),
            Vec3::new(10.0, 10.0, 60.0),
        );
        let mut sim = world_with(&[wall]);
        let half = Vec3::Z * 6.0;
        let lying = CharacterShape::oriented(-half, half, 2.0);
        let walk_east_facing = |sim: &mut SimWorld, id: NpcBodyId, z: f32, yaw: f32| {
            sim.spawn_npc_body(id, Vec3::new(200.0, 0.0, z), yaw, lying, WALKING_LIMITS);
            sim.set_npc_order(
                id,
                NpcOrder::Move {
                    velocity: Vec2::new(60.0, 0.0),
                    yaw,
                    solid: false,
                },
            );
        };
        walk_east_facing(&mut sim, A, -130.0, 0.0);
        walk_east_facing(&mut sim, B, -70.0, std::f32::consts::FRAC_PI_2);
        tick(&mut sim, 120);
        let along_the_wall = sim.npc_body_state(A).unwrap().feet.x;
        let head_on = sim.npc_body_state(B).unwrap().feet.x;
        assert!(
            (along_the_wall - (FACE_X - 2.0)).abs() < 0.3,
            "{along_the_wall}"
        );
        assert!((head_on - (FACE_X - 2.0 - 6.0)).abs() < 0.3, "{head_on}");
    }

    /// Ticks after which a body spawned on the ground has settled and slept.
    const TICKS_TO_SLEEP: u32 = SLEEP_AFTER_TICKS + 10;

    fn sleeping_world() -> SimWorld {
        let mut sim = flat_world();
        spawn(&mut sim, A, Vec3::new(200.0, 0.0, -100.0), PLAYER_SHAPE);
        tick(&mut sim, TICKS_TO_SLEEP);
        sim
    }

    #[test]
    fn a_holding_body_sleeps_after_it_has_stood_still_for_the_settle_time() {
        let mut sim = flat_world();
        spawn(&mut sim, A, Vec3::new(200.0, 0.0, -100.0), PLAYER_SHAPE);
        tick(&mut sim, SLEEP_AFTER_TICKS / 2);
        assert_eq!(sim.npc_awake_count(), 1);
        tick(&mut sim, SLEEP_AFTER_TICKS);
        assert_eq!(sim.npc_awake_count(), 0);
        assert_eq!(sim.npc_body_count(), 1);
    }

    #[test]
    fn a_sleeping_body_stays_where_it_stands() {
        let mut sim = sleeping_world();
        let asleep_at = sim.npc_body_state(A).unwrap();
        tick(&mut sim, 120);
        assert_eq!(sim.npc_body_state(A).unwrap(), asleep_at);
        assert_eq!(sim.npc_awake_count(), 0);
    }

    #[test]
    fn a_body_that_walks_or_falls_does_not_sleep() {
        let mut sim = flat_world();
        spawn(&mut sim, A, Vec3::new(100.0, 0.0, -100.0), PLAYER_SHAPE);
        sim.set_npc_order(A, walk_east(5.0));
        tick(&mut sim, TICKS_TO_SLEEP * 2);
        assert_eq!(sim.npc_awake_count(), 1);

        let mut over_nothing = world_in(CellColliderBatch::default(), &[]);
        spawn(
            &mut over_nothing,
            A,
            Vec3::new(200.0, 40.0, -100.0),
            PLAYER_SHAPE,
        );
        tick(&mut over_nothing, TICKS_TO_SLEEP * 2);
        assert_eq!(over_nothing.npc_awake_count(), 1);
    }

    #[test]
    fn a_body_waiting_for_its_cell_does_not_sleep() {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        spawn(&mut sim, A, Vec3::new(200.0, 40.0, -100.0), PLAYER_SHAPE);
        tick(&mut sim, TICKS_TO_SLEEP * 2);
        assert_eq!(sim.npc_awake_count(), 1);
    }

    #[test]
    fn a_sleeping_body_wakes_on_an_order_that_differs_and_walks() {
        let mut sim = sleeping_world();
        let asleep_at = sim.npc_body_state(A).unwrap();
        sim.set_npc_order(A, NpcOrder::Hold);
        tick(&mut sim, 1);
        assert_eq!(
            sim.npc_awake_count(),
            0,
            "the same order is no reason to wake"
        );

        sim.set_npc_order(A, walk_east(30.0));
        tick(&mut sim, 60);
        assert_eq!(sim.npc_awake_count(), 1);
        let walked = sim.npc_body_state(A).unwrap();
        assert!(
            walked.feet.x - asleep_at.feet.x > 25.0,
            "{asleep_at:?} -> {walked:?}"
        );

        sim.set_npc_order(A, NpcOrder::Hold);
        tick(&mut sim, TICKS_TO_SLEEP);
        assert_eq!(sim.npc_awake_count(), 0, "it sleeps again where it stopped");
    }

    #[test]
    fn a_sleeping_body_wakes_when_the_scene_under_it_changes() {
        let mut sim = sleeping_world();
        let ground = sim.npc_body_state(A).unwrap().feet.y;
        sim.apply(SimCommand::AddCellColliders {
            grid: (0, 0),
            batch: Arc::new(CellColliderBatch::default()),
            baked: None,
        });
        tick(&mut sim, 30);
        let body = sim.npc_body_state(A).unwrap();
        assert!(
            !body.grounded && body.feet.y < ground - 1.0,
            "it did not fall with the ground gone: {body:?}"
        );
    }

    #[test]
    fn a_sleeping_body_wakes_when_the_platform_it_stands_on_is_moved_away() {
        let mut platform = prop_box(
            "meshes\\platform.glb",
            Vec3::new(200.0, 5.0, -100.0),
            Vec3::new(30.0, 5.0, 30.0),
        );
        platform.shape.joint = Some(0);
        let mut sim = world_with(&[platform]);
        spawn(&mut sim, A, Vec3::new(200.0, 10.0, -100.0), PLAYER_SHAPE);
        tick(&mut sim, TICKS_TO_SLEEP);
        assert_eq!(sim.npc_awake_count(), 0);
        assert!((sim.npc_body_state(A).unwrap().feet.y - 10.0).abs() < 0.1);

        sim.set_kinematic_poses(&[KinematicPose {
            entity: prop_entity(0),
            joint: 0,
            translation: Vec3::new(200.0, -105.0, -100.0),
            rotation: Quat::IDENTITY,
        }]);
        tick(&mut sim, 60);
        let body = sim.npc_body_state(A).unwrap();
        assert!(body.grounded && body.feet.y.abs() < 0.1, "{body:?}");
    }

    #[test]
    fn a_sleeping_body_wakes_when_its_cell_is_unloaded_and_stays_put_until_it_returns() {
        let mut sim = sleeping_world();
        let asleep_at = sim.npc_body_state(A).unwrap();
        sim.apply(SimCommand::RemoveCellColliders { grid: (0, 0) });
        tick(&mut sim, 60);
        assert_eq!(sim.npc_awake_count(), 1);
        assert_eq!(sim.npc_body_state(A).unwrap().feet, asleep_at.feet);
    }

    #[test]
    fn a_body_ordered_to_walk_never_sleeps_however_slowly() {
        let mut sim = flat_world();
        spawn(&mut sim, A, Vec3::new(100.0, 0.0, -100.0), PLAYER_SHAPE);
        sim.set_npc_order(A, walk_east(SLEEP_MOTION_EPSILON));
        tick(&mut sim, TICKS_TO_SLEEP * 2);
        assert_eq!(sim.npc_awake_count(), 1);
    }

    #[test]
    fn a_body_falling_onto_the_ground_is_not_asleep_before_it_stands_on_it() {
        let mut sim = world_in(CellColliderBatch::default(), &[]);
        spawn(&mut sim, A, Vec3::new(200.0, 40.0, -100.0), PLAYER_SHAPE);
        tick(&mut sim, 5);
        sim.apply(SimCommand::AddCellColliders {
            grid: (0, 0),
            batch: Arc::new(ground_batch()),
            baked: None,
        });
        let mut asleep_while_airborne = false;
        for _ in 0..TICKS_TO_SLEEP * 4 {
            tick(&mut sim, 1);
            let body = sim.npc_body_state(A).unwrap();
            asleep_while_airborne |= sim.npc_awake_count() == 0 && !body.grounded;
        }
        assert!(!asleep_while_airborne);
        let body = sim.npc_body_state(A).unwrap();
        assert!(body.grounded && body.feet.y.abs() < 0.1, "{body:?}");
        assert_eq!(sim.npc_awake_count(), 0, "it never came to rest");
    }

    #[test]
    fn a_body_that_stops_sleeps_once_it_has_held_still_for_exactly_the_settle_time() {
        let mut sim = flat_world();
        spawn(&mut sim, A, Vec3::new(100.0, 0.0, -100.0), PLAYER_SHAPE);
        sim.set_npc_order(A, walk_east(30.0));
        tick(&mut sim, 20);
        sim.set_npc_order(A, NpcOrder::Hold);
        tick(&mut sim, SLEEP_AFTER_TICKS - 1);
        assert_eq!(sim.npc_awake_count(), 1, "it slept too early");
        tick(&mut sim, 1);
        assert_eq!(sim.npc_awake_count(), 0, "it slept too late");
    }

    #[test]
    fn spawning_over_a_sleeping_body_replaces_it_awake() {
        let mut sim = sleeping_world();
        spawn(&mut sim, A, Vec3::new(250.0, 0.0, -100.0), PLAYER_SHAPE);
        assert_eq!(sim.npc_awake_count(), 1);
        assert_eq!(sim.npc_body_count(), 1);
    }

    #[test]
    fn a_crowd_of_resting_bodies_is_not_stepped_once_it_has_settled() {
        let mut sim = flat_world();
        for number in 0..260u32 {
            let feet = Vec3::new(20.0 + number as f32 * 1.5, 0.0, -100.0 - number as f32);
            spawn(&mut sim, NpcBodyId(number), feet, PLAYER_SHAPE);
        }
        tick(&mut sim, TICKS_TO_SLEEP);
        assert_eq!(sim.npc_body_count(), 260);
        assert_eq!(sim.npc_awake_count(), 0);
    }

    fn face(yaw: f32, turning_speed: f32) -> NpcOrder {
        NpcOrder::Face { yaw, turning_speed }
    }

    #[test]
    fn a_body_ordered_to_face_turns_in_place_at_the_rate_and_sleeps_once_it_faces() {
        let mut sim = sleeping_world();
        let feet = sim.npc_body_state(A).unwrap().feet;
        sim.set_npc_order(A, face(1.0, 1.0));

        tick(&mut sim, 30);
        let half_way = sim.npc_body_state(A).unwrap();
        assert!((half_way.yaw - 0.5).abs() < 0.02, "{half_way:?}");
        assert_eq!(sim.npc_awake_count(), 1);

        tick(&mut sim, 30 + TICKS_TO_SLEEP);
        let facing = sim.npc_body_state(A).unwrap();
        assert_eq!(facing.yaw, 1.0);
        assert!(
            facing.feet.distance(feet) < 0.01,
            "the body turns where it stands: {feet} -> {}",
            facing.feet
        );
        assert_eq!(sim.npc_awake_count(), 0);
    }

    #[test]
    fn a_body_turns_the_shorter_way_and_ignores_a_heading_that_is_not_a_number() {
        let mut sim = sleeping_world();
        sim.set_npc_order(A, face(std::f32::consts::TAU - 0.5, 1.0));
        tick(&mut sim, 15);
        let turning = sim.npc_body_state(A).unwrap().yaw;
        assert!((turning + 0.25).abs() < 0.02, "{turning}");

        sim.set_npc_order(A, face(f32::NAN, 1.0));
        let before = sim.npc_body_state(A).unwrap().yaw;
        tick(&mut sim, 5);
        assert_eq!(sim.npc_body_state(A).unwrap().yaw, before);
    }

    #[test]
    fn a_walking_order_with_no_velocity_never_lets_the_body_sleep() {
        let mut sim = sleeping_world();
        sim.set_npc_order(
            A,
            NpcOrder::Move {
                velocity: Vec2::ZERO,
                yaw: 0.0,
                solid: false,
            },
        );
        tick(&mut sim, TICKS_TO_SLEEP * 2);
        assert_eq!(sim.npc_awake_count(), 1);
    }

    #[test]
    fn a_body_reports_whether_the_collision_under_it_is_installed() {
        let mut sim = flat_world();
        spawn(&mut sim, A, Vec3::new(200.0, 0.0, -100.0), PLAYER_SHAPE);
        tick(&mut sim, 5);
        assert!(sim.npc_body_state(A).unwrap().resident);
        assert!(sim.collision_resident_at(Vec3::new(200.0, 0.0, -100.0)));

        sim.apply(SimCommand::RemoveCellColliders { grid: (0, 0) });
        tick(&mut sim, 2);
        let unloaded = sim.npc_body_state(A).unwrap();
        assert!(!unloaded.resident, "{unloaded:?}");
        assert!(!sim.collision_resident_at(Vec3::new(200.0, 0.0, -100.0)));
        tick(&mut sim, 30);
        assert_eq!(
            sim.npc_body_state(A).unwrap().feet,
            unloaded.feet,
            "a body outside the collision does not fall"
        );
    }

    #[test]
    fn a_removed_body_is_gone_and_the_others_keep_their_ids() {
        let mut sim = flat_world();
        for (id, x) in [(A, 100.0), (B, 200.0)] {
            spawn(&mut sim, id, Vec3::new(x, 0.0, -100.0), PLAYER_SHAPE);
        }
        tick(&mut sim, 10);
        assert!(sim.remove_npc_body(A));
        assert!(!sim.remove_npc_body(A));
        assert!(sim.npc_body_state(A).is_none());
        assert!(!sim.set_npc_order(A, walk_east(30.0)));
        assert_eq!(sim.npc_body_count(), 1);

        let before = sim.npc_body_state(B).unwrap().feet;
        assert!(sim.set_npc_order(B, walk_east(30.0)));
        tick(&mut sim, 60);
        let after = sim.npc_body_state(B).unwrap().feet;
        assert!(after.x - before.x > 25.0, "{before} -> {after}");
    }
}
